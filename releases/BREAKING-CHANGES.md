# Breaking changes and running-system corrections

<!-- Generated from releases/changes/*.json; use just breaking render. -->

Draft records are incomplete and cannot satisfy release readiness. Doctor produces read-only plans; a plan never grants migration authority.

## Restoring an enforced store needs an explicit recovery choice

**ID:** enforced-restore-explicit-recovery — **Status:** draft

**Affected:** quipu (versions unknown)

**Target platforms:** unknown (draft)

&#96;quipu store restore&#96; and the library call &#96;Store::restore&#96; now refuse a snapshot of a store with enforced ownership. The command exits nonzero with a message naming --independent-recovery, and no destination is created. Before this change the restore succeeded and could leave two enforced writers sharing one store_id. Never-enforced (INACTIVE) snapshots still restore without the flag. &#96;quipu restore&#96; for full and text packs is unchanged. A successful &#96;store restore&#96; also prints a warning to stderr and adds &#96;exclusive&#96; (always false) and &#96;store_id&#96; to its JSON receipt.

**Source:** `https://github.com/intigraph/quipu/blob/main/docs/design/store-ownership.md`

### Detect

Search backup, recovery and test automation for &#96;store restore&#96; and &#96;Store::restore&#96;. For each source snapshot, open a read-only copy and check whether its schema contains the ownership_enforcement table. &#96;quipu store status&#96; is not enough: a copied snapshot of an enforced store reports an ownership error, not ENFORCED. A caller is affected if the table exists. Also find callers that treat any stderr output as failure or reject unknown receipt fields. An unreadable snapshot or an uninspected caller is UNKNOWN.

### Correct

Operation: explicit-independent-recovery/v1. Separate admission required.

**Correction packet:** `not supplied (draft)` — SHA256: unknown.

1. Do not add --independent-recovery to automation as a fallback after a refusal. Each use is an operator decision about one snapshot.
2. If the original owner or a successor is healthy, keep using it and do not restore. To move a healthy enforced store on the same host, use the local transfer operation, which fences the source.
3. For disaster recovery, first confirm that the original owner and every successor of that store_id are stopped and will not restart as writers.
4. Then run &#96;quipu store restore --independent-recovery &lt;snapshot.db&gt; --db &lt;new-path&gt;&#96;, or call &#96;Store::restore_independent&#96;. The destination must not exist.
5. If the refusal reports an enrolled, retired, incomplete or malformed source, stop. The flag does not lift those refusals. Preserve the files for reconciliation.
6. Bootstrap followers again: the restored store has a new log epoch.

### Prerequisites

- The exact affected and target releases are unknown until a release ships this change; this draft cannot ship.
- Callers outside the Quipu source tree have not been fully inventoried.
- Identify the original owner of each snapshot and every later successor. A snapshot carries no record of a retirement that happened after it was taken.

### Validate

- Without the flag, restoring an enforced snapshot exits nonzero and creates no destination or sidecar file.
- With the flag, the receipt reports &#96;exclusive: false&#96; and the source store_id, and the log epoch is new.
- Exactly one intended writer of that store_id is running. Quipu does not check this; the receipt is not evidence of exclusivity.
- Restoring a never-enforced snapshot still succeeds without the flag.

### Roll back

Return to the prior release. Restores of enforced snapshots then succeed without a warning again, so keep the manual check that no other writer is active. No stored data or schema changes in either direction.

Rolling back Quipu does not undo a restore, stop a second writer or merge diverged histories. Stop both writers, preserve both databases and their ownership files, and reconcile before choosing one owner.

**Rollback packet:** `not supplied (draft)` — SHA256: unknown.

**Data-loss limit:** The refusal loses no data. An independent recovery omits every write made after the snapshot. If two writers ran under one store_id, choosing one discards the other's later writes unless they are reconciled separately.

**Release readiness:** incomplete: review_ref, approval_ref, status=ready, targets, affected exact versions, reviewed correction packet, reviewed rollback packet

**Required release approver:** Stiwi.

## Network listeners require a write token by default

**ID:** network-listener-write-token — **Status:** draft

**Affected:** quipu (versions unknown)

**Target platforms:** unknown (draft)

quipu-server now exits before opening the store when a non-loopback or unverified HTTP listener lacks a nonblank write token. This includes wildcards, host names and read-only profiles. Numeric loopback and MCP stdio remain available without a token.

**Source:** `https://github.com/intigraph/quipu/blob/main/docs/book/src/getting-started/configuration.md#network-listeners`

### Detect

Inspect the effective bind address including --bind on every instance. Unless it is a numeric loopback socket, check for a nonblank auth_token under &#91;quipu.server&#93;.

### Correct

Operation: configure-listener-auth/v1. Separate admission required.

**Correction packet:** `not supplied (draft)` — SHA256: unknown.

1. Bind local services to 127.0.0.1 or &#91;::1&#93; with a port. For network access, provision auth_token under &#91;quipu.server&#93; and configure clients to send the matching bearer.
2. Only for deliberately open access, set allow_unauthenticated_non_loopback = true under &#91;quipu.server&#93; and verify the startup warning. Remote callers may write without credentials.
3. Restart each server and verify its effective listener and write policy.

### Prerequisites

- Confirm affected releases and target platforms before release.
- Inventory write clients and prepare private token storage.

### Validate

- Run quipu-server --check-config on the candidate file, then start with the intended arguments and verify /health.
- On a token-protected writer, verify an anonymous write returns 401 and an authorized test write succeeds.

### Roll back

Revert the server upgrade while retaining the token or loopback binding.

Keep the token or restrict network access before reverting. The old server permits open writes without a token.

**Rollback packet:** `not supplied (draft)` — SHA256: unknown.

**Data-loss limit:** No store format changes. Reverting cannot undo writes accepted during open access.

**Release readiness:** incomplete: review_ref, approval_ref, status=ready, targets, affected exact versions, reviewed correction packet, reviewed rollback packet

**Required release approver:** Stiwi.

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
