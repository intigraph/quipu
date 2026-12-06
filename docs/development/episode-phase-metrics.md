# Episode writer phase metrics

`quipu_episode_phase_seconds{client,phase}` is a Prometheus histogram for the
blocking `/episode` continuation's writer-held work. Collection begins after
each writer acquisition and pauses before unlocking, including later locks
for deferred embedding application. All windows sum into one episode sample,
emitted after the blocking continuation ends. Reader-side preparation,
admission, lock acquisition wait and unlocked embedding inference are excluded.
The client uses the existing normalization and 32-client budget (including the
reserved `other` overflow). Payload names, graph IRIs and entity IDs are never
metric labels. No store reads are added to the metrics scrape.

Each attempt that acquired the writer contributes one observation for every fixed phase, including zero
for work it did not perform. Refusals, no-ops and unwinds count as attempts.
Requests refused before acquiring the writer do not contribute. Synchronous
work continues to be measured if its HTTP future is cancelled. Nested phases
pause their parents, so phase sums are additive across the attempt's writer windows.

| Phase | Work measured |
| --- | --- |
| `resolution` | Resolution index loading, query embedding, vector search and commit-time revalidation, excluding nested near-duplicate work |
| `near_duplicate` | Label candidate scoring, recorded non-identity lookups and strict new-entity adjudication |
| `shacl_validation` | Episode preflight and staged post-state SHACL gates, including context gathering |
| `insert` | Source-claim deduplication, assertion/retraction rows and SQLite's automatic index updates |
| `index_maintenance` | Lexical refresh, resolution label-cache maintenance and read-model maintenance |
| `provenance_and_graph` | Episode parsing/rendering, idempotency and presence checks, description/label reconciliation and graph registration, excluding nested phases |
| `commit` | Savepoint release/rollback and scoped outer commit; includes any SQLite commit/fsync performed there |
| `guards` | Transaction staging and governance guards, excluding nested insert/SHACL/commit work |
| `embedding` | In-lock automatic embedding text collection and any non-deferred automatic inference |
| `bookkeeping` | Remaining writer-window work, including authorization, telemetry, callbacks and audit processing outside the named scopes |

The categories describe code scopes, not individual SQL opcodes. SQLite index
work during inserts stays in `insert`; fsync cannot be separated from commit
without a lower-level profiler. Reentrant work is charged to its innermost
phase. Timer and registry overhead is small but is not a performance fix.

Mean seconds per attempted episode, by phase, for a selected caller:

```promql
sum by (phase) (rate(quipu_episode_phase_seconds_sum{client="github-ingress"}[10m]))
/
sum by (phase) (rate(quipu_episode_phase_seconds_count{client="github-ingress"}[10m]))
```

Writer-capacity seconds consumed per second, by phase:

```promql
sum by (phase) (rate(quipu_episode_phase_seconds_sum{client="github-ingress"}[10m]))
```

The phase histogram shares the existing duration bucket edges (5 ms through
30 s, then `+Inf`). Compare phase sums with writer-held counters and HTTP
duration separately; post-unlock work and queueing explain differences. A zero
phase means that scope performed no measurable work in an observed attempt;
an absent caller series means no observed writer window in this process.

This instrumentation leaves admission, authorization, validation and commit
ordering unchanged. Local tests establish timing scope and bounded exposition.
After normal deployment, use the live phase breakdown to select the dominant
cost. HTTP latency under two seconds and proportional writer-hold reduction
remain separate acceptance checks for the subsequent optimization.
