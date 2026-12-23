# SHACL Validation

SHACL (Shapes Constraint Language) lets you define what valid data looks like
and check it at write time. With the `shacl` feature, the server defaults to
`validate_on_write = true` under `[quipu.shacl]`. Load shapes to define the
checks. Reject shapes can block a write. Emit shapes report issues without
blocking it. See [write validation](../architecture/shacl.md#write-validation)
for the scope of incremental checks and how Quipu handles existing violations.

## Why Validate?

This Turtle is syntactically valid but fails the Host shape below:

```turtle
@prefix hw: <http://example.org/homelab/> .
hw:korimako hw:cpuCores "lots" .   # Should be an integer
hw:korimako a hw:Host .            # Missing required hostname
```

The shape requires an integer core count and exactly one hostname.

## Atomic documents and independent writes

Each independent write must be valid in its own post-state. For example, a
new node with a required name cannot be committed with only its type and
completed by a later write. The first write is missing a required value even
if the proposed final graph would be valid. Existing-context refusals are a
different problem: a value already in the destination graph must be considered
under the write path's documented context rules.

For data that is valid only together, stage a complete RDF document on the
client, then submit it once. The existing `POST /knot` / `quipu_knot` operation
accepts the completed document as `turtle`; it validates and commits its data
atomically. No new staging graph or admission bypass is needed. The CLI also
accepts a complete file:

```bash
# These are chunks of ONE RDF document, with shared prefixes/base and labels.
cat document.part1.ttl document.part2.ttl > complete.ttl
quipu knot complete.ttl --shapes contract.ttl --db graph.db
```

Do not submit the parts separately or use chunked `quipu ingest` as an atomic
commit: each ingest chunk is a separate transaction. Preserve the original
document's blank-node identity while assembling it; labels from unrelated RDF
documents do not identify the same node. An invalid completed document is still
refused without committing its data. A refusal audit record may be retained.

The W3C `shacl-shacl` fixture is a together-only document: it describes shapes
and lists that refer to definitions later in the same document. The write-path
harness tests its staged atomic commits and retains independent-prefix
refusals separately, including the violated component, path and focus node.

## Class targets and subclasses

A `sh:targetClass` selects instances of that class and of its subclasses,
following the data graph's `rdfs:subClassOf` edges transitively. For example,
if the validation data declares `ex:Step rdfs:subClassOf ex:Action`, an entity
typed only `ex:Step` must satisfy a shape targeting `ex:Action`. Cycles and
multiple inheritance do not duplicate a focus node within the same shape.
This follows [SHACL class-based targets](https://www.w3.org/TR/shacl/#targetClass).

Target selection leaves asserted data unchanged. It does not manufacture
`rdf:type ex:Action` values for a constraint such as `sh:hasValue` on
`rdf:type`. An explicit-type requirement still needs an explicit assertion.
Subclass declarations present only in the shapes graph are not merged into
the validation data by this mechanism. Write vocabulary admission remains a
separate check against loaded shapes.

## Defining a Shape

A shape declares constraints for a class of entities. Here's a shape that
says "every Host must have exactly one hostname (a string) and at least one
cpuCores (an integer)":

```turtle
@prefix sh:  <http://www.w3.org/ns/shacl#> .
@prefix hw:  <http://example.org/homelab/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

hw:HostShape
    a sh:NodeShape ;
    sh:targetClass hw:Host ;
    sh:property [
        sh:path hw:hostname ;
        sh:datatype xsd:string ;
        sh:minCount 1 ;
        sh:maxCount 1 ;
    ] ;
    sh:property [
        sh:path hw:cpuCores ;
        sh:datatype xsd:integer ;
        sh:minCount 1 ;
    ] .
```

## Loading Shapes

### CLI

Save the shape above as `homelab.shapes.ttl` (the repository does not ship this
file), then load it by name and path, both positional:

```bash
quipu shapes load homelab homelab.shapes.ttl --db homelab.db
# loaded shape graph "homelab" from homelab.shapes.ttl
```

### REST API

This minimal REST example loads a smaller shape that requires only `hostname`,
unlike the full `HostShape` above:

```bash
curl -s localhost:3030/shapes -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "action": "load",
    "name": "homelab",
    "turtle": "@prefix sh: <http://www.w3.org/ns/shacl#> .\n@prefix hw: <http://example.org/homelab/> .\nhw:HostShape a sh:NodeShape ; sh:targetClass hw:Host ; sh:property [ sh:path hw:hostname ; sh:minCount 1 ] ."
  }'
```

### Listing loaded shapes

```bash
quipu shapes list --db homelab.db
#   homelab (loaded: 2026-12-19T05:31:51Z)
#
# 1 shape graph(s)
```

### Declaring ontology classes and properties

The bundled `governance` shape set sanctions named ontology resources typed
`rdfs:Class` and `rdf:Property`. Load that set before an adapter imports its
ontology declarations through `/knot`. These declarations require IRI subjects.

Declaring `<urn:example:Task> a rdfs:Class` in the data graph does **not**
authorize instances of `urn:example:Task`. The write vocabulary still comes
from loaded shape sets; add and load a shape targeting the intended class
before writing its instances. Unknown types continue to be refused.

## Demoted derivation records

`shapes/demoted-derivation.ttl` defines the product evidence schema in
`http://quipu.local/graph#`, matching the truth-maintenance runtime vocabulary.
Ship and load this set together with the compatible demotion runtime.

A `DemotedDerivation` is an IRI identifying an `rdf:Statement`. It retains
exactly one `rdf:subject`, `rdf:predicate`, `rdf:object`, `premiseGraph`,
`deriverSource`, `promotionTx`, `invalidationTx`, and `prov:invalidatedAtTime`.
Subject, predicate and premise graph are IRIs; the object may be any RDF term.
The source is a string, transaction IDs are integers at least one, and the
invalidation time is an `xsd:dateTime`.

`derivationState` must be exactly one string: `unsupported` or `resolved`.
Resolution preserves the evidence record. Extra annotations are allowed.
The shape rejects missing or ambiguous fields and incorrect RDF term kinds.
It does not establish atomic demotion, deterministic identity, exclusion from
premise evaluation, or authorization to promote; those are runtime guarantees.
Loading the shape does not repair data or promote unsupported evidence.

## Validation in Action

### Recorded text-rule cases

The bundled `aegis-ontology` shapes allow `aegis:mustMatch` and
`aegis:mustNotMatch` on `TextRule` and `InternalIdentifierPattern`. Each property
accepts zero or more `xsd:string` values: example text that should trigger the
rule, or should stay silent, respectively. Existing rules without cases remain
valid. IRIs, language-tagged strings and numeric literals are not case text.

Schema validity does not establish enforcement readiness. A readiness checker
must require at least one case of each polarity and execute every case through
the rule engine against a current projection. Missing cases or indeterminate
execution must not pass. These text-only examples do not prove path or repository
exemptions; contextual cases require a separate model. Recording cases does not
change a rule's enforcement tier.

### Rejected writes

Try to add a Host with neither a hostname nor `cpuCores`. `quipu knot` reads
a file path; `-` is not standard input:

```bash
cat > badhost.ttl <<'EOF'
@prefix hw: <http://example.org/homelab/> .
hw:badhost a hw:Host .
EOF
quipu knot badhost.ttl --db homelab.db --shapes homelab.shapes.ttl
```

Under the full `HostShape` both required paths are missing. The CLI writes
nothing, prints plain text on stderr and exits 1:

```text
SHACL validation failed: 2 violation(s)
  Violation on http://example.org/homelab/badhost: MinCount(1) not satisfied
  Violation on http://example.org/homelab/badhost: MinCount(1) not satisfied
```

`quipu validate --shapes homelab.shapes.ttl --data badhost.ttl` also names each
path. For structured feedback, use `POST /validate` (or the MCP tool), which
returns JSON with an `issues` array:

```json
{
  "conforms": false,
  "violations": 2,
  "warnings": 0,
  "issues": [
    {
      "severity": "Violation",
      "focus_node": "http://example.org/homelab/badhost",
      "path": "http://example.org/homelab/cpuCores",
      "component": "http://www.w3.org/ns/shacl#MinCountConstraintComponent",
      "message": "MinCount(1) not satisfied",
      "source_shape": "_:b1e7ea1c77745669d2ced70059ee2bed",
      "value": null
    },
    {
      "severity": "Violation",
      "focus_node": "http://example.org/homelab/badhost",
      "path": "http://example.org/homelab/hostname",
      "component": "http://www.w3.org/ns/shacl#MinCountConstraintComponent",
      "message": "MinCount(1) not satisfied",
      "source_shape": "_:ca313a5857d05cc9b72080a63ed9fe42",
      "value": null
    }
  ]
}
```

`source_shape` is the property shape that failed; for the anonymous property
shapes above it is a generated blank-node label. The Rust library returns the
same data as `ValidationFeedback`, whose issue list is the `results` field.
`Validator::validate_or_reject` turns the first violation into an error and
appends `Hint: propose a schema change via quipu_propose_schema_change`.

This feedback is designed for agents — structured JSON with enough detail
to fix the problem automatically.

## Value sets across writes

A valid delta can still violate a stored upper bound. For example, writing
`ex:item ex:value "A"` and later `ex:item ex:value "B"` must not bypass
`sh:maxCount 1` just because each request carries one value.

Write admission checks predicate and inverse-predicate `sh:maxCount`,
`sh:uniqueLang true`, `sh:disjoint`, `sh:lessThan`, and `sh:lessThanOrEquals`
against the staged current
facts inside the same SQLite savepoint as the write. The second distinct
value is rejected and rolled back. Split writes cannot bypass language-tag
uniqueness or comparisons between the stored values of two properties.
Reasserting an identical RDF term remains
idempotent; retracting the old value and asserting its replacement in one
transaction is valid. Historical facts remain available.

This check covers CLI `knot --shapes`, the knot and SPARQL Update entrypoints,
inline episode shapes, conditional writes with loaded shapes, and configured
`validate_on_write` transactions. It preserves each entrypoint's existing
reject/advisory policy. Low-level transactions without explicit shapes or
write validation configured do not acquire an implicit shape policy.

Value-set validation uses each destination graph's own values. ROOT type and subclass
context can select targets in a named graph; ROOT property values and unrelated
third graphs do not contribute to its sets. The context is bounded to touched
subjects and referenced objects, with at most 100,000 facts and 1,024 classes.
Exceeding these limits, or encountering another complex value-set property path,
refuses admission with `cannot verify` rather than accepting partial evidence.

Each focus loads only what the shapes that select it read. A focus is matched
against the loaded targets in the post-state: its types and their superclasses,
`sh:targetNode`, and its own and incoming `sh:targetSubjectsOf` /
`sh:targetObjectsOf` edges. It then loads the predicates and inverse paths those
shapes and their `sh:node` / logical components read, plus the paths of any
shape that can be applied to a value node. A repository named by every
delivery therefore does not load its provenance history unless a shape that
targets repositories constrains it. A focus selected by a shape that reads more
than named paths (`sh:closed`, `sh:subsetOf`, node expressions) loads its full
current facts, and so does every focus when a target cannot be matched
statically (`sh:targetWhere`).

Capability and incoming-context obligations use the batch validator's compiled
shape graph. Its deactivation flags suppress obligations for inactive node
shapes and their solely dependent properties. A shared property still imposes
its obligations when another active shape or its own target reaches it; logical and qualified shape
references retain that conservative check. Unsupported active paths still refuse.

Other constraints retain payload validation and contextual type/required-field
repair. This is not whole-store conformance checking or automatic revalidation
of every dependent node after changing a schema, class hierarchy, or target
relation. Standalone `validate` remains a check of the supplied data only.

## Retractions

A retraction asserts nothing, so it gets its own check: a delete must not
leave a node missing a value a shape requires. Every path that removes values
runs it: `/retract` (`quipu_retract`, `quipu retract`, the Python binding),
`/episode/retract`, `/retract/source`, SPARQL `DELETE`, `quipu fork promote`
(plain or with decisions) and share merges (plain or with decisions).

Only subjects losing a value on a path with `sh:minCount >= 1` or
`sh:hasValue` are judged, on their whole stored description before and
after. A violation the node already had is old debt and does not block. A node
removed entirely (type included) has no shape targeting it, so retracting an
entity whole stays allowed. A statement another producer also claims stays
visible after an episode or source retraction, so it is not judged as removed.

Reject shapes refuse the whole write: nothing is written and the error lists
the violations. Emit shapes never block; they queue `shacl.violation`
events. There is no per-call bypass (`allow_orphan` and `on_orphan` govern
node identity, not shapes); `shacl.validate_on_write = false` turns the check
off for the store.

**Scope of this check.** It judges only the subject that loses a value. It
does not re-judge other nodes whose constraints depend on the removed fact: for
example, deleting a node's `rdf:type` does not re-check a different node whose
`sh:class` constraint pointed at it, and removals that affect inverse paths,
qualified counts or subclass-based targets on other nodes are not revalidated.
Do not rely on write-time enforcement for those nonlocal effects; run
whole-graph validation instead.

The [SHACL retraction tests](https://github.com/intigraph/quipu/blob/main/src/store/retraction_gate_tests.rs)
show both outcomes. Removing a required name from a Person is refused.
In `retract_type_leaves_a_nonlocal_class_violation_for_full_validation`,
a team's member must be a Person. The ROOT graph initially conforms.
The identity guard refuses to retract the referenced member's only type
by default. With `allow_orphan: true`, the retraction succeeds even with
SHACL enabled. Validating the exported ROOT graph then finds one violation
on the team.

[OWL](owl.md) has a separate write gate. Its
[write tests](https://github.com/intigraph/quipu/blob/main/src/owl_tests.rs)
cover assertions such as adding a disjoint class and supplying two values
for a functional property in one batch. Those tests establish no guarantee
about nonlocal deletion.

## Supported Constraints

| Constraint | What it checks |
|-----------|---------------|
| `sh:minCount` / `sh:maxCount` | Cardinality (how many values) |
| `sh:datatype` | Value type (xsd:string, xsd:integer, etc.) |
| `sh:minInclusive` / `sh:maxInclusive` | Numeric ranges |
| `sh:minLength` / `sh:maxLength` | String length |
| `sh:pattern` | Regex match |
| `sh:in` | Allowed values (enumeration) |
| `sh:class` | Referenced entity must have rdf:type |
| `sh:node` | Nested shape reference |
| `sh:or` / `sh:and` / `sh:not` | Logical constraints |
| `sh:equals` / `sh:disjoint` | Property pair constraints |

Quipu validates SHACL Core constraints through rudof's `shacl` crate, bounded
by the unsupported-feature admission matrix in
[SHACL Validation (architecture)](../architecture/shacl.md); this is not a claim
of complete SHACL Core conformance.

## Dry-Run Validation

Check the full Host shape against the file from [Rejected writes](#rejected-writes)
without committing data. Both requests should report two violations.

```bash
quipu validate --shapes homelab.shapes.ttl --data badhost.ttl
```

For REST, let `jq` encode both Turtle documents as JSON strings:

```bash
jq -n --rawfile shapes homelab.shapes.ttl --rawfile data badhost.ttl \
  '{shapes: $shapes, data: $data}' |
  curl -s localhost:3030/validate -X POST \
    -H "Content-Type: application/json" --data-binary @-
```

## Domain shapes in practice

Domain constraints belong to their domain producer. The staged
[Camayoc domain profiles](https://github.com/scbrown/camayoc/tree/main/shapes/aegis)
separate infrastructure, personal media and software production. The
[worked example](domain-shapes.md) explains their compatibility and rollout.
The transition retains the existing bundled Aegis shapes until destination
publication, pinning, loading and validation have been verified. They cover:

- `LXCContainer`, `ProxmoxNode`, `BareMetalHost` — compute resources
- `SystemdService`, `WebApplication`, `Database` — services
- `CommandDiskImpactObservation` — one privacy-preserving command/filesystem
  disk/command-class summary. Producers should reuse a stable subject per
  filesystem and command class, excluding repository and working directory.
  `runCount`, `maximumDeltaBytes`, histogram `p95DeltaBytes` and `observedAt`
  describe the summary. `diskDeltaBytes` represents the approximate p90 bucket
  upper bound. Positive values mean space consumed, negative values space
  freed. Consumers should use the exact class maximum for disk advice.
  Producers must maintain the 66-bucket histogram and retry identity in
  `aggregateState` and replace the summary atomically by compare-and-swap.
  SHACL cannot verify those updates or perform a migration. Historical per-run
  records remain valid. Verify archival separately before retracting them.
- `ConfigFile` — optional migration-safe `configPath` and `contentSha256`
  facts support exact drift lookups. When present, each is single-valued and
  the digest must be a full lowercase SHA-256 hexadecimal string.
- `CiJob` and `LocalCommand` — map a CI job to at most one typed local
  equivalent, the repository paths it gates, and the command text used to run
  that equivalent before push.
- Common properties: hostname, ipAddress, memoryMB, cpuCores, dependsOn

An offline check can use the producer-owned file:

```bash
quipu validate --shapes ../camayoc/shapes/aegis/homelab-infra.shapes.ttl --data example.ttl
```

## Best Practices

- **Load shapes before data** — shapes must be present to validate incoming writes
- **One shape set per domain** — group related constraints (e.g., "homelab", "code")
- **Start permissive, tighten later** — begin with minCount constraints,
  add datatype checks as your ontology stabilizes
- **Use validation feedback** — the structured JSON is designed for automated
  remediation by agents

## Episode provenance activities

The shipped `shapes/provenance.ttl` includes a minimal `prov:Activity` profile
for episode provenance. It requires a string `rdfs:label`, which the episode
producer emits. Body and source fields remain optional so historical episodes
remain valid, and multiple retained comments are permitted. This profile does
not authorize a new write path or change import/promotion checks. A receiver
must load its reviewed shapes and verify the loaded vocabulary before importing
activity facts; a source file alone does not establish runtime governance.

Write-time shape pre-parsing uses the batch validator's fallback base IRI for
relative Turtle identifiers, including relative manifest references in shape
documents. An explicit Turtle base still takes precedence. This compatibility
does not relax cross-write constraint checks or the atomic refusal of invalid
post-state data.
