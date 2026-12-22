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
