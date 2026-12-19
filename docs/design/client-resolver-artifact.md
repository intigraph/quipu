# Separately signed client resolver artifact

This source-only wire boundary leaves the `quipu-changeset-v1` envelope, signature,
body digest and replay fingerprint unchanged. It adds no route, key enrollment
or admission authority. The writer integration is not implemented in this slice.

`ResolverArtifact` version 1 carries the original proposal fingerprint, a public
`ProspectiveCandidate` and a public `ValidatorManifest`. Its message consists of
`quipu-client-resolver-artifact-v1` followed by NUL, the four-byte big-endian
version, then three length-framed strings: proposal fingerprint, candidate
canonical bytes, manifest canonical bytes. Each length is eight-byte big-endian.
The public encoders retain input and decision order and bind validator contents.
JSON whitespace does not contribute to the message.

Structural checks require exact agreement on store, epoch, graph, base cursor,
base slice digest and loaded combined-shapes digest. The retained client proposal
covers one complete graph, so a partial or explicitly empty resolver scope is
refused. The candidate's validator digest must match the manifest. These checks
do not establish that supplied rows or validator observations are true.

`ResolverArtifact::sign` takes a caller-owned key and requires that it verify
the original proposal. `SignedResolverArtifact::verify` verifies both messages
with the same supplied key. Neither method loads a key, consults a registry or
asserts current permission. Current master registration, graph and predicate
capabilities, revocation and epoch checks remain admission requirements.

The admission adapter must independently reconstruct all inputs under its writer
reservation, obtain actual validator observations, compare the signed identities,
assign admission time and validate the actual staged graph again. It must bind
fresh evidence to an atomic, idempotent receipt. Unsupported or unknown context
must refuse; a valid signature cannot turn it into conformance. `SignedResolverArtifact::bind_observation` consumes exactly one actual execution
captured by public `Store::observe_validator`. It compares the signed candidate
with the caller's independently reconstructed candidate, compares the complete
signed manifest with the actual observation, compares candidate RDF rows with
the actual complete staged graph using the existing parser, and binds the raw validator outcome
through the existing DTO. Binding currently requires both the signed graph label
`ROOT` and the actual observation's ROOT graph ID. The public observation exposes
local named-graph IDs without their IRIs, so named-graph evidence binding refuses
rather than trusting a caller mapping. Equal RDF and valid re-signatures cannot
substitute a different graph. Named proposals/artifacts can still be serialized
and verified; that does not make their observations bindable.
Missing/ambiguous observations and mismatched artifacts refuse. Unexecuted validation or a gate error cannot produce Conforms; the DTO
retains Unknown for incomplete context and RequiresAdmissionTime for unresolved
times. A violation remains Violates even though the write rolled back.

The caller still owns candidate reconstruction and reservation. This method does
not establish source authenticity, current key authority, full staged-graph
conformance or transaction commit. It adds no endpoint/admission caller or core
export and copies no selection logic. Runtime and writer integration remain held
under s24 c120 and the source-only disposition.

## Admission boundary (current `main`)

**Artifact verification is not atomic master admission.**
`client_changeset::master` still accepts conflict-free merges only. A
resolver-signed conflict decision refuses there, as do multi-graph scopes and
bounded temporal proposals. Verifying a `SignedResolverArtifact`, and even
binding it to one actual validator observation, therefore admits nothing: no
resolved merge is written, and no receipt is issued.

Before such admission can be claimed, a separately reviewed slice must join
these checks under one writer reservation and one receipt:

- the reconstructed candidate, compared with the signed candidate;
- the snapshot it was built from (store, epoch, graph, base cursor, base slice
  and shapes), reconstructed by the master rather than taken from the
  artifact;
- the actual validator execution on the staged graph, bound as above;
- current key registration, grant, revocation and epoch checks;
- rollback of the whole write on any refusal, with controls proving it; and
- replay controls: an identical retry returns the original receipt, and a
  changed artifact under the same operation refuses.

That slice must keep this artifact's envelope separate from the
`quipu-changeset-v1` envelope and keep the existing admission policy. It must
not activate a route or change any default. Until it lands, documentation
must describe resolved-conflict admission as unimplemented.

**Status: planned, not built.** The joined candidate, snapshot and validator
check is planned with signed mini-Quipu merge-back (the client surface over
`GraphSetOwner::merge_mini_quipu`; see
[mini-quipu-main-inventory.md](mini-quipu-main-inventory.md)). It is not a
separate admission route, and no merge-back route admits a resolved conflict
today.
