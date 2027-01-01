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

## Upgrade a replication source before its relays

**ID:** relay-log-epoch-source-first — **Status:** draft

**Affected:** quipu (versions unknown)

**Target platforms:** unknown (draft)

An upgraded &#91;quipu.server.relay&#93; sends expected_log_epoch when it resumes POST /replicate/stream from its saved cursor, with any request_shapes setting. An older source does not know that field and refuses the request with 422, so a relay that is upgraded before its source stops. The stop starts when the open stream closes, for example at the restart of the relay. The relay retries every 2 seconds and keeps its store and cursor. It never retries without the field, because that would drop the check. With request_shapes = true (the default), its reads and GET /replica/ready return 503 shapes_revision_unknown. With request_shapes = false, it still answers reads from the data it already covers, but that data no longer advances and GET /replica/ready returns 503 staleness_unknown. The other order has no stop: an upgraded source, or an upgraded relay with children, serves a client that sends no expected_log_epoch as before. Such a client does not get the new check, see the steps below. A client of your own that sends a wrong expected_log_epoch gets 400. A &#91;quipu.server.replica&#93; hot standby follows /changes and is unaffected.

**Source:** `https://github.com/intigraph/quipu/pull/2035`

### Detect

Read the relay's own log. A relay that was upgraded first repeats: relay upstream stream refused or unavailable (HTTP Some(422)): the upstream does not accept expected_log_epoch. Confirm with GET /version on the relay and on its upstream. On an upgraded source, the counter quipu_replicate_resumes_without_epoch_total in GET /metrics shows whether clients without the check remain. GET /replica/ready returning 503 rebuild is a different state: the source's log epoch really changed, and the relay needs a new copy.

### Correct

Operation: managed-source-first-relay-upgrade/v1. Separate admission required.

**Correction packet:** `not supplied (draft)` — SHA256: unknown.

1. Upgrade and restart the source. Older relays and other clients reconnect and continue from their cursors. Nothing below the source has to change in the same window.
2. Upgrade the relays later, from upstream to downstream. Each one resumes from its stored cursor and the log epoch it already saved. It needs no new copy.
3. If a relay went first and is stopped with 422, upgrade its source. The relay then reconnects without a restart. Do not delete its store, and do not reset its cursor.
4. Change your own clients to save source.log_epoch from the signed session or the as-of share manifest with the cursor, and to send it as expected_log_epoch when they resume. Do this only after every source they use is upgraded, because an older source answers 422.
5. Until a client sends the field, the source does not compare its epoch. After a new log epoch, a cursor of the old epoch whose number still exists gets 200 and the rows of the new epoch. The client must compare the log_epoch of the signed session with its own before it applies a row, and rebuild when they differ. The quipu applier does this.
6. After all clients are changed, restart the source and watch quipu_replicate_resumes_without_epoch_total on the source and on each relay that has children. A restart closes every stream, so each remaining client is counted when it reconnects. An open stream is not counted again.
7. If an upgraded relay reports rebuild, its saved epoch is no longer the source's epoch. Rebuild it from a fresh copy. Never put the new epoch on the old cursor.

### Prerequisites

- Exact affected and target releases are unknown until the release that ships this check is cut; this draft cannot ship.
- Inventory every POST /replicate/stream client below each source: relays at every level, and any client of your own.
- Know which of your own clients compare the log_epoch in the signed session with the one they saved. A client that does neither this nor sends expected_log_epoch cannot notice a new log epoch.

### Validate

- After the source upgrade, each older relay reports ready from GET /replica/ready with a source_tx that advances after a write to a subscribed graph.
- After the relay upgrade, the relay log shows no new refused line, and the same check passes.
- On the upgraded source, POST /replicate/stream with the current head as since returns 200 without expected_log_epoch, 400 with an old epoch, and 200 with the current epoch.

### Roll back

Roll back the relays first, then the source. An older relay works with an upgraded source, but an upgraded relay gets 422 from an older source.

New writes do not change the procedure. An older source does not compare log epochs for any client, so each client must check the signed session itself.

**Rollback packet:** `not supplied (draft)` — SHA256: unknown.

**Data-loss limit:** The check runs before any frame is sent and writes nothing. The source, the relay's store and its cursor are unchanged by a refusal.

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
