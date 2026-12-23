# Multi-file publication and ownership handoff: delivery evidence

This page records implementation status. It authorizes nothing. It does not
activate a mode, change a default, enroll a store or schedule a cutover.

This page maps five scenarios from four design documents to the source and
tests that exist today:

- [Per-graph writable stores](per-graph-writable-stores.md)
- [Per-graph ingest pilot](per-graph-ingest-pilot.md)
- [Multi-DB composition](multi-db-composition.md)
- [Explicit source retirement and ownership handoff](ownership-handoff.md),
  with its [plan](ownership-handoff-plan.md) and [model](ownership-handoff-model.md)

Those documents state requirements and intended behavior. Where this page and
a design document disagree about what is built, this page records what the
code does. The design text still states the target.

Every built item below is opt-in. Nothing is wired into a default startup
path. A build without the `ownership-witness-s3` feature mounts none of the
enrolled routes. That feature is in `full`, so the default build compiles
them, but they stay inactive until a configuration selects them.

## Scenario matrix

| Scenario | What exists on main | Evidence | Not delivered |
|---|---|---|---|
| Coordinated multi-file batches | A native library protocol: prepare, home COMMIT decision, per-file apply, then a PUBLISHED receipt vector ([`participant_commit.rs`](../../src/store/participant_commit.rs), exposed as `store::graph_owner::participant`). Bounded cross-file type dependencies ([`participant_deps.rs`](../../src/store/participant_deps.rs)). | `participant_commit_tests.rs`: `a_published_batch_returns_one_receipt_vector_and_both_files_show_the_new_cut`, `a_lost_reply_retry_returns_the_identical_vector_without_new_facts`, `the_same_id_with_different_bytes_or_principal_refuses_writing_nothing`, `a_held_participant_writer_refuses_the_batch_with_nothing_prepared`, `an_unrelated_file_commits_and_reads_while_participants_are_fenced`. `participant_deps_tests.rs`: `unbounded_or_ambiguous_dependencies_refuse_before_any_fence`. | No CLI or HTTP caller of `commit` or `recover`. HTTP `/update` refuses any update that spans writable files before writing (`update_route.rs`, test `m3_an_update_spanning_an_owner_and_another_file_is_refused_before_any_write`). Seeds still writes multi-graph batches to its legacy single file. Signed or scoped requests, embedding and reactive completion are not covered. |
| Interrupted publication | Recovery reconciles the home decision. Before COMMIT it aborts. After COMMIT it finishes the same batch. An applied but unpublished file refuses owner reads and writes until recovery, and composed reads see the old cut. | `participant_kill_tests.rs` (SIGKILL in a child process): `a_sigkill_before_the_decision_recovers_the_old_cut`, `a_sigkill_after_the_decision_or_any_apply_recovers_the_reference_tx_vector`. `participant_commit_tests.rs`: `a_crash_after_any_prepare_recovers_the_old_cut_and_keeps_the_id_consumed`, `a_crash_after_one_apply_hides_it_until_recovery_publishes_the_complete_cut`, `a_missing_home_keeps_an_applied_participant_fenced_for_reads_and_writes`, `a_damaged_intent_or_foreign_home_identity_stays_fenced_and_applies_nothing`. `graph_owner_set_read_cut_tests.rs`: `every_file_applied_but_unpublished_still_reads_as_the_old_cut`, `a_composition_cut_names_the_published_head_never_an_unpublished_batch`. | Recovery is a library call (`participant::recover`). No operator command or server startup step runs it. |
| Catalog recovery | Offline operator verbs with journals: `quipu pilot set-prepare`, `set-status` and `set-recover`; `set-admit`; `set-cutover`, which publishes one immutable catalog generation and resumes after interruption; single-graph `reverse` and set-wide `set-reverse` back to legacy at catalog R+1. Usage: [graph-set preparation](../book/src/recipes/graph-set-preparation.md). | `set_prepare_tests.rs`: `interrupted_import_rolls_back_every_member_then_resumes_the_sealed_cut`. `set_cutover_tests.rs`: `interruption_at_every_durable_edge_resumes_without_duplicate_boundaries`, `partial_fences_journal_members_and_changed_catalog_never_publish`. `routed_reverse_tests.rs`: `a_crash_after_each_step_resumes_to_the_identical_receipt`. `set_reverse_tests.rs`: `every_member_step_and_external_journal_gap_resumes_without_double_application`. | No multi-file backup bundle (catalog generation, per-file heads, pending intents and the publication vector together), and no restore that verifies one closed cut across files. Per-file SQLite backups remain the only backup primitive. No production cutover has been run. |
| Complete host handoff (A to B) | The [protected journal](../../src/store/ownership_journal.rs) and [enrolled startup](../../src/store/ownership_admission.rs) support witness admission and commit fencing. [Offline graph-set succession and local transfer](#ownership-transfer-boundaries) each have a narrower scope. | Model tests include `retirement_precedes_receipt_and_destination_admission` and `every_crash_boundary_keeps_retirement_and_requires_fresh_start`. Startup tests include `enrolled_disk_startup_refuses_before_migrations_and_adoption` and `stage_a_ownership_cannot_authorize_a_marked_handoff_store`. | Whole-store retirement on A and activation on B remain unproven. Non-owner intents, two-host qualification and rollout remain outstanding. |
| Blob sidecar lifecycle | Nothing. The design is consumer-gated ([multi-DB composition §7](multi-db-composition.md#7-the-blob-sidecar--references-in-the-graph-bytes-beside-it)). | None. There is no `blobs` table, no `urn:blob:` reference handling, no `GET /blob/<hash>` route and no `quipu blob gc`. | Everything: creation, attachment, reads, distribution and garbage collection that respects bitemporal reachability. No consumer has been named, so the gate has not opened. This is not recorded as Historical: nothing has superseded it. |

## Ownership transfer boundaries

**Offline graph-set succession.** After reversal, `quipu pilot set-retire`
retires the pilot owner to legacy ROOT. The [pilot CLI](../../src/cli_pilot_retire.rs#L31)
[dispatches both successor commands](../../src/cli_pilot_retire.rs#L104)
to `PilotRetire::successor`. Both default to dry runs.

- With `--execute`, `set-activate` checks the retirement and destination,
  [runs the successor transition](../../src/store/ownership_successor.rs#L201)
  and [activates the witness](../../src/store/ownership_successor.rs#L115)
  if it is still retired. The [activation regression](../../tests/pilot_set_reverse.py#L182)
  covers recovery from a lost reply and idempotent retry.
- With `--execute`, `set-write` requires matching active authority and a
  reversed member graph. It [writes to the enrolled legacy store](../../src/store/ownership_successor.rs#L239)
  through the [`ownership_operation` commit scope](../../src/store/ownership_scope.rs#L117-L128).
  The [write regression](../../tests/pilot_set_reverse.py#L230) rejects a
  stale generation and a wrong epoch, then reopens the database to verify
  the graph, subject, predicate and string value written with fresh authority.

**Same-host transfer.** [`Store::transfer_local`](store-ownership.md#local-transfer)
moves an unenrolled, enforced store to a new local path and fences retained
writers on the original file. The [local transfer tests](../../src/store/ownership_transfer_tests.rs)
cover this separate library operation. Previously, a copy could be adopted while
the original writer continued to commit. Unproven adoption now refuses.
Neither path proves exclusive transfer
of a whole store between hosts.

## Refusals that stay in place

These single-owner refusals are current behavior, and no change described here
relaxes them:

- An enforced copy refuses both SQL writes and `adopt`. Copying
  its sidecar cannot carry ownership to a new path or host
  (`ownership_tests.rs`: `ownership_copy_refuses_sql_writes_and_unproven_adoption`,
  `ownership_copying_the_sidecar_cannot_launder_a_new_path_or_host`).
- An enrolled database refuses ordinary open, deserialization and stage-A
  adoption before migrations. Only `Store::open_enrolled` reaches a writable
  handle, after witness admission. Callers include offline `set-write`
  and opt-in `[quipu.graph_sets]` startup with `legacy_witness_config`
  ([graph-set preparation](../book/src/recipes/graph-set-preparation.md#restart-with-an-enrolled-legacy-writer)).
- A routed graph refuses writes through the legacy file. Its fence refuses a
  caller that bypasses the router ([`graph_router.rs`](../../src/store/graph_router.rs)).
- A graph owner's native writer lease excludes `adopt` and every other writer
  on the same file.

## Historical statements

Each of these was accurate when written and has since been superseded. Read
them as history, not as a description of `main`.

| Document | Statement | Superseded by |
|---|---|---|
| [ownership-startup-boundary.md](ownership-startup-boundary.md) | Title "enrollment is unavailable"; "every enrolled writable startup refuses"; "No production path sets a pin: there is no enrollment API" | S1 `Store::open_enrolled`, `quipu pilot enroll`, and graph-set startup with `legacy_witness_config` |
| [ownership-handoff-model.md](ownership-handoff-model.md) | "Nothing in `Store`, adoption, restore, commit hooks, replication, startup or the CLI calls it" | The journal, S1 admission `pilot enroll`, `pilot retire` and the offline graph-set successor commands use the model's records and codec. Adoption, restore and replication still do not |
| [per-graph-ingest-pilot.md](per-graph-ingest-pilot.md) | "The composed `/query` read transport (`routes_with_reads`) is still NOT mounted" | `POST /owner/query` is mounted when `[quipu.ingest_pilot.reads]` is configured |
| [Multi-DB composition (book)](../book/src/architecture/multi-db.md) | "Not built: the full fail-loud cross-DB limit surface (quipu #77)"; "library API today — no config or CLI surface yet" | §6 limits are enforced; `[[quipu.attachments]]` and `quipu db attach --list` exist |
