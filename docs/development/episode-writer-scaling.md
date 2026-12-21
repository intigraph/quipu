# Small episode writer scaling

Automatic embedding collects entity text while the writer is held, even when
inference itself is deferred. Loading every fact of a reused subject makes this
collection grow with its provenance history. Ordinary reference edges, binary
values and quoted triples contribute no embedding text.

The text reader now seeks between predicate keys and selects only literal value
ranges, plus reference values for `rdf:type`. These reads use the existing
`(entity, attribute, value, transaction)` primary key. No migration is required.
ROOT preference, named-only fallback, excluded predicates, description cohorts
and deferred stale-text checks keep the same text semantics. Work still depends
on the number of predicates and text-bearing values of touched subjects; this
does not bound arbitrarily large descriptions or literal collections.

Run the disposable scale control explicitly:

```sh
just test '--no-default-features --features shacl --lib episode::scaling_tests::small_episode_scale -- --ignored --nocapture'
```

It creates ROOT and a named graph at approximately 100k, 1M and 3M facts. One
reused subject owns 10% of the named graph as provenance references. Each sample
commits an activity, that subject and five event nodes through the episode tool,
with SHACL and deferred automatic embedding enabled. Resolution is disabled to
isolate writer work; the embedding provider is deterministic and local.

Each size has one warmup and six measured writes. Output includes synchronous
writer-path p50/p90, nested post-state validation timings and SQL statements
taking at least one millisecond. The test requires the largest writer p50 to stay
within 2x of the smallest, equal submitted fact counts and graph-scoped read-back
of every node. These native synchronous timings exclude HTTP scheduling and
inference after the writer is released; they are not HTTP latency quantiles.

With six samples, "p50" and "p90" are order statistics, not interpolated
quantiles: after sorting, p50 is the fourth sample (index 3) and p90 is the
sixth, the maximum (index 5), in `src/episode/scaling_tests.rs`. The 2x gate
compares those p50 values across sizes. A single slow write can change
the reported p90 without changing the gate.

The ordinary embedding tests also compare text with the full-history reader and
count actual SQLite VM instructions as reference history grows 100x. This
deterministic work bound complements the explicitly invoked timing control.
The fixture never opens a supplied or served store.

## GitHub delivery resolution

GitHub deliveries commonly carry an activity and a run or pull request while
referencing a repository whose unchanged metadata was already asserted. The
delivery control uses that payload partition and the producer's GitHub shapes,
with the fixture namespace substituted. It includes append-only activity labels
and a reused repository with a large provenance history.

```sh
EPISODE_SCALE_SIZE=1000000 just test --release --no-default-features --features shacl --lib episode::github_scaling_tests::github_delivery_scale -- --ignored --nocapture
```

The control separates advisory resolution from the synchronous writer phase,
following the two-phase HTTP handler's calls. It checks destination-graph
read-back and records nested SHACL timings and slow SQLite statements. These
native timings exclude HTTP admission, concurrent requests and remote embedding
inference; deployment acceptance must measure those separately. Resolution uses
a warm label cache and no embedding provider in this control.

Short ASCII labels now use occurrence bitmaps for Jaro matching. Each incoming
character selects the first unused matching position within its original
window, preserving the greedy match order and the score's floating-point
operations. This accelerates identifier-heavy label sets without exempting any
identifier from near-duplicate checks. Empty, Unicode and longer labels retain
the character-loop implementation. Tests compare score bits with `strsim`,
including transpositions, threshold equality and the 64-character boundary.
