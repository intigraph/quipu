# Rust API

Quipu's public API is organized into modules. The crate root re-exports a
selected set of common items (for example `quipu::Store`, `quipu::Datum`,
`quipu::Value`, `quipu::sparql_query` and `quipu::KnowledgeVectorStore`), not
every public type. Others, such as `AsOf`, are reached through their module
path. The examples below import from module paths, which always work.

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
    // Each row maps a projected variable name (without `?`) to a `Value`.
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
// `query_all` returns a `FederatedQuery`, not a `Result`: a member that
// fails does not abort the query, it is reported.
let fq = federation.query_all("SELECT ?s ?p ?o WHERE { ?s ?p ?o }");

// `complete` is false when any member did not contribute its rows.
if !fq.complete {
    for outcome in fq.providers.iter().filter(|o| !o.ok) {
        eprintln!("{} did not answer: {:?}", outcome.name, outcome.error);
    }
}

// Merged SELECT rows, each tagged with a `_provider` binding.
for row in fq.result.rows() {
    println!("{:?}", row.get("_provider"));
}
```

Treat a result with `complete == false` as partial: rows from the members that
answered are present, rows from the others are missing.

## Vector Search (`quipu::vector`)

Embedding storage and similarity search. `Store` implements the
`KnowledgeVectorStore` trait, so the trait must be in scope to call these
methods.

```rust
use quipu::vector::{KnowledgeVectorStore, VectorMatch};

// Store embedding
store.embed_entity(entity_id, "description text", &embedding_vec, "2026-04-04")?;

// Search
let matches: Vec<VectorMatch> = store.vector_search(&query_embedding, 10, None)?;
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

// Counterfactual queries: `speculate` takes `&mut self`, applies the
// hypothetical datums inside a savepoint, runs the closure, then always
// rolls back. The closure receives a read-only `&Store`, so it can query
// but cannot call `evaluate` (which needs `&mut Store`).
let rows = store.speculate(&hypothetical_datums, "2026-04-04T12:00:00Z", |s| {
    let result = quipu::sparql::query(s, "SELECT ?s WHERE { ?s ?p ?o }")?;
    Ok(result.rows().len())
})?;
// Store is unchanged: the hypothetical write was rolled back.
```

Reactive evaluation (requires the `reactive-reasoner` feature) registers the
reasoner as a transaction observer, so derived facts are recomputed after
every commit. `ReactiveReasoner::new` takes the `RuleSet` by value; clone it
if you still need it.

```rust
use quipu::reasoner::reactive::ReactiveReasoner;
use std::sync::Arc;

let observer = Arc::new(ReactiveReasoner::new(ruleset.clone()));
store.add_observer(observer.clone());
// Derived facts now update automatically on every commit.
```

Observers also fire inside `speculate`, because its hypothetical write goes
through `transact`. With a reactive reasoner registered, the speculation
closure therefore sees the derived facts the hypothetical datums would
produce, and they are rolled back with everything else.

See [Reasoner Reference](reasoner.md) for rule syntax, error catalogue,
and supported rule shapes.

## SHACL Validation (`quipu::shacl`)

Schema enforcement at write time (requires `shacl` feature).

```rust
use quipu::shacl::Validator;

let validator = Validator::from_turtle(shapes_turtle)?; // shapes as &str
let feedback = validator.validate(data_turtle.as_bytes())?; // data as &[u8]

if feedback.conforms {
    // The data conforms to these shapes. Conformance is not authorization:
    // a write still goes through the store's normal write path and any
    // server-side policy.
} else {
    for issue in &feedback.results {
        let message = issue.message.as_deref().unwrap_or("(no message)");
        println!("{}: {} at {}", issue.severity, message, issue.focus_node);
    }
}
```

## Types (`quipu::types`)

Core data structures used across modules:

- `Value` -- typed value: `Ref`, `Str`, `Int`, `Float`, `Bool`, `Bytes`,
  `Triple` (an RDF 1.2 triple term), `Lang` (language-tagged literal, lexical
  form and tag stored separately) and `Typed` (literal with an explicit
  datatype IRI, lexical form preserved verbatim)
- `Fact` -- a single EAVT fact entry
- `Op` -- Assert (1) or Retract (0)
- `Term` -- dictionary entry (id + IRI)
- `Transaction` -- recorded transaction metadata

`VectorMatch`, the vector search result with score, lives in `quipu::vector`
(see [Vector Search](#vector-search-quipuvector)).
