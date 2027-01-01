# Breaking changes and running-system corrections

<!-- Generated from releases/changes/*.json; use just breaking render. -->

Draft records are incomplete and cannot satisfy release readiness. Doctor produces read-only plans; a plan never grants migration authority.

## Restoring an enforced store needs an explicit recovery choice

**ID:** enforced-restore-explicit-recovery — **Status:** draft

**Affected:** quipu 0.20.0

**Target platforms:** quipu 0.20.0: x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, x86_64-apple-darwin, aarch64-apple-darwin, x86_64-pc-windows-msvc

This affects everyone who restores a database copy with &#96;quipu store restore&#96; or &#96;Store::restore&#96;, if the copy comes from a store with enforced ownership. A store is enforced after &#96;quipu store adopt&#96; or an earlier &#96;quipu store restore&#96;. Up to 0.19.27 the restore succeeded without a question, and the original and the copy could then both be written under one store ID. Now the command exits with status 1, names --independent-recovery and creates no file. A scheduled recovery test or an emergency script stops there. &#96;quipu store adopt&#96; also refuses a copied enforced store now (#1835). Copies of stores that were never enforced still restore as before. &#96;quipu restore&#96; for full and text packs is unchanged. Each successful &#96;store restore&#96; now prints a warning on standard error and adds the fields &#96;exclusive&#96; (always false) and &#96;store_id&#96; to its JSON output, so a program that refuses unknown fields or any error output also stops.

**Source:** `https://github.com/intigraph/quipu/pull/1890`

### Detect

Search your backup, recovery and test scripts for &#96;store restore&#96;, &#96;store adopt&#96;, &#96;Store::restore&#96; and &#96;Store::adopt&#96;. Then check each snapshot, read-only, for the table ownership_enforcement. If it exists, the restore will be refused. On 0.20.0, &#96;quipu store status --db &lt;snapshot.db&gt;&#96; tells the same: INACTIVE is not affected, and a store ownership error on a copy means affected. Also find programs that refuse unknown fields in the JSON output or treat any error output as a failure. A snapshot that you cannot read, or a script that you have not checked, is unknown.

### Correct

Operation: explicit-independent-recovery/v1. Separate admission required.

**Correction packet:** `https://github.com/intigraph/quipu/blob/main/releases/packets/enforced-restore-explicit-recovery.md#correct` — SHA256: see `packet_sha256` in `releases/changes/enforced-restore-explicit-recovery.json`.

1. If the original store or a later one from the same line is healthy, keep using it and do not restore. The library call &#96;Store::transfer_local&#96; moves a healthy store on the same host and closes the original. It has no command.
2. Otherwise stop all of these stores, and make sure that nothing starts them again.
3. Run &#96;quipu store restore --independent-recovery &lt;snapshot.db&gt; --db &lt;new-path&gt;&#96;, or call &#96;Store::restore_independent&#96;. The new path must not exist yet. Use the same command instead of &#96;quipu store adopt&#96; on a copied file.
4. Start each follower of the store again with an empty database. The restored store has a new log epoch, and old followers stop with exit status 3.
5. Let scripts report the refusal and stop. Do not let them add --independent-recovery as an automatic second try. Each use is one person's decision about one snapshot.
6. If the refusal names an enrolled, retired, incomplete or malformed store, stop and keep the files. The option does not lift these refusals.

### Prerequisites

- Know which store each snapshot came from, and every store restored from it or moved from it later. The snapshot does not record what happened after it was taken.
- Be able to stop all of these stores and keep them stopped. Quipu cannot check this.

### Validate

- Without the option, restoring an enforced snapshot exits with status 1 and creates no file at the new path.
- With the option, the output has &#96;exclusive: false&#96; and the store ID of the source, and &#96;quipu store status&#96; on the new path says ENFORCED.
- Exactly one store of this line accepts writes. Check this yourself. The output is no proof of it.
- Restoring a copy of a store that was never enforced still works without the option.

### Roll back

Install the earlier release and remove --independent-recovery from your commands. 0.19.27 does not know the option and exits with status 2. The refusal is gone again, so check by hand that no other writer is running. The stored data has the same form in both versions.

0.19.27 opens, reads and writes a store that 0.20.0 restored. Going back does not undo a restore and does not stop a second writer. If two copies were written to, stop both, keep both databases with their ownership files, and compare them before you choose one.

**Rollback packet:** `https://github.com/intigraph/quipu/blob/main/releases/packets/enforced-restore-explicit-recovery.md#roll-back` — SHA256: see `packet_sha256` in `releases/changes/enforced-restore-explicit-recovery.json`.

**Data-loss limit:** The refusal itself loses nothing. A restore never contains what was written after the snapshot. If two copies were written to, choosing one drops the later writes of the other unless you carry them over.

**Release readiness:** incomplete: review_ref, approval_ref, status=ready

**Required release approver:** Stiwi.

## Upgrade the source before every relay, and rebuild relays from 0.19.27

**ID:** scoped-relay-shapes-source-first — **Status:** draft

**Affected:** quipu 0.20.0

**Target platforms:** quipu 0.20.0: x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, x86_64-apple-darwin, aarch64-apple-darwin, x86_64-pc-windows-msvc

This affects every server with a &#91;quipu.server.relay&#93; table, and the programs that read from it. Up to 0.19.27 a relay copied facts only, and answered any read from what it held, also while its source was away. Now it also requests the source's shape history and answers only what the source has signed. You notice this in five ways. (1) A relay upgraded before its source answers 503 &#96;bootstrap_incomplete&#96;. (2) A relay does not start on a database that 0.19.27 made: &#96;relay subscription changed or unverified, rebuild required&#96;. (3) With default settings, a relay that loses its source or restarts answers reads with 503 &#96;shapes_revision_unknown&#96; until it has connected again. (4) A query that names no graph of the relay, and other routes such as /stats and /search_nodes, get 403 &#96;outside_replica_scope&#96;. (5) /replica/ready answers 200 only if &#96;max_staleness_ms&#96; is set. Single stores and read-only standbys with &#91;quipu.server.replica&#93; are not affected. 0.19.27 has no graph-scoped replication, so no released setup uses it; new setups need the switch described in the packet.

**Source:** `https://github.com/intigraph/quipu/pull/1708`

### Detect

Search the configuration of every server for &#91;quipu.server.relay&#93;, and list each relay with its upstream and its children. Then search the clients of each relay for queries without FROM, FROM NAMED or &#96;graph&#96;, and for routes other than /query and keyword /search. After the upgrade, ask GET /replica/ready on each relay. 503 with &#96;bootstrap_incomplete&#96; means that the upstream is too old or does not send shape history. 503 with &#96;staleness_unknown&#96; means that max_staleness_ms is missing or the upstream is away. A relay or client that you have not checked is unknown.

### Correct

Operation: managed-source-first-relay-upgrade/v1. Separate admission required.

**Correction packet:** `https://github.com/intigraph/quipu/blob/main/releases/packets/scoped-relay-shapes-source-first.md#correct` — SHA256: see `packet_sha256` in `releases/changes/scoped-relay-shapes-source-first.json`.

1. Upgrade the source first. Relays on 0.19.27 keep following it.
2. Then upgrade the relays one by one, each upstream before its children. Stop the relay and set its database aside. Keep its key and its configuration.
3. Set &#96;max_staleness_ms&#96; under &#91;quipu.server.relay&#93;, for example 60000. Start 0.20.0 with an empty database. Children on 0.19.27 keep following the relay.
4. Wait until GET /replica/ready answers 200 with a &#96;shapes_revision&#96;. Only then send reads to the relay.
5. Name a graph of the relay in every query. Send all other reads to the source.
6. If reads must go on while the source is away, set &#96;request_shapes = false&#96; under &#91;quipu.server.relay&#93;. The relay then copies facts only, and every relay below it needs the same setting.
7. For graph-scoped credentials only: set &#96;request_shapes = false&#96;, or assign the shape histories under &#91;quipu.server.scoped_replication.shape_scopes&#93; and then start the source with QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES=true. Histories that are not assigned are not sent.

### Prerequisites

- Have room and time for each relay to copy its graphs again into an empty database.
- Keep the signing key of each relay. Its children trust this key.
- Plan where clients read while a relay is rebuilt or has lost its source.
- For graph-scoped credentials only: decide which follower may read which shape history, including its closed versions.

### Validate

- GET /replica/ready on each relay answers 200 with a &#96;shapes_revision&#96;. With &#96;request_shapes = false&#96; the revision is null.
- A query that names a graph of the relay returns the same rows as on the source and carries X-Quipu-Shapes-Revision.
- A query with a different X-Quipu-Require-Shapes-Revision gets 409 &#96;shapes_revision_mismatch&#96;.
- With a graph-scoped credential and the switch off, POST /replicate/stream with X-Quipu-Shapes: v1 gets 403.
- A read-only standby with &#91;quipu.server.replica&#93; keeps following its source without a change.

### Roll back

Go back from the last child up to the source. On each relay, remove &#96;max_staleness_ms&#96; and &#96;request_shapes&#96; first, because 0.19.27 refuses unknown fields in this table and does not start. On the source, remove &#91;quipu.server.scoped_replication&#93; if you added it.

0.19.27 opens the databases that 0.20.0 made, on the source and on the relays, and goes on copying. To stop sending shape history to graph-scoped followers, unset QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES and restart the source. Histories that were already copied stay on the relay.

**Rollback packet:** `https://github.com/intigraph/quipu/blob/main/releases/packets/scoped-relay-shapes-source-first.md#roll-back` — SHA256: see `packet_sha256` in `releases/changes/scoped-relay-shapes-source-first.json`.

**Data-loss limit:** No source data is changed. A relay holds only copies and can be built again from its source.

**Release readiness:** incomplete: review_ref, approval_ref, status=ready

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
