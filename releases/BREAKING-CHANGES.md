# Breaking changes and running-system corrections

<!-- Generated from releases/changes/*.json; use just breaking render. -->

Draft records are incomplete and cannot satisfy release readiness. Doctor produces read-only plans; a plan never grants migration authority.

## Graph-scoped relays require a shapes-capable source: upgrade sources first

**ID:** scoped-relay-shapes-source-first — **Status:** draft

**Affected:** quipu (versions unknown)

**Target platforms:** unknown (draft)

A graph-scoped relay now requests X-Quipu-Shapes: v1 and accepts coverage only with a verified shapes_v1 revision; there is no relay-side opt-out. Against a source that predates shape replication, the relay applies facts but refuses every coverage frame, so readiness and reads stay 503 (shapes_revision_unknown or bootstrap_incomplete) until the source is upgraded. Against an upgraded graph-scoped source without QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES=true, the stream request is refused with 403. Unscoped replication (a server.replica hot standby fed by quipu follow over /changes, or full-store replication credentials) is unchanged and needs neither the header nor the opt-in.

**Source:** `https://github.com/intigraph/quipu/pull/1708`

### Detect

Manual: the relay's GET /replica/ready returns 503 with reason shapes_revision_unknown or bootstrap_incomplete while it keeps reconnecting its upstream stream, because each coverage without a verified shapes revision ends the session; or the source answers POST /replicate/stream from a graph-scoped replication credential with 403 when X-Quipu-Shapes: v1 is sent. Only relays configured with &#91;quipu.server.relay&#93; against a graph-scoped source are in scope. A hot standby configured with &#91;quipu.server.replica&#93; is never affected.

### Correct

Operation: managed-source-first-relay-upgrade/v1. Separate admission required.

**Correction packet:** `not supplied (draft)` — SHA256: unknown.

1. Upgrade the graph-scoped source first. Existing relays keep working until they are upgraded, because an old relay never requests shapes.
2. On the source, set QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES=true and restart it. Granting it exposes all shape history, including closed versions, to every follower admitted by that scoped replication profile; binding a different profile resets the grant.
3. Upgrade relays after their source, upstream relays before downstream ones. A relay upgraded first fails closed and stays not ready until its source is upgraded and opted in; this is by design.
4. Confirm each upgraded relay reports ready with a shapes_revision before routing reads to it.

### Prerequisites

- Exact affected and target releases are unknown until the release that ships shape replication is cut; this draft cannot ship.
- Decide, per graph-scoped source, whether every follower admitted by its scoped replication profile may read the store's entire shape history, including closed versions. Graph grants still bound all fact data, but shape history is store-wide.
- Inventory each graph-scoped relay and its upstream source; relays chained through another relay need that upstream relay upgraded before them.

### Validate

- GET /replica/ready on each upgraded relay returns ready with a shapes_revision, and reads carry X-Quipu-Shapes-Revision.
- A query sent with a different X-Quipu-Require-Shapes-Revision returns 409 shapes_revision_mismatch.
- A server.replica hot standby continues to follow its source without configuration changes.

### Roll back

Roll the relays back to their prior release first, then the source. An old relay never sends X-Quipu-Shapes and keeps working against either source.

Unset QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES on the source to stop disclosing shape history to new sessions; upgraded relays then stay not ready until it is restored. Shape history already replicated to a relay is not recalled by rollback.

**Rollback packet:** `not supplied (draft)` — SHA256: unknown.

**Data-loss limit:** No source data is rewritten. A relay's local copy of shape history and coverage is replaced on its next verified coverage, and a rebuilt relay re-fetches it from the source.

**Release readiness:** incomplete: review_ref, approval_ref, status=ready, targets, affected exact versions, reviewed correction packet, reviewed rollback packet

**Required release approver:** Stiwi.

## w3id writer vocabulary: upgrade readers before writers

**ID:** w3id-writer-vocabulary-transition — **Status:** draft

**Affected:** chaski (versions unknown); shuttle (versions unknown); shantytown (versions unknown); camayoc (versions unknown)

**Target platforms:** unknown (draft)

Readers matching only historical vocabulary terms can miss new firings or transitions. Instance and signature identities must remain unchanged.

**Source:** `https://github.com/intigraph/chaski/pull/71`

### Detect

For a known firing and event ID, collect one native identity binding and populated controls in every explicit dataset. Read both historical and canonical predicates. Missing scope, duplicate bindings, denied/partial/stale reads or unknown installed versions are UNKNOWN.

**Canonical predicates:** `https://w3id.org/intigraph/camayoc/core/ns#eventId`

**Historical predicates:** `http://aegis.gastown.local/ontology/eventId`

### Correct

Operation: managed-reader-first-writer-upgrade/v1. Separate admission required.

**Correction packet:** `not supplied (draft)` — SHA256: unknown.

1. Install alias-capable readers and required shapes through the managed lane first.
2. Prove old and canonical fixtures each resolve one identity; duplicates, unknown terms and incomplete reads refuse.
3. Deploy the exact new writer artifact while retaining configured instance bases and signing identities.
4. Verify one admitted native canary and old-record recall; then resume the original schedule and observe its natural run.

### Prerequisites

- Exact affected releases and installed writer/reader/shapes digests are still unknown; this draft cannot ship.
- Quiesce only the admitted writer; preserve outbox, signing identity, original instance base and receipts.
- Capture a pre-upgrade backup and prove a functional restore before changing the store.

### Validate

- Known input event identity matches one native binding.
- Legacy record recall and canonical writer vocabulary pass together.
- Instance IRI and signed transition bytes are unchanged.
- Exact affected/target releases, platform artifacts and admitted command packet are bound before readiness.

### Roll back

Restore the prior writer and configuration via the managed inverse.

Retain dual readers and stop the scoped writer. Fix forward, or use a separately admitted pre-upgrade backup restore; an old-only reader rollback is unsafe.

**Rollback packet:** `not supplied (draft)` — SHA256: unknown.

**Data-loss limit:** Backup restore can lose post-backup writes and requires a separate data-loss admission. No re-key, replay of uncertain effects or signature rewrite.

**Release readiness:** incomplete: review_ref, approval_ref, status=ready, targets, affected exact versions, reviewed correction packet, reviewed rollback packet

**Required release approver:** Stiwi.
