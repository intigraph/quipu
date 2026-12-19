# Rust API

Quipu's public API is organized into modules; import items by module path,
for example `quipu::store::AsOf` or `quipu::provider::FederatedProvider`.
The crate root re-exports only a selection of common items, such as
`quipu::Store`, `quipu::Value`, `quipu::VectorMatch` and
`quipu::KnowledgeVectorStore`. Not every module item is available there:
`AsOf`, for one, is only `quipu::store::AsOf`.

## Store (`quipu::store::Store`)

The core fact log store backed by SQLite.

```rust
use quipu::store::{AsOf, Store};

// Open or create a store
let mut store = Store::open("quipu.db")?;
let mut store = Store::open_in_memory()?;

// Term dictionary
let id = store.intern("http://example.org/alice")?;
let iri = store.resolve(id)?;
let maybe_id = store.lookup("http://example.org/alice")?;

// Write facts
let tx_id = store.transact(&datums, "2026-04-04", Some("actor"), Some("source"))?;

// Read facts
let facts = store.current_facts()?;
let entity = store.entity_facts(entity_id)?;
let history = store.attribute_history(entity_id, attr_id)?;

// Time-travel
let past = store.facts_as_of(&AsOf { tx: Some(5), valid_at: Some("2026-01-01".into()) })?;

// Contradiction detection
let conflicts = store.detect_contradictions(entity_id, attr_id)?;
```

## RDF (`quipu::rdf`)

Parse and serialize standard RDF formats.

```rust
use quipu::rdf::{ingest_rdf, export_rdf};
use oxrdfio::RdfFormat;

// Ingest from any RDF format
let (tx_id, count) = ingest_rdf(&mut store, reader, RdfFormat::Turtle,
    None, "2026-04-04", None, None)?;

// Export to any RDF format
let bytes = export_rdf(&store, RdfFormat::NTriples)?;
```

Supported formats: Turtle, N-Triples, N-Quads, RDF/XML, JSON-LD, TriG.

## SPARQL (`quipu::sparql`)

Execute SPARQL queries (SELECT, ASK, CONSTRUCT, DESCRIBE).

```rust
use quipu::sparql;

// SELECT
let result = sparql::query(&store, "SELECT ?s ?p ?o WHERE { ?s ?p ?o }")?;
for row in result.rows() {
    // Read a variable the query selects: ?s, ?p or ?o here.
    println!("{:?} {:?} {:?}", row.get("s"), row.get("p"), row.get("o"));
}

// ASK
let result = sparql::query(&store, "ASK { ?s a <http://ex.org/Person> }")?;

// CONSTRUCT
let result = sparql::query(&store, "CONSTRUCT { ?s a <http://ex.org/Known> } WHERE { ?s ?p ?o }")?;
```

## Episode Ingestion (`quipu::episode`)

Structured write path for agent-extracted knowledge.

```rust
use quipu::episode::{Episode, ingest_episode, ingest_batch, episode_provenance};

let episode: Episode = serde_json::from_str(json_str)?;
// The trailing `base_ns` is the base namespace used to mint entity IRIs.
let (tx_id, count) = ingest_episode(&mut store, &episode, "2026-04-04", "http://example.org/")?;

// Query provenance (same base_ns used at ingest time)
let entities = episode_provenance(&store, "my-episode", "http://example.org/")?;
```

## Context Pipeline (`quipu::context`)

Unified knowledge context for agent consumption.

```rust
use quipu::context::{ContextPipeline, ContextPipelineConfig};

let pipeline = ContextPipeline::new(&store, ContextPipelineConfig::default());
let ctx = pipeline.query("traefik")?;
println!("{} entities, {} facts", ctx.summary.total_entities, ctx.summary.total_facts);
```

## Graph Projection (`quipu::graph`)

Materialize subgraphs for algorithms.

```rust
use quipu::graph::{project, in_degree, connected_components, shortest_path};

let pg = project(&store, None, None)?;
let ranked = in_degree(&pg);
let components = connected_components(&pg);
let path = shortest_path(&store, &pg, "http://ex.org/a", "http://ex.org/z")?;
```

## Federation (`quipu::provider`)

Virtual graph federation across multiple sources.

