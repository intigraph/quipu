# Paired neighborhood retrieval

Keep the global baseline and leave neighborhood search disabled by default.
The frozen synthetic projects cannot establish a deployment advantage.

## Development comparison

Run the offline tests with `cargo test --no-default-features --features owl
--lib agent_search_tests::comparison -- --ignored --nocapture --test-threads=1`.
Capture stdout separately from stderr. Pass the paired development rows to
`python3 scripts/paired_search.py global off on` on stdin. The grid prints
aggregates only. The existing snapshot checks and v2 byte, call and deadline
limits apply. No model downloads or network requests are needed for the trial.

Each cell below gives **ranked / admitted / supported**. The first two count
distinct required non-schema subjects across calls. The last is binary per
task, including abstention for the negative. Each row represents one task,
with identical outcomes across two independent readers and five warm rounds.
Both strict arms used S=3, H=2, both directions, affects and Decision,
excluding seeds. Both reused the original question for seed discovery,
including on the focused follow-up. Only subclass and subproperty expansion
changed. All three used hybrid RRF k=60, alpha 0.5, limit 20.

| Class (required subjects) | Global | Strict off | Strict on |
| --- | --- | --- | --- |
| Original why (1) | 1 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 |
| Focused intent (1) | 1 / 1 / 1 | 0 / 0 / 0 | 1 / 1 / 1 |
| Historical policy (2) | 2 / 1 / 0 | 0 / 0 / 0 | 0 / 0 / 0 |
| Handoff (3) | 3 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 |
| Measured cost (0) | 0 / 0 / 1 | 0 / 0 / 1 | 0 / 0 / 1 |

Only the focused task found a title. Without inference it had no eligible
entity. With inference the correct decision ranked first on both calls,
failed subject coverage on the first and passed on the follow-up.
Global admitted the policy without the deployment. The other two global
answerable misses failed subject coverage. No partial calls or timeouts
occurred. Each successful answer cited all five required facts.

The reader uses the frozen fixture packet convention. Both arms embed the
same ROOT document reconstructed from the valid slice. Only admitted
subjects supply facts, including the two schema attachments for replacement
decisions. Compact strict rows must carry support keys. Expanded delivery
also charges the serialized evidence map reachable from admitted rows.
This measures a local extractive reader with fixture access, not a remote
agent resolving opaque references.

| Arm | nDCG / admitted recall | Answers | Abstentions | Calls | Bytes | Warm p95 / max ms |
| --- | --- | --- | --- | --- | --- | --- |
| Global | .555 / .375 | 1/4 | 1/1 | 60 | 23,900 | 2.070 / 2.411 |
| Strict off | 0 / 0 | 0/4 | 1/1 | 60 | 2,940 | .909 / .955 |
| Strict on | .250 / .250 | 1/4 | 1/1 | 60 | 11,690 | 1.823 / 1.936 |

Per-class cost cells show total bytes / nearest-rank p95 milliseconds.
Call counts apply to each arm.

| Class | Calls | Global | Strict off | Strict on |
| --- | --- | --- | --- | --- |
| Original why | 10 | 560 / 1.977 | 450 / .868 | 450 / .901 |
| Focused intent | 20 | 17,780 / 2.070 | 1,140 / .854 | 9,890 / 1.889 |
| Historical policy | 10 | 4,440 / 1.987 | 450 / .875 | 450 / .910 |
| Handoff | 10 | 560 / 2.106 | 450 / .955 | 450 / 1.055 |
| Measured cost | 10 | 560 / 1.886 | 450 / .854 | 450 / .836 |

Quality averages the four answerable tasks. Costs sum all ten measured
repetitions. Warm nearest-rank p95 includes packet construction. Failing
early on missing titles reduces work. These timings cannot establish
production performance.

