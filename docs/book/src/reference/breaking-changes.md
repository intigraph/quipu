# Breaking changes and running-system corrections

<!-- Generated from releases/changes/*.json; use just breaking render. -->

Draft records are incomplete and cannot satisfy release readiness. Doctor produces read-only plans; a plan never grants migration authority.

## Upgrade the source before every pinned relay

**ID:** scoped-relay-shapes-source-first — **Status:** draft

**Affected:** quipu (versions unknown)

**Target platforms:** unknown (draft)

By default, every pinned relay sends X-Quipu-Shapes: v1 and requires a verified shapes_v1 revision for coverage, whether it uses full-store or scoped credentials. A relay with request_shapes = false under &#91;quipu.server.relay&#93; sends no such header, copies facts only and reports its shapes revision as unknown. If you upgrade the relay before its source, the relay may apply facts but rejects coverage without a verified revision. Readiness and reads return 503. Only scoped credentials require QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES=true on the upgraded source. Without that grant, the source rejects a scoped stream request for shapes with 403. An unscoped &#91;quipu.server.replica&#93; hot standby following /changes is unaffected and needs neither the header nor the grant.

**Source:** `https://github.com/intigraph/quipu/pull/1708`

### Detect

Check GET /replica/ready on each pinned relay configured under &#91;quipu.server.relay&#93;. If it returns 503 with shapes_revision_unknown or bootstrap_incomplete and the relay keeps reconnecting, check the source version regardless of credential type. If POST /replicate/stream with X-Quipu-Shapes: v1 returns 403 for a scoped credential, check the source's scoped shapes grant.

### Correct

Operation: managed-source-first-relay-upgrade/v1. Separate admission required.

**Correction packet:** `not supplied (draft)` — SHA256: unknown.

1. Upgrade the source first for every pinned relay. Existing relays keep working because they do not request shapes.
2. For scoped credentials only, either set request_shapes = false on the relay, which copies granted facts without shape history, or set QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES=true on the source and restart it. Granting it exposes all shape history, including closed versions, to every follower admitted by that scoped replication profile. Binding a different profile resets the grant.
3. Upgrade relays in order from upstream to downstream. A relay upgraded first stays unready until its source supports shapes and, for scoped credentials, grants access.
4. Confirm each upgraded relay reports ready with a shapes_revision before routing reads to it. With request_shapes = false, expect ready with a null shapes_revision, and route no reader that requires a revision to it.

### Prerequisites

- Exact affected and target releases are unknown until the release that ships shape replication is cut; this draft cannot ship.
- Decide, per graph-scoped source, whether every follower admitted by its scoped replication profile may read the store's entire shape history, including closed versions. Graph grants still bound all fact data, but shape history is store-wide.
- Inventory every pinned relay and its upstream source. Identify which relays use scoped credentials and which use full-store credentials.

### Validate

- GET /replica/ready on each upgraded relay returns ready with a shapes_revision, and reads carry X-Quipu-Shapes-Revision. With request_shapes = false, shapes_revision is null, the header is unknown and a read that requires a revision returns 409.
- A query sent with a different X-Quipu-Require-Shapes-Revision returns 409 shapes_revision_mismatch.
- A server.replica hot standby continues to follow its source without configuration changes.

### Roll back

Roll the relays back to their prior release first, then the source. An old relay never sends X-Quipu-Shapes and keeps working against either source.

To revoke scoped access to shape history, unset QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES on the source and restart the source. The running policy retains the grant until restart. After restart, verify that POST /replicate/stream with a valid scoped credential and X-Quipu-Shapes: v1 returns 403. Upgraded relays that request shapes with scoped credentials stay unready while access is revoked. Rollback cannot recall shape history already replicated.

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
