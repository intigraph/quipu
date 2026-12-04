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
taking at least one millisecond. The test requires median writer time to stay
within 2x across sizes, equal submitted fact counts and graph-scoped read-back
of every node. These native synchronous timings exclude HTTP scheduling and
inference after the writer is released; they are not HTTP latency quantiles.

The ordinary embedding tests also compare text with the full-history reader and
count actual SQLite VM instructions as reference history grows 100x. This
deterministic work bound complements the explicitly invoked timing control.
The fixture never opens a supplied or served store.
