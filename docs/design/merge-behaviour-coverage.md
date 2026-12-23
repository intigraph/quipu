# Merge behaviour: competency and case coverage

This page maps the 18
[merge competency questions](../competency/merge-behaviour.md) and the C1–C8
cases of [merge-behaviour.md](merge-behaviour.md#5-cases) to the fixtures that
exist today. It claims nothing those fixtures do not test.

## What "covered" means here

The [native answer checker](../../benchmark/usecase-oracle/competency.py)
runs two C4 scenarios through both fork promotion and share reconnect in
temporary stores. Run it with the [oracle instructions](../../benchmark/usecase-oracle/README.md#native-competency-checks).
Each run isolates one merge and one single-valued ROOT slot.
The checker requires the requested path and case, a successful promotion,
exact facts, history multiplicities, transaction trace and declared report
fields. It compares the following answers with explicit fixtures.

| Question | Expected answer in this scope |
| --- | --- |
| Q1 | C4-ours writes only receive. C4-gate-as-of writes receive then decide. IDs span the actual before/after range and match the role pins. |
| Q2 | At Td the receive pin returns b and the decide pin returns c. At T0 the decide pin still returns a. |
| Q3 | C4-ours receives c with interval [Td,Td) and keeps b current. |
| Q6 | C4-gate-as-of closes b at Td in decide. C4-ours closes nothing. |
| Q7, Q8 | Neither capture has a negative interval or overlapping nonempty intervals. A zero-length receipt occupies no valid time. |

See [temporal inputs and expectations](../../benchmark/usecase-oracle/temporal_cases.py)
and [pinned answers](../../benchmark/usecase-oracle/asof_cases.py) for the exact
timestamps. The [adapter](../../examples/merge_native_oracle/observe.rs) runs
temporal SELECT for current and pinned values. It reads physical rows and
transaction metadata separately. This does not test lookup by arbitrary
merge ID or a store-wide scan.

The table below also maps related Rust assertions and Python expectations.
A behaviour test checks part of the answer at its own layer. Python controls
alone test the judge. Competency lint compiles contracts offline and cannot
execute the numbered prose questions. No suite answers all 18.

## Questions

| Q | Subject | Fixture | Coverage |
| --- | --- | --- | --- |
| 1 | Merge transactions, order, receive vs decide roles | Rust `c4_each_decision_is_sequenced_receive_then_decide` (`src/merge_core_tests.rs`), `decide_only_convergence_has_no_synthetic_receive_transaction` (`src/merge_session_tests.rs`); Oracle `expected_transactions` in `temporal_cases.py` | Native C4 subset |
| 2 | Value at a valid time, as known at a transaction | Rust `promoted_and_direct_corrections_answer_every_valid_time_alike` (`src/store/forks_valid_time_tests.rs`); Oracle `asof_cases.py` (C4-gate at both pins) | Native C4 pinned SELECT |
| 3 | Received then rejected values with no valid time | Rust `c4_ours_keeps_ours_and_leaves_only_a_receipt` (`src/store/forks_core_tests.rs`); Oracle C4-ours history records | Native C4 subset |
| 4 | Convergent slots and their decision | Rust `c2_convergent_is_flagged_writes_nothing_and_value_overrides`, `c2_convergent_base_restores_base_at_decision_time` (`src/merge_core_tests.rs`) | Planner flags convergence, continues without writes or replaces c with d. No merge-wide listing |
| 5 | Who decided a conflict, with which choice, when | Rust `deciding_theirs_finishes_the_merge_in_one_attributed_transaction` (`src/share_merge_decisions_tests.rs`) | Reviewer and decision file bound to transaction, chosen value checked. No decision timestamp assertion |
| 6 | ROOT values a merge closed, and when | Rust `c1a_one_side_theirs_keeps_authored_time_and_closes_base_at_their_close`, `c1c_one_side_delete_closes_at_their_close` (`src/merge_core_tests.rs`) | Native C4 subset |
| 7 | Any row ending before it starts | Rust helper `assert_interval_sanity` in `src/store/forks_core_tests.rs` (fork C4 and C7) | Native C4 slot only |
| 8 | Overlapping values in a single-valued slot | Rust `c4_theirs_never_overlaps_ours_in_valid_time` (`src/merge_core_tests.rs`) | Native C4 slot only |
| 9 | Applied and held slot counts | Rust `plan_merge_is_atomic_and_counts_applied_and_held` (`src/merge_core_tests.rs`); Oracle `expected_report` held counts | Planner checks (0,1), (3,0), (0,0). Native report lacks applied |
| 10 | Share and parent share a merge reconnected | Rust `clean_reconnect_writes_one_tx_with_two_provenance_parents` (`src/share_merge_tests.rs`), `missing_parent_refuses_before_merge` | Checks incoming ID, two provenance parents and missing-parent refusal. No explicit parent-share identity or source store check |
| 11 | ROOT values from a share and their authored time | Rust `clean_reconnect_writes_one_tx_with_two_provenance_parents` (`src/share_merge_tests.rs`) | Incoming value starts at manifest creation. No listing by share ID |
| 12 | Two peers that merged each other's shares agree | Rust `competency_q12_reciprocal_shares_agree_on_independent_edits`, `competency_q12_conflicting_shares_preserve_distinct_peer_values` ([`src/share_merge_tests.rs`](../../src/share_merge_tests.rs)) | Both peers agree on the tested slots after independent edits. On conflict, each keeps its own value and neither commits a transaction. |
| 13 | Facts a fork promotion carried, with own valid time and transaction | Rust `a_back_dated_correction_promoted_from_a_fork_supersedes_at_its_valid_time` (`src/store/forks_valid_time_tests.rs`), `fork_merge_carries_the_fork_writer_and_keeps_the_applier_as_home_principal` (`src/merge_carriage_tests.rs`) | Behaviour; original transaction ID is not asserted |
| 14 | Valid time at which promotion closed a ROOT reclaim | Rust `a_root_reclaim_after_the_fork_is_closed_at_promotion` (`src/store/forks_core_tests.rs`), `c7_root_reclaim_after_the_fork_is_clamped_to_td` (`src/merge_core_tests.rs`); Oracle C7 | Reclaimed a closes at promotion time Td |
| 15 | Held fork slots and their pending decision rows | Rust `held_only_partial_plan_records_pending_without_receiving_empty_data` (`src/merge_session_tests.rs`) | Partial; generic session fixture, no fork-promote fixture |
| 16 | Conflicts and convergent slots in a pendant decisions file | Rust `functional_driver_holds_base_then_resolves_and_ci_verifies`, `stale_decision_and_unknown_choice_are_refused` (`tests/git_pendant_merge.rs`) | One conflict resolved ours. Missing convergent row and complete resolution listing |
| 17 | Merged pendant reproduces byte for byte | Rust `ci_entrypoint_replays_historical_merges_and_has_a_positive_control` (`tests/git_pendant_merge.rs`) | Checks replay exit status. No direct byte comparison in this assertion |
| 18 | Expected, current and proposed values of a refused conditional write | Rust `competency_q18_stale_expectation_refuses_the_same_replacement_a_match_accepts`, `conditional_conflict_and_staged_cancellation_preserve_commit_boundary` ([`src/store/conditional.rs`](../../src/store/conditional.rs)) | At refusal, the isolated caller checks expected `draft`, current `review` and proposed `published` from the request and store. Retrying the same proposal with expected `review` succeeds. **Not answerable from the error** because `ConditionalWriteConflict` carries none of the three values. |

## Cases

| Case | Rust (merge core and stores) | Oracle fixtures | Notes |
| --- | --- | --- | --- |
| C1 one-side change | `c1a_*`, `c1b_ours_only_change_writes_nothing`, `c1c_*` (`src/merge_core_tests.rs`) | C1a–C1c, C1b-share-receipt | Incoming replacement or deletion closes a at Tt. Ours-only keeps b and adds just the empty receipt on share |
| C2 convergent change | `c2_*` (`src/merge_core_tests.rs`) | C2a–C2c | Continue preserves the ROOT interval. Override replaces c at Td |
| C3 set-valued divergence | `c3_set_valued_divergence_unions_without_conflict`, `c3e_bounded_union_over_the_bound_conflicts` | C3a–C3d | C3d empty base unreachable in runner. C3e tests detection only, lacks bounded-union decision fixtures |
| C4 card-one conflict by decision | `c4_*` (`src/merge_core_tests.rs`, `src/store/forks_core_tests.rs`), `the_write_gate_still_binds_an_open_second_value` | C4 per decision, C4-gate-as-of | Check receive before decide where both exist, and no writes for refused both or atomic defer |
| C5 delete vs replace | `c5_delete_vs_replace` | C5a, C5b, C5c | Check delete/replace in both directions and the clean many-valued result |
| C6 list-shaped property | `c6_whole_and_sequence_oracles` (`src/merge_lists_tests.rs`) | C6a–C6e (pendant projections) | Check sequence order and retained base on conflict. No store history |
| C7 ROOT reclaims after fork close | `c7_root_reclaim_after_the_fork_is_clamped_to_td`, `c7b_a_close_later_than_td_is_applied_as_is` (`src/merge_core_tests.rs`), `a_root_reclaim_after_the_fork_is_closed_at_promotion` | C7 | No C7b oracle |
| C8 idempotence and staleness | C8a `each_choice_promotes_once_and_a_reapply_is_a_noop`, C8b `undecided_deferred_and_stale_files_refuse_and_write_nothing` (`src/fork_merge_decisions_tests.rs`), C8c clean reconnect (Q10), C8d `c8d_merge_id_names_one_merge_of_one_input` | C8a–C8d (`replay_cases.py`) | No native second-action adapter for the full ID and filtered-log expectations |

The historical full temporal sweep results (fork-promote 22 PASS / 0 FAIL /
2 unreachable; share 19 PASS / 4 FAIL / 1 unreachable) come from the
revision named in the oracle README, and were not re-run for this page. The
oracle README still lists full C1–C8 qualification as open.

## Gaps to close before claiming competency coverage

- An executable runner that loads a merged store and answers each question.
- Q18: a refusal that records expected, current and proposed values.
- Q7 and Q8 as store-wide invariant checks, not per-case helpers.
- Q15 on the fork-promote path, and Q10's source store and Q13's original
  transaction asserted directly.

## Qualification and SPARQL scope

The [retained adapter controls](../demos/native-merge-oracle/README.md)
cover fork pins and refusals at their recorded revision.
The [share adapter](../../examples/merge_native_oracle/share_path.rs) and
[empty share receipt fixture](../../benchmark/usecase-oracle/share_receipt_case.py)
extend that work. Keep the four frozen generic no-op expectations separate
from the current share receipt rule. Clean-slot report fields, a native
pendant adapter, later repairs and full replay qualification remain open.

The [public entailment ledger](../../benchmark/public/results/sparql11-entailment.json)
records 16 RDF and 19 RDFS passes. Its other 35 entries are unsupported
(18 OWL Direct, 11 OWL RDF-Based, 4 RIF and 2 D).
The [runner's regime commitments](../../benchmark/public/sparql11_evaluation.py)
classify those four buckets as deliberate non-goals. These are recorded
per-case results, independent of this merge check. Neither the temporal
SELECT nor the ledger establishes full SPARQL 1.1 or regime conformance.
