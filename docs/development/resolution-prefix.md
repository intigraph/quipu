# Shared prefixes in label resolution

For nonempty ASCII names and labels up to 64 bytes, the matcher builds
one occurrence bitmap per character in the incoming name. Every candidate
label reuses those bitmaps. A shared 16 KiB table gives the positions in
range for each of the 32 possible Jaro radii and 64 label positions.

Greedy matching pairs the earliest compatible occurrences of each character.
If one occurrence is too early for the other, it is too early for every
later occurrence on that side. Scanning the label against the name therefore
selects the same positions as scanning the name against the label.
The lowest available bit selects the first match in the window.

Identical leading characters pair with their own positions because every
earlier position is already consumed. The matcher skips these positions in
the search and transposition count. They still contribute to the score and
the original window size. Only the first four contribute to the Winkler boost.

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
