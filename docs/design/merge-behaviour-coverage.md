# Merge behaviour: competency and case coverage

Checked 2026-12-19. This page maps the 18
[merge competency questions](../competency/merge-behaviour.md) and the C1–C8
cases of [merge-behaviour.md](merge-behaviour.md#5-cases) to the fixtures that
exist today. It claims nothing those fixtures do not test.

## What "covered" means here

No executable suite answers the 18 questions. `src/competency.rs` lints and
compiles competency contracts offline; it does not run them, and the questions
file is not a competency contract it can load. Each fixture below tests the
**behaviour a question asks about** (for example, that a receipt transaction
precedes its decision transaction). None runs the question as a query against a
merged store and checks the answer. A row marked "behaviour" is therefore
evidence the data needed to answer the question is written correctly, not
evidence the question can be answered.

Fixture kinds:

- **Rust**: a unit or integration test in this repository, run by `just check`.
- **Oracle**: a Python fixture in `benchmark/usecase-oracle/`. The judge
  controls run with
  `python3 -m unittest discover -s benchmark/usecase-oracle -p 'test_*.py'`;
  scoring the native merge needs the `merge_native_oracle` example and is a
  manual run (see that directory's README). These validate the judge, not the
  merge, unless run against a native capture.

## Questions

| Q | Subject | Fixture | Coverage |
| --- | --- | --- | --- |
| 1 | Merge transactions, order, receive vs decide roles | Rust `c4_each_decision_is_sequenced_receive_then_decide` (`src/merge_core_tests.rs`), `decide_only_convergence_has_no_synthetic_receive_transaction` (`src/merge_session_tests.rs`); Oracle `expected_transactions` in `temporal_cases.py` | Behaviour |
| 2 | Value at a valid time, as known at a transaction | Rust `promoted_and_direct_corrections_answer_every_valid_time_alike` (`src/store/forks_valid_time_tests.rs`); Oracle `asof_cases.py` (C4-gate at both pins) | Behaviour; the oracle pins need a native capture |
| 3 | Received then rejected values with no valid time | Rust `c4_ours_keeps_ours_and_leaves_only_a_receipt` (`src/store/forks_core_tests.rs`); Oracle C4-ours history records | Behaviour |
| 4 | Convergent slots and their decision | Rust `c2_convergent_is_flagged_writes_nothing_and_value_overrides`, `c2_convergent_base_restores_base_at_decision_time` (`src/merge_core_tests.rs`) | Behaviour |
| 5 | Who decided a conflict, with which choice, when | Rust `deciding_theirs_finishes_the_merge_in_one_attributed_transaction` (`src/share_merge_decisions_tests.rs`) | Behaviour, share path only |
| 6 | ROOT values a merge closed, and when | Rust `c1a_one_side_theirs_keeps_authored_time_and_closes_base_at_their_close`, `c1c_one_side_delete_closes_at_their_close` (`src/merge_core_tests.rs`) | Behaviour |
| 7 | Any row ending before it starts | Rust helper `assert_interval_sanity` in `src/store/forks_core_tests.rs` (fork C4 cases only) | Partial; no store-wide check |
| 8 | Overlapping values in a single-valued slot | Rust `c4_theirs_never_overlaps_ours_in_valid_time` (`src/merge_core_tests.rs`) | Partial; C4 only, no store-wide check |
| 9 | Applied and held slot counts | Rust `plan_merge_is_atomic_and_counts_applied_and_held` (`src/merge_core_tests.rs`); Oracle `expected_report` held counts | Behaviour |
| 10 | Share and parent share a merge reconnected | Rust `clean_reconnect_writes_one_tx_with_two_provenance_parents` (`src/share_merge_tests.rs`), `missing_parent_refuses_before_merge` | Behaviour; "from which store" is not asserted |
| 11 | ROOT values from a share and their authored time | Rust `c1a_one_side_theirs_keeps_authored_time_and_closes_base_at_their_close`; `resumed_inputs_selection_and_authored_time_are_bound_before_writes` (`src/merge_parent_tests.rs`) | Behaviour |
| 12 | Two peers that merged each other's shares agree | None | **Not covered** |
| 13 | Facts a fork promotion carried, with own valid time and transaction | Rust `a_back_dated_correction_promoted_from_a_fork_supersedes_at_its_valid_time` (`src/store/forks_valid_time_tests.rs`), `fork_merge_carries_the_fork_writer_and_keeps_the_applier_as_home_principal` (`src/merge_carriage_tests.rs`) | Behaviour; original transaction ID is not asserted |
| 14 | Valid time at which promotion closed a ROOT reclaim | Rust `a_root_reclaim_after_the_fork_is_closed_at_promotion` (`src/store/forks_core_tests.rs`), `c7_root_reclaim_after_the_fork_is_clamped_to_td` (`src/merge_core_tests.rs`); Oracle C7 | Behaviour |
| 15 | Held fork slots and their pending decision rows | Rust `held_only_partial_plan_records_pending_without_receiving_empty_data` (`src/merge_session_tests.rs`) | Partial; generic session fixture, no fork-promote fixture |
| 16 | Conflicts and convergent slots in a pendant decisions file | Rust `functional_driver_holds_base_then_resolves_and_ci_verifies`, `stale_decision_and_unknown_choice_are_refused` (`tests/git_pendant_merge.rs`) | Behaviour |
| 17 | Merged pendant reproduces byte for byte | Rust `ci_entrypoint_replays_historical_merges_and_has_a_positive_control` (`tests/git_pendant_merge.rs`) | Behaviour |
| 18 | Expected, current and proposed values of a refused conditional write | Rust `conditional_conflict_and_staged_cancellation_preserve_commit_boundary` (`src/store/conditional.rs`) | **Not answerable**: the refusal is `ConditionalWriteConflict` ("conditional write revision conflict") and carries none of the three values |

## Cases

| Case | Rust (merge core and stores) | Oracle fixtures | Notes |
| --- | --- | --- | --- |
| C1 one-side change | `c1a_*`, `c1b_ours_only_change_writes_nothing`, `c1c_*` (`src/merge_core_tests.rs`) | C1a–C1c, C1b-share-receipt | |
| C2 convergent change | `c2_*` (`src/merge_core_tests.rs`) | C2a–C2c | |
| C3 set-valued divergence | `c3_set_valued_divergence_unions_without_conflict`, `c3e_bounded_union_over_the_bound_conflicts` | C3a–C3d | |
| C4 card-one conflict by decision | `c4_*` (`src/merge_core_tests.rs`, `src/store/forks_core_tests.rs`), `the_write_gate_still_binds_an_open_second_value` | C4 per decision, C4-gate-as-of | |
| C5 delete vs replace | `c5_delete_vs_replace` | C5a, C5b, C5c | |
| C6 list-shaped property | `c6_whole_and_sequence_oracles` (`src/merge_lists_tests.rs`) | C6a–C6e (pendant projections) | No store history |
| C7 ROOT reclaims after fork close | `c7_*` (`src/merge_core_tests.rs`), `a_root_reclaim_after_the_fork_is_closed_at_promotion` | C7 | |
| C8 idempotence and staleness | `c8d_merge_id_names_one_merge_of_one_input`, `legitimate_parent_remainder_applies_and_replay_writes_nothing` (`src/merge_parent_tests.rs`), `p1_pending_resume_is_sequenced_idempotent_and_only_applies_the_remainder` | C8a–C8d (`replay_cases.py`) | C8a–C8c have oracle fixtures only |

The last recorded native oracle results (fork-promote 22 PASS / 0 FAIL /
2 unreachable; share 19 PASS / 4 FAIL / 1 unreachable) are historical, from the
revision named in the oracle README, and were not re-run for this page. The
oracle README still lists full C1–C8 qualification as open.

## Gaps to close before claiming competency coverage

- An executable runner that loads a merged store and answers each question.
- Q12: a two-peer fixture that merges each side's share and compares values.
- Q18: a refusal that records expected, current and proposed values.
- Q7 and Q8 as store-wide invariant checks, not per-case helpers.
- Q15 on the fork-promote path, and Q10's source store and Q13's original
  transaction asserted directly.
