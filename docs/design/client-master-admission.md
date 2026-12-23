# Native client changeset admission

The native `client_changeset::master` library admits conflict-free
proposals to ROOT or to ONE exact named graph that a grant names. It
has no general HTTP or MCP admission endpoint. The narrower
[archive promotion route](#remote-archive-promotion) accepts frozen mini
proposals. Neither interface issues a key or production grant.
Grant issuance uses the existing governed signing registry and creates
no new trust root. Actual issuance and runtime integration remain separate
authorized operations.
Multi-graph scopes and resolver-selected conflicts remain unsupported and refuse.
The client v1 envelope is unchanged; the merge core gains a graph argument
whose ROOT path is byte-for-byte the previous one.

The master reserves its writer before reading current key registration,
lineage, shapes, historical base or operation receipt. It reconstructs the
base from retained master history and rejects a different base hash, epoch,
audience or shape registry. Historical rows closed after the frozen cursor
retain their original open interval. Originally bounded intervals refuse.
Both the base and current graph are limited to 10,000 rows before hydration;
larger scopes require a separate bounded admission design.

An owner's local `ClientWriteGrant` binds one registration, signer, public
key, store, epoch, ONE graph (`ROOT` or an exact named graph IRI, matched by
equality; the ROOT graph's IRI spelling refuses so ROOT has one name) and an
explicit predicate set to a validity window. A grant for one graph never
reaches another.
Newer revisions revoke or replace grants. The admission reader requires a
current governed registration holding that exact key at both issuance and
admission. An unregistered key cannot receive a dormant grant that becomes
authority on later enrollment. Artifact `attests`
alone never grants writes. There are no implicit predicates, wildcard graph
grants or fallback to a bearer. The local grant and receipt tables are not
RDF enrollment or share-import surfaces. No production grant is issued by
publishing this library.

The existing share merge core computes and persists the three-way plan.
Unresolved slots write nothing. Normal ownership, merge-risk, governance and
incremental SHACL gates remain active. Admission also validates the actual
full merged graph against current shapes inside the same writer reservation.
A missing validator execution, error or nonconformance refuses and rolls back.

Facts, provenance and the native typed `ChangesetReceipt` commit in one outer
transaction. The receipt is protected local data; this slice invents no RDF
receipt class. Its operation ID is unique. An identical signed fingerprint
returns the original receipt after verifying the original key; it does not
exercise current write authority again. Changed content under that ID refuses.
A lost response can therefore be retried after reopening the store. An API
call inside someone else's transaction refuses rather than claiming a durable
acceptance before that transaction commits.

Source support and deployment are separate. In source, admission plans,
writes and SHACL-validates ROOT or one exact named graph (see the named-graph
section below). That path has a test of named-graph admission under an exact
grant (`src/store/mini_quipu_signed_proposal_tests.rs`). The merged-graph
SHACL rollback test covers ROOT only. No deployment runs any of this. This
source slice does not establish full P3 acceptance, production routing, real
grant issuance, browser admission, deployed named-graph admission or signed
conflict-resolution admission. The writer refuses resolver-signed decisions
even when the signature verifies. See the [resolver admission
boundary](client-resolver-artifact.md#admission-boundary-current-main) for
the candidate, snapshot and validation checks still required.

Keep journals and committed receipts during
rollback; withdraw future routing rather than rewind accepted history.

## Issuer, keyholder and scope binding

The issuer is the master-local owner through `Store::apply_client_write_grant`.
Its existing ownership check, outermost transaction requirement and refusal of
scoped requests remain the issuance boundary. The client cannot issue its own
grant by signing a proposal or adding an RDF registration. No remote issuer
assertion, credential or route is introduced.

The keyholder is the grant's `signer`, identified by the exact `key_id` and
`public_key` in the existing `VerifierRegistration` registry. Issuance reads
`keyed_registrations` with `Scope::Governed` and `Witness::now()` inside the
same reserved writer as the local grant update. Only the existing governed
ROOT registration is accepted; named-graph, unendorsed, bounded or withdrawn
registration facts cannot supply current authority. The shared
`quipu-signing` primitive still verifies possession of that exact key when
admitting the signed envelope. This does not establish a human identity.

The scope remains the local grant's exact store, epoch, one graph, explicit
predicate set and validity window. A registry match identifies a trusted key;
it does not expand that grant's scope. Admission checks current registry
membership again before merging and before committing. No existing grant is
made valid merely by publishing this change.

Rotation and revocation use the existing registry amendment paths described in
[the trust-root runbook](../runbooks/trust-root-ceremony.md). A rotated key needs
a newer local grant revision matching the new public key; the old signature
cannot spend it. Registry withdrawal immediately prevents new admission and
new active grant revisions. The owner can still withdraw a grant with a newer
revoked revision after the key is gone. Already committed receipts remain
reconcilable using their original accepted key, without another mutation.

A future general master changeset route must be separately admitted before transport
integration. It must call this same reserved admission path and retain its
receipt reconciliation, scope checks and refusal semantics. Real grant issuance and the
bounded end-to-end P3 acceptance remain open.

## A mini's work as a signed proposal

Preparing a proposal from a local mini requires the Unix graph owner.
Native receivers on all platforms validate carried declarations.

`client_changeset::mini::propose` turns a mini-Quipu's current head of its one
writable member into a prepared proposal for a home it cannot reach through
the same-host owner path. The caller supplies the home member journal at the
mini's cut; it must match the mini's registry entry (home lineage, epoch, cut,
pinned shapes and base digest) or the call refuses. The overlay, envelope and
signature are the existing ones; the caller signs with its own key.

The mini writer's declarations travel as carried evidence, never authority.
The origin transactions of each proposed insert are read with the merge
carriage reader, `host` and `session` are removed as for any outward artifact,
and the carriage states `declarations_scrubbed: ["host", "session"]`. It rides
as one `# carried-declarations:` header line, bound by the body digest and so
by the signature; the statement digest and envelope are unchanged. Admission
refuses carriage that still holds an operational key or omits the statement,
before authority or merge work. Deleted values' origins are not traced.

A named-graph proposal is planned and written in that graph only: base and
current rows, row starts, the write, the validator observation and the full
post-merge SHACL check all use the one graph. While a deployment merge-risk
policy is active, a named-graph merge refuses, because that gate measures
ROOT only. Admission stays capped at 10,000 rows per graph. This is
source behaviour of `client_changeset::master::admit`. Deployment and
grant issuance must be verified separately.

## Remote archive promotion

On Unix, `POST /mini/promote` and `quipu_mini_promote` accept an `action`
and a signed `proposal`. Both `lookup` and `apply` pass through
[home authorization](../../src/client_changeset/master/promotion.rs).
The authenticated principal must be the signer and map to the exact archive
in `QUIPU_MINI_ARCHIVES`. Home checks the current key and grant even for
lookup, so the native receipt replay rule above cannot bypass revocation.
The signed head must match a registered mini with one writable member, its
home lineage, base cut and pinned shapes. ROOT is excluded.

Apply uses the [same reserved admission path](../../src/client_changeset/master.rs).
A conflict returns base, ours and theirs for held slots. Even clean slots
stay unapplied and no receipt is created. The request cannot supply signed
resolver decisions. On acceptance, home reconstructs the archive at the
receipt transaction and checks the state hash and changed rows. This proves
the accepted result at that cut, with no guarantee of continued freshness.
See [promotion and recovery](../book/src/sharing/mini.md#promote-a-frozen-head)
for the lookup sequence and retained evidence.