```rust
use quipu::provider::{FederatedProvider, LocalProvider};

let mut federation = FederatedProvider::new();
federation.add(Box::new(LocalProvider::new(&store, "local")));
// No `?`: a member that fails does not fail the whole query.
let federated = federation.query_all("SELECT ?s ?p ?o WHERE { ?s ?p ?o }");
if !federated.complete {
    for member in federated.providers.iter().filter(|m| !m.ok) {
        eprintln!("{} did not answer: {:?}", member.name, member.error);
    }
}
let rows = federated.result.rows(); // merged rows, each tagged `_provider`
```

`query_all` returns a `FederatedQuery`, not a `Result`. Its `result` holds the
merged rows from the members that answered; `providers` reports each member's
outcome (`ok`, `rows`, `error`); `complete` is true only when every member
contributed. Check `complete` before treating the rows as exhaustive.

## Vector Search (`quipu::vector`)

Embedding storage and similarity search. `Store` implements the
`quipu::vector::KnowledgeVectorStore` trait; results are
`quipu::vector::VectorMatch` values.

```rust
// The vector methods come from the KnowledgeVectorStore trait.
use quipu::vector::KnowledgeVectorStore;

// Store embedding
store.embed_entity(entity_id, "description text", &embedding_vec, "2026-04-04")?;

// Search
let matches = store.vector_search(&query_embedding, 10, None)?;
for m in &matches {
    println!("{} (score: {:.3})", m.text, m.score);
}
```

## Reasoner (`quipu::reasoner`)

Stratified Datalog engine that derives facts from rules over the EAVT log.

```rust
use quipu::reasoner::{parse_rules, evaluate, EvalReport, RuleSet};
use quipu::store::Store;

// Parse rules from Turtle
let turtle = std::fs::read_to_string("rules.ttl")?;
let ruleset: RuleSet = parse_rules(&turtle, None)?;

// Evaluate (full re-derivation)
let mut store = Store::open("quipu.db")?;
let report: EvalReport = evaluate(&mut store, &ruleset, "2026-04-04T12:00:00Z")?;
println!("{} asserted, {} retracted", report.asserted, report.retracted);

// Counterfactual queries: the closure gets a read-only &Store
let rows = store.speculate(&hypothetical_datums, "2026-04-04T12:00:00Z", |s| {
    quipu::sparql::query(s, "SELECT ?s WHERE { ?s ?p ?o }")
})?;
// Store is unchanged — the hypothetical write was rolled back.
```

`speculate` takes `&mut self` but hands its closure only `&Store`, so the
closure can read but cannot call `evaluate`, which needs `&mut Store`. To see
derived facts inside a speculation, register a reactive observer first; it
fires on the speculative write too.

```rust
// Reactive evaluation (auto-derive on every transact)
#[cfg(feature = "reactive-reasoner")]
{
    use quipu::reasoner::reactive::ReactiveReasoner;
    use std::sync::Arc;

    // `new` takes the RuleSet by value; clone it to keep using it.
    let observer = Arc::new(ReactiveReasoner::new(ruleset.clone()));
    store.add_observer(observer.clone());
    // Derived facts now update automatically on every commit.
}
```

See [Reasoner Reference](reasoner.md) for rule syntax, error catalogue,
and supported rule shapes.

## SHACL Validation (`quipu::shacl`)

Schema enforcement at write time (requires `shacl` feature).

```rust
use quipu::shacl::Validator;

let validator = Validator::from_turtle(shapes_turtle)?; // &str
let feedback = validator.validate(data_turtle.as_bytes())?; // &[u8] of Turtle

if feedback.conforms {
    // The data conforms to these shapes. This is not write permission:
    // writes still pass the store's own validation and authorization.
} else {
    for issue in &feedback.results {
        let message = issue.message.as_deref().unwrap_or("(no message)");
        println!("{}: {} at {}", issue.severity, message, issue.focus_node);
    }
}
```

## Types (`quipu::types`)

Core data structures used across modules:

- `Value` -- typed value (`Ref`, `Str`, `Int`, `Float`, `Bool`, `Bytes`,
  `Triple` for an RDF 1.2 triple term, `Lang` for a language-tagged literal
  and `Typed` for a literal with any other datatype IRI)
- `Fact` -- a single EAVT fact entry
- `Op` -- Assert (1) or Retract (0)
- `Term` -- dictionary entry (id + IRI)
- `Transaction` -- recorded transaction metadata

`VectorMatch`, the vector search result with its score, lives in
`quipu::vector`, not `quipu::types`.