For each pair, subtract global supported success from strict within task,
reader and round. Average repeats within task and sample whole projects
with replacement 10,000 times (seed 1662, percentile 95% intervals).
Architecture is one project. Every resample therefore reproduces the
point difference. Strict off scored −20 percentage points [−20, −20]
overall, −25 [−25, −25] on answerable tasks and −100 [−100, −100] on
focused intent. All remaining class differences including abstention
were 0 [0, 0]. Strict on scored 0 [0, 0] on every comparison. These
degenerate intervals give no estimate of between-project variation.

## Development selection

- For S=1, 3, 5 and 10, exact title search found one seed on one task.
  Rewriting an unambiguous label token to its title found one on two.
  Keep S=1 and 3 with rewriting. The original why question now ranked
  its evidence but still failed admission. There was only one label.
- All 16 seed count × hop combinations tied with both rules. Crossing
  the two retained seed counts with hops 1–4, three directions, narrow
  versus adding latest and dependsOn, and eight inference combinations
  gave 64/384 successful configurations on focused intent. All needed
  incoming traversal and both rules. Inverses added nothing. Keep S=1,
  H=1, incoming and bidirectional, narrow, without inverses.
- All 24 fusion settings tied at .500 nDCG and .250 admitted recall.
  Test alpha .25, .5 and .75 with RRF k=10, 30 and 60 or weighted
  normalization. Keep .5 with weighted and RRF k=60. The walk checked
  fewer than 50 edges and reached fewer than 500 nodes. Fewer than ten
  entities qualified. The 500/2000/5000 node, 50/150/300 hub and
  2×/4×/8× branch depth alternatives cannot bind, even at top five.
  These are bounds across the grid, not independently timed controls.
  Strict search uses 4×. No rare bridge or high-degree case was present.
- Cross both directions and both retained fusions with top 5, 10 and 20,
  one or two calls, compact or expanded. Only the 12 compact two-call
  settings retained focused success. Expanded peak packets cost 4,834
  bytes weighted and 4,898 RRF against 2,000 allowed. One call missed
  the follow-up. Weighted cost 11,640 bytes versus 11,800 RRF.

## Frozen comparison

Freeze the following pair before scoring the shipping project. Use two
calls when a follow-up exists. Keep the reader fixed across projects.
It extracts a delivered replacement with its type, schema and comment
for why and intent, uses the existing policy, handoff and cost rules,
and abstains on unfamiliar classes. Use the valid slice of each project
independently. No additional project-specific vocabulary is supplied.

- Baseline is global keyword top 20. Keyword, semantic, default hybrid
  and weighted hybrid (2×, top ten) tied on supported success and
  abstention. Keyword minimized bytes (18,970 versus 20,810, 23,900
  and 23,390) and p95 (1.438 versus 2.217, 3.358 and 3.338 ms).
- Candidate is strict alias rewriting, S=1, H=1, incoming affects,
  Decision, subclasses and subproperties, compact weighted fusion,
  alpha .5, top 20. It minimized p95 (1.854 ms) among the six tied
  weighted settings. Treat small timing differences as noise.

## Single holdout opening

The two finalists ran on shipping once after the freeze commit.
The current harness runs development only. Do not reuse shipping for
selection or a second test. Both arms issued ten calls per class (one per
reader and round). All calls were complete and within budget.

| Class | Ranked / admitted, both arms | Supported baseline / candidate | Bytes baseline / candidate | p95 ms baseline / candidate |
| --- | --- | --- | --- | --- |
| Freight | 0 / 0 | 0/1 / 0/1 | 500 / 450 | .961 / .772 |
| Release | 0 / 0 | 0/1 / 0/1 | 500 / 450 | .830 / .757 |
| Fees, absent | 0 / 0 | 1/1 / 1/1 | 500 / 450 | .791 / .763 |

Both arms scored 0/2 answerable, 1/1 abstention and 1/3 overall.
Keyword returned no candidates and strict found no seeds. No citations
were emitted, so citation precision is undefined. The fixed reader also
lacked rules for these new classes. Abstaining by default cannot show
that it distinguished a missing fact from a retrieval miss. Both nDCG
and admitted recall were zero. The paired difference was 0 percentage
points [0, 0] overall, in each class and in both strata across 10,000
shipping-project resamples. Keep this single project separate from
development. Gather fresh projects and validate reader coverage before
making any rollout decision.

