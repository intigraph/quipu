# Fluent contract v1

This is the source contract for implementing fluents. It is not permission to
reinterpret existing slots, migrate data, or discard history.
`shapes/fluents-v1.ttl` is proposal 52, the stable-IRI successor to proposal 51.
Proposal 52 was accepted into the live store on 2026-11-13 (registry name
`quipu-fluents-v1`, sha256 `02012e2b…00529b5`); `shapes/MANIFEST` classifies
it as `load`. Proposal 51 remains pending and unchanged as historical evidence.
The v1 file keeps its original opening comment, now stale, because its exact
bytes are the accepted set and the native writer's admission check.

Accepting the shape is structural only. Three things are kept separate below:
what exists in source, what any deployment has activated, and what is
deferred.

- **In source.** A native writer appends observations under the writer
  reservation with ownership, SHACL and immutable-log checks
  (`src/fluent/writer.rs`). One authenticated HTTP adapter and its CLI use it:
  `POST /fluent/observations`, `GET /fluent/current`, `quipu fluent append` and
  `quipu fluent current` ([fluent HTTP and CLI adapter](fluent-transport.md)).
  Write fluents only through this adapter, never through ordinary adapters.
  A domain valid-time selector (`Log::current_as_of`, `src/fluent/valid_time.rs`)
  exists as a library function only; no HTTP route or CLI command serves it,
  and `GET /fluent/current` derives the current value in source order.
  Fluent-value change subscriptions are
  built in source over `GET /feed/ws`, with per-graph authorization and a
  per-frame recheck, cursor resume and the shared reader. Building them
  activates nothing
  ([stream filters, section 6](stream-filters.md#6-fluent-value-subscriptions),
  which ranks the remaining deltas).
- **Not activated by this document.** The source above does not certify any
  deployment. Activation on a served store is a separate operational decision
  under the gates in [Activation and implementation gates](#activation-and-implementation-gates).
- **Deferred.** Retention and roll-up have no disposition, and this contract
  authorizes no raw-history deletion.

`shapes/fluents-v2.ttl` is a proposed successor and is not accepted. It enforces
three rules that this contract states and v1 does not check: timezone-qualified
`asOf`/`recordedOn` (an `sh:pattern` on the `xsd:dateTime` lexical form, so the
wire form is unchanged), `sh:IRIOrLiteral` on `observationValue`, and
`sh:node qp:FluentShape` on `qp:Observable`, because a shapes-graph
`rdfs:subClassOf` does not extend `sh:targetClass` over data. The manifest
excludes it. Activating it needs its own proposal acceptance and a writer
admission-check update.

## Names and declaration

The canonical prefix for this new vocabulary is
`qp: <https://w3id.org/intigraph/quipu/ns#>`, the accepted stable Quipu vocabulary
identity. New Fluent, FluentObservation, Observable and associated property/shape
IRIs use that prefix. Implementations must use a dedicated fluent vocabulary
constant rather than minting these terms from the legacy `namespace::QUIPU`.
This does not rename that existing constant, migrate its terms or stored data,
admit aliases, or substitute a generic Observation for FluentObservation.
The live registry name is `quipu-fluents-v1`.

| Class | Required fields, exactly one unless specified |
| --- | --- |
| `qp:Fluent` | `slotSubject`, `slotPredicate`, `inGraph`, `propertyShape`, `currentValuePolicy` |
| `qp:FluentObservation` | `forFluent`, `originTx`, `writer`, `asOf`, `recordedOn`, `observationValue` |
| `qp:Observable` | All Fluent fields, one or more `observes`, one `computedBy` |

Fluent, observation, writer, subject, predicate, graph, property-shape and
dependency identities are IRIs. An observation's subject is its immutable event
identity. Observables explicitly carry both `qp:Observable` and `qp:Fluent` types;
writers must not depend on a reader silently materializing subclass types.

The named property shape has one IRI `sh:path` and one plain `xsd:string`
`qp:currentValuePolicy`: `latest`, `max`, `sum`, or `set`. Resolve its actual
targets for the selected graph and subject before admitting a fluent. The
Fluent's predicate and policy must match that shape. A predicate annotation is
not a global opt-in. Multiple policies, unknown policies, language-tagged policy
strings and complex paths refuse; missing annotations preserve ordinary slots.

The Fluent identity fixes graph, subject, predicate, property-shape identity and
policy. Changing their interpretation requires a new explicitly admitted
declaration; it must not reinterpret an existing observation log.

Ordinary status and assignee disagreements remain slot conflicts and decisions.
The one admitted exception is a claim on a workflow step (ruling 2026-11-13,
decision `mem/decision/shantytown/stigmergy-claim-model/20261113`). A claim may
be a fluent with policy `set`: every claimant is retained, there is no merge
conflict, and a standing condition on more than one live claimant triggers a
deterministic tie-break. Status stays excluded. A run's current step stays an
ordinary `maxCount 1` slot derived from signed transitions, and divergent
transitions stay a merge conflict. Ordinary assignee fields, such as a work
item's assignee, stay outside fluents unless separately admitted.

That ruling admits the claim model; it is not shipped behaviour in Quipu. No
Quipu source detects a standing multi-claimant condition or applies a claimant
tie-break (checked 2026-12-19; the only tie-break in `src/fluent/` is the
`latest` policy's source-order rule). The tie-break belongs to the consuming
workflow until a Quipu change says otherwise.

A `set` fluent meant to hold one value that holds more is a bug, and system
operators must be able to see it. So a `set` fluent should be able to declare
its intended cardinality (one or many), and a single query should find every
breach. The shape of that declaration has not been ruled on; it is a proposal
only, and neither v1 nor v2 carries it.

## Values and ordering

| Policy | Observation domain | Current value |
| --- | --- | --- |
| `latest` | RDF IRI or literal | Value of the greatest source-order event |
| `max` | `xsd:integer` in signed 64-bit range | Maximum integer; retain every tied producing event |
| `sum` | `xsd:integer` in signed 64-bit range, representing a delta | Exact sum of distinct events; refuse a result outside signed 64-bit range |
| `set` | RDF IRI or literal | Set of distinct RDF terms; retain all contributing events |

`sum` never means summing absolute counter snapshots. A producer converting
snapshots into deltas needs its own reviewed conversion and replay contract.
Numeric policies reject strings, decimals and out-of-range integers; no silent
coercion, saturation or floating-point reduction is allowed. The writer checks
this cross-record policy constraint; the structural shape alone does not.

Latest/set preserve datatype, language, lexical form and IRI identity. A numeric
literal and a string with the same characters are different terms. Blank nodes
are not portable event values in v1; a producer must use an admitted stable IRI.
Triple terms are reserved for the projection reification path below, not an
implicit escape from observation-value validation.

`originTx` is a positive source transaction assigned under the native writer
reservation; `writer` is the authenticated source identity, not caller-selected
authority. Imported observations retain both fields with verified source
provenance. Import time is not source order. Order is the tuple
`(originTx, writer IRI, observation IRI)`, never host-clock order. Transaction
numbers are source-local: the tie-break is deterministic, not a claim of global
causal ordering between stores.

Merge is union by event identity. Exact replay is a no-op; the same identity
with different content refuses atomically. Two distinct events with equal
values are still two contributions to `sum`. Writers must refuse replacement,
retraction and identity/content mutation through every ordinary write adapter,
not just a new append API.

## Time, projections and observables

`asOf` is domain valid time; `recordedOn` is source recording time. Both are
timezone-qualified date-times; native writers use UTC. Keep both on immutable
events and retain them across transport. Transaction-order intervals are not a
substitute for a domain valid-time reader. Clock-skew controls must demonstrate
that domain timestamps do not select the ordinary current-value winner.

The current projection must be graph-scoped, replaceable and reconstructible
from events. Reification uses the standard RDF 1.2 `rdf:reifies` predicate: an
IRI reifies the projected `(subject, predicate, value)` triple term and links
to its producing observation IRIs with `prov:wasDerivedFrom`. For `sum`, this
describes the aggregate projection, not a false claim that each delta event
asserted that aggregate. `max` retains ties; `sum` and `set` retain contributors.
No additional projection class or executable policy expression is introduced.

The [RDF 1.2 Concepts snapshot](https://www.w3.org/TR/2026/CR-rdf12-concepts-20260407/)
defines triple terms and reification. Native parser, storage, validation and
reader round-trip support must be qualified before claiming this projection
path. A string containing triple syntax or a generic Observation is not a
replacement. An unsupported triple term must refuse, not weaken ordinary RDF
parsing. Domain valid-time selection remains an implementation acceptance gate.

Observables register dependencies within their graph and use only the four
named computation policies. Registration rejects direct/transitive cycles,
unknown dependencies and cross-graph references atomically. `computedBy` and
`currentValuePolicy` agree. Evaluation is bounded, memoizes shared dependencies,
refuses missing inputs, and preserves original event provenance. This does not
admit arbitrary code execution or turn sum-of-deltas into sum-of-snapshots.

The source-stage [pending configuration path](fluent-pending-configuration.md)
preserves exact request bytes across explicit transport. Configuration approval
and its original acceptance receipt remain receiver-local; transporting a
request does not register an observable or enroll a verifier.

## Activation and implementation gates

SHACL covers structural fields and cardinalities only. It does not establish
immutability, source authenticity, target resolution, numeric compatibility,
cycle freedom, graph authorization, transport completeness, valid-time query
semantics, or retention safety. The owning writer implementation must enforce
these before the profile can be activated.

Keep raw immutable events until separately reviewed retention and roll-up
proofs establish deduplication across overlapping replicas. A cached roll-up
must not erase identities needed for replay or double-count overlapping input.
No raw-history deletion is authorized by this contract.

Proposal 52's acceptance activated the structural profile only. Before
fluents are written through any adapter, require:

- Native Store ownership, authority, SHACL and policy admission with no partial
  append on refusal; all replacement/retraction paths preserve immutability.
- Restart, duplicate-delivery, reversed-merge, reused-identity, clock-skew,
  numeric-boundary, graph-isolation and ordinary-slot-conflict controls.
- Persistent share/fork/pendant round trips preserving event identities and
  authenticated source order, plus domain-time and RDF 1.2 reader controls.
- Bounded observable evaluation and cycle/unknown-input refusal controls.
- Explicit retention/roll-up disposition. Exact versioned shape bytes, the
  deployment classification and the schema-activation decision are satisfied
  for v1. The remaining gates stay open in the project tracker.

Tests for the native writer and HTTP adapter provide source evidence for
admission and transport. Each gate still requires acceptance on a served
store. The loaded profile and source-contract review alone do not certify
the private algebra kernel or any installed fluent feature.

### Gate status on `main` (checked 2026-12-19)

Structural shape acceptance and engine support are separate. Accepting the v1
profile proves only that the shapes parse and load. Each row below says what the
engine does today and which fixture is the evidence. "Intended" marks behavior
this contract requires that no adapter provides yet.

| Gate | Status | Fixture evidence |
| --- | --- | --- |
| Structural v1 profile | Accepted; v2 excluded | `shapes/MANIFEST` |
| Native writer and [HTTP and CLI adapter](fluent-transport.md) | Implemented. The writer binds the authenticated writer IRI and checks ownership, SHACL and log immutability under reservation. Replaying an identical event returns the original transaction. `GET /fluent/current` reads at the latest store transaction | `src/fluent/writer_tests.rs`, `src/server/fluent_transport_tests.rs` |
| Source order, ties, checked `sum`, `set` identity, replay conflict | Implemented in the native writer and kernel | `src/fluent/tests.rs`, `src/fluent/writer_tests.rs` |
| Immutability against raw SQL, replacement, cross-graph moves and offline import | Implemented in the native store | `src/store/fluent_persistence_tests.rs` |
| Domain valid-time selection (kernel) | Implemented as a library reader only: `Log::current_as_of` and `Log::domain_intervals` in `src/fluent/valid_time.rs`. Domain time filters eligibility and never replaces source order as the tie-break | `native_domain_corrections_source_cut_and_restart_preserve_all_events` in `src/store/fluent_persistence_tests.rs` |
| Domain valid-time selection (adapters) | Intended, not implemented. `GET /fluent/current` accepts only `graph` and `fluent` and refuses unknown query fields, so a `valid_at` read is refused; the CLI and MCP adapters expose no as-of read either. The kernel fixture does not prove this gate | None yet |
| Fork and pendant boundary | Raw event copies refuse atomically; transfer of admitted events is not available | `src/fluent/source_boundary_tests.rs` |
| Retention and roll-up | Intended, not implemented. No roll-up path exists, raw observations are kept, and nothing deletes them. A disposition with a measured producer growth bound is still required | None yet |

This section records state. It activates nothing, changes no default and
authorizes no deletion.

### Evidence still needed

- Exercise an HTTP `valid_at` read at a known domain time. Include a naive
  timestamp refusal and verify that clock skew in `asOf` cannot change the
  plain current winner.
- Measure growth per producer and show how a graph recovers at the 128-base
  limit (`Registry::BASE_LIMIT` in `src/fluent/observable.rs`). Keeping all
  events needs a growth bound and alert. A roll-up needs an overlap and
  deduplication test. Deleting raw history requires a separate decision.
- Test refusal of event replacement, retraction and mutation through each
  ordinary write adapter.
