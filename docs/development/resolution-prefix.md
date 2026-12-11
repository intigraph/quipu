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
EPISODE_SCALE_SIZE=3000000 EPISODE_SCALE_SAMPLES=5 just test --release --no-default-features --features shacl --lib github_delivery_scale -- --ignored --nocapture
```

Before the prefix optimization, five warm deliveries averaged 2.355 seconds:
2.069 seconds in preparation and 0.286 seconds under the writer. The fixture
has three million historical facts, a named graph, a reused workflow run,
SHACL and cached label resolution. Fixture construction and the cold delivery
are excluded. This control has no embedding provider or HTTP contention;
its result alone cannot establish deployed HTTP acceptance.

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