## Fixed-set paired trial

`scripts/fixed_set_trial.py` checks a trial plan and scores paired outcomes
offline. It accepts synthetic plans only. Scoring real outcomes needs a
separately reviewed change. No trial has been run with it.

This design answers a smaller question than the project-level trial. It says
whether the candidate beat the baseline on one fixed query set. It cannot
support a claim about other projects, the −2 percentage point gates or a
decision to send traffic.

```bash
just search-eval test
just search-eval fixed-set check plan.json
just search-eval fixed-set score plan.json results.json --plan-sha256 <digest>
```

The decision rule is fixed in the code, and a plan that states another rule is
refused:

- The test is a one-sided exact McNemar test at alpha .05 over every
  discordant pair. A discordant pair is a task where only one arm succeeded.
- Fewer than 40 discordant pairs is `inconclusive`, whatever the split.
- The power plan assumes the candidate wins 75% of discordant pairs. At 40
  pairs it needs 26 wins, and the conditional power is 94.56%. That figure
  does not predict how many discordant pairs will occur.
- Ties are reported separately as both succeeded or both failed. They do not
  enter the test.
- There is one pass over the whole set. Missing, extra and repeated outcomes
  are refused, so a run cannot stop early or be extended.

`check` prints the plan digest. Record it before anyone sees an outcome,
because `score` refuses any other plan. A plan names the tasks and their
families, the query set digest, spent families, both arms with one shared
budget, the scoring procedure digest and the controls.

| Condition | Result |
| --- | --- |
| Fewer than 40 distinct task families | `check` reports infeasible and `score` refuses |
| Two tasks share a family, or independence is unknown | Counts only, no p-value |
| Scoring is not blind | Counts only, no p-value |
| A task class lacks a control, a control failed or none tests abstention | Counts only, no p-value |
| A spent family is in the set, or a control shares a family with it | Refused |

The script checks what the plan declares. It cannot prove that families are
independent, that assessors were blind or that the digest was recorded first.
It also cannot see an earlier scoring run. The custodian's records must show
those facts.

### Supported success versus warm per-call p95

Each letter marks a measured arm. Compare only within a split.
G is global hybrid, O strict off, I strict on, B the frozen keyword
baseline and C the frozen strict candidate.

```text
              0        0.5       1.0       1.5       2.0 ms
Development   |---------|---------|---------|---------|---
  2/5         |                                   I    G
  1/5         |                 O
Holdout       |---------|---------|---------|---------|---
  1/3         |              C   B
```

The holdout p95 values were .945 ms for B and .767 ms for C across
30 calls each. Total bytes were 1,500 and 1,350 respectively.

## Live latency evidence

The post-#1624 reference hour (December 19, 19:29–20:29 UTC) recorded
HTTP search p95 742.219 ms, vector phase p95 494 ms and 0.0511 requests/s
on one shard. It had 60/60 scrapes and no resets. The exact request mix
and historical build label were unavailable.

| Path | Matched one-hour HTTP p95 | Matched phase p95 | Change |
| --- | --- | --- | --- |
| Legacy | UNKNOWN | UNKNOWN | UNKNOWN |
| Strict | UNKNOWN | UNKNOWN | UNKNOWN |

No pair of one-hour windows with verified served revisions, configuration,
request mix, load and concurrency was available. For a future comparison
separate strict buckets from legacy before estimating quantiles. Compare
scope resolution, seed discovery, walk, scoped ranking, evidence admission
and serialization on strict traffic separately from legacy phase timings.
Neither vector means nor in-memory task timings estimate HTTP p95.
The [matched window check](search-evaluation.md#matched-latency-windows) tests
these matching rules on synthetic files only. The table above stays UNKNOWN.
