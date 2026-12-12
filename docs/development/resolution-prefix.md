# Shared prefixes in label resolution

Short ASCII label matching skips the identical leading characters when
building Jaro occurrence bitmaps, matching positions and counting
transpositions. Greedy matching pairs each such character with its own
position: every earlier position was consumed by the preceding character.
The matches still contribute to the score and to the original matching window.
Only the first four prefix characters contribute to the Winkler boost.

This saves work for canonical names with a common prefix, such as
`github.activity.`. It preserves candidate scores, thresholds and ordering.
Unicode and labels longer than 64 characters retain the existing matcher.

Run the exact-score controls against `strsim`, including shared prefixes,
repeated characters, transpositions, Unicode and the 64-character boundary:

```sh
just test --release --no-default-features --features shacl --lib resolution::jaro::tests
```

The existing disk-backed GitHub probe measures complete library processing:

```sh
EPISODE_SCALE_SIZE=3000000 EPISODE_SCALE_SAMPLES=5 EPISODE_SCALE_BUDGET_SECONDS=10 just test --release --no-default-features --features shacl --lib github_delivery_scale -- --ignored --nocapture
```

Matched release runs on the same host, five warm deliveries per run:

| Mean seconds per delivery | Before | After |
| --- | --- | --- |
| Complete processing | 2.355 | 0.928 |
| Reader preparation | 2.069 | 0.846 |
| Writer-held processing | 0.286 | 0.083 |

The candidate batch took 4.642 seconds, passing the ten-second gate. Its
individual deliveries took 0.778–1.101 seconds. Both runs use the same payloads
and three-million-fact fixture: a named graph, a reused workflow run, SHACL
and cached label resolution. Fixture construction and the cold delivery are
excluded. These observed means include host and storage variation. This
control has no embedding provider or HTTP contention; its result alone
cannot establish deployed HTTP acceptance.

## Attribution lookup under the writer

Revising a reused workflow run's description looks up the episode that wrote
its previous text. The former primary-key scan filtered the transaction inside
the index but still visited the subject's attribution history. It took up to
343 ms in the same three-million-fact probe.

The lookup now counts at most 257 transaction-index entries. Transactions with
at most 256 facts use that index; larger transactions retain the former
primary-key path, avoiding an unbounded scan of a bulk load. Both paths keep
the original graph, assertion and transaction filters and value ordering.
Closed historical claims remain visible to attribution. A differential test
compares both paths with the former query, and a SQLite instruction-budget
test checks that small transactions avoid scanning 5,000 prior attributions.
