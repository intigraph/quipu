# Search outcome accounting

Search outcome accounting distinguishes successful empty retrieval from a
transport failure, timeout, refusal, or unknown response. It does not change
ranking, context admission, query execution, or response bodies.

## Logical calls and coverage

One outer operation owns one terminal event. Nested search/query operations share
that scope. Native MCP forwarding shares its scope with HTTP and waits for MCP
projection to finish; an HTTP 200 followed by a projection error is an error.
HTTP timeout/refusal overrides a late blocking worker result.

Instrumented surfaces are the native HTTP and MCP adapters, local CLI search and
query commands, and public tool functions used by embedded callers. Compatibility
node/fact/hybrid search and stored queries use the same accounting. Low-level
store/evaluator calls are outside this contract. External forwarding is HTTP
unless the native adapter establishes shared ownership. Client headers alone do
not establish an execution surface. Remote CLI coverage is not asserted.

Embedded callers that need the typed `QueryResult` use
`quipu::observed_query_result`: one unscoped call records one `library` outcome,
and a call inside an adapter scope nests into that adapter's record.
`quipu::query_result` itself stays unobserved, so internal callers such as
acquisition, provider and read-authorization views add no series.

| Outcome | Meaning |
| --- | --- |
| `hits` | Validated nonempty retrieval, including a boolean ASK answer |
| `empty` | Validated empty candidate set or query relation; a `/search` or `quipu_search` zero also needs complete coverage |
| `no_context` | Candidates existed; the validated admission contract rejected all |
| `error`, `timeout`, `refused` | Failed execution/delivery; never semantic zeros |
| `unknown` | Missing, malformed, contradictory, or interrupted evidence, or a zero from an incomplete search |

Candidate, admitted-context and result cardinalities are independently nullable.
Missing metadata is not zero. SPARQL `ASK false` is one boolean answer.

A search that skips a graph can return HTTP 200 with no candidates. When
`search_scope.partial` is true, or a strict neighborhood search reports the
status `partial`, the missing part may hold the answer. Such a call counts once
as `unknown`, with `candidate_count` 0 and no zero kind or miss reason. Partial
coverage does not change the outcome when candidates were found: admitted
context stays `hits`, and rejected candidates stay `no_context`. The response
body is the same in all cases.

## Correlate a slow search

A `/search`, `/hybrid_search` or `/search_query` pipeline over 500 ms writes one
`search_phase_slow` line to the process log. Two of its fields connect that
line to a call and to the final merge of a parallel-graph search:

| Field | Meaning |
| --- | --- |
| `logical_call_id` | The random identity of the call that owns the request. The call's `search_outcome` line and its private journal event carry the same value. |
| `phase_ms.prefix_load` | Milliseconds spent loading IRI prefix bindings, which the merge uses to shorten entity IRIs. |

Join the two log lines on `logical_call_id`, not on time or duration. The value
is generated per call. It is not derived from the query, caller or session, and
it never becomes a metric label. It is `null` when no call owns the thread or
the system could not supply randomness. After a timeout, the blocking worker can
finish late and write its slow line after the `search_outcome` line.

`prefix_load` is `null` when the merge did not load bindings. This happens when
the request sets `verbose: true`, when the search failed before the merge, and
when the search did not use parallel graph execution. A measured `0` means the
load took less than one millisecond, which is usual when the store connection
already holds the bindings. The time is part of `search_tool`, so do not add the
two. A load that fails still reports its duration.

A large `prefix_load` shows that this request waited for the bindings. A small
one rules them out for that request only. Shard entries returned by
`explain: true` do not contain this phase, because the merge runs after every
shard has finished.

## Live metrics

`quipu_search_requests_total` counts terminal calls by bounded surface, operation
and outcome. `quipu_search_zero_results_total` counts only proven zero kinds:
`no_candidates`, `all_rejected`, and `empty_rows`.
`quipu_search_miss_reasons_total` uses a fixed reason vocabulary, with unknown
reasons grouped as `other` or `unknown`. Queries, graphs, caller identities and
raw reasons never become metric labels. Absent surfaces are not fabricated zero
series. Standalone processes have their own in-process counters; use journal
replay to collect their durable outcomes.

## Private capture

Set `QUIPU_SEARCH_JOURNAL_DIR` before process startup to an existing absolute
directory owned by the effective user with mode `0700`. Each process creates a
new random `search-<128-bit-hex>.jsonl` file, mode `0600`. Final symlinks and broad
permissions are refused. Appends are synchronous and synced before being counted
as written. This durability has a latency cost; measure it for your workload
before enabling capture. Capture failure does not fail the search request.

Events use schema `quipu-search-outcome/v1` and random logical-call IDs. Private
evidence includes bounded scrubbed query text, input/query fingerprints, selected
options, reported search scope, nullable revisions and bounded caller
declarations. Recognized credential forms are scrubbed, but this is best-effort
redaction, **not anonymization**. Keep journals private. Ordinary process logs
omit this evidence and caller provenance. Declared provenance is not authenticated
identity; missing fields remain unknown.

The writer accepts up to 16,383 bytes of encoded JSON plus one newline.
At 16,384 bytes of JSON or more, it counts `oversized` and skips that record.
A failed append preserves its possible partial tail and stops further appends
to that file. Capture metrics distinguish
`written`, `disabled`, `error` and `oversized`; the last-success timestamp is
absent until a durable append succeeds. Uninitialized capture has no health
series. Browser/Wasm capture is disabled. Process death before terminal capture
can lose a call; these journals do not establish complete crash-proof coverage.

No automatic deletion runs. Retain at least 30 days **and** all unresolved
evidence, including records not yet consumed or dispositioned by downstream RCA.
Never treat a replay cursor as an RCA disposition or deletion authorization.

## Bounded replay

Run the standard-library Python 3.11+ reader explicitly, or from your own reviewed
collector schedule:

```sh
python3 scripts/search-outcome-replay.py \
  --journal-dir /private/search-journal \
  --state /private/search-consumer/state.sqlite \
  --max-records 1000 --max-files 128
```

`--max-records` (default 1000) must be 1–100,000 and `--max-files` (default
128) must be 1–10,000; a value outside either range is refused before any
state is opened.

Both directories must already exist, be absolute, owned and private. State is
bound to the source directory identity. SQLite commits each validated event's
identity, fixed-label aggregate counts and source cursor atomically with full
synchronization. Metrics export reads bounded aggregate rows rather than
rescanning all historical events. Unknown state versions and nonempty legacy
state are refused; never reset state silently to get a healthy snapshot. Restarting,
re-reading, or encountering an identical duplicate does not recount it. A
conflicting identity or unknown/malformed record stops that file without
advancing past the evidence. An unterminated tail of up to 16,384
bytes waits for completion. If replay reads 16,385 bytes without a newline,
it reports an error and leaves the cursor before the record. Truncation,
replacement and missing known files are visible source gaps. File selection
rotates between bounded runs; directory enumeration refuses coverage beyond
100,000 entries. Consumer source-file history also has a 100,000-row ceiling;
exhaustion is a visible refusal requiring explicit archival/migration planning.

The reader prints Prometheus text and never executes a captured query or contacts
a service. Consumer state format is version 2. Its cumulative, deduplicated
families are `quipu_search_journal_requests_total`,
`quipu_search_journal_zero_results_total` and
`quipu_search_journal_miss_reasons_total`. Zero kinds require the same observed
counts as live counters; missing counts, booleans, unknowns and failures never
become zeros. Reasons use the fixed vocabulary. These names are separate from
live process counters. Do not
sum these families: HTTP/MCP events can appear in both. Filter by surface when
combining standalone CLI/library journal counts with live server counts.
Resetting consumer state resets these counters and discards deduplication history.

Health gauges report the current scan's errors, partial tails, source gaps,
backlog bytes, processed records, inspected/uninspected files and scan timestamp.
Nonzero errors or source gaps return exit 2 while preserving health output;
unreadable state or source returns exit 1 without a fabricated healthy snapshot.
An absent/stale collector timestamp is unknown coverage. Publish output atomically
through your collector; preserve failure output for health rather than silently
retaining a previous healthy snapshot.

This reader supplies capture consumption, not the scheduled RCA programme,
repair-seed creation, dashboard installation, or production acceptance proof.

## Counters-only collection

For aggregate accounting without query evidence, set
`QUIPU_SEARCH_COUNTERS_ONLY_ENABLED=true` and
`QUIPU_SEARCH_COUNTERS_ONLY_DIR` to an existing absolute, private (`0700`)
directory owned by the process user. Unix processes of that same user share
`counts.sqlite` (`0600`). HTTP, native MCP, local CLI and embedded tool calls
update the same bounded fixed-label counts. Low-level store/evaluator calls
remain outside the accounting boundary. Separate users and hosts need their own
admitted collection paths; an absent surface is unknown coverage.

This mode suppresses detailed journals even if `QUIPU_SEARCH_JOURNAL_DIR` is
also set, or the aggregate writer fails. Only the fixed metric labels already
used by semantic accounting, integer counts and capture timestamps reach the
database. No query text, query fingerprints, event IDs or caller declarations
are stored. An invalid flag value refuses aggregate capture and suppresses
journaling too. Unset or `false` restores the existing behavior; changing mode
requires restarting each participating process. Set the journal directory empty
when disabling if detailed capture must remain off.

Updates use a separate SQLite database and a five-millisecond lock deadline.
One terminal event performs one transaction; uncertain writes are never retried.
Failures remain visible in the static process diagnostic and, for scraped
processes, `quipu_search_counters_only_capture_total{outcome="error"}`. They do
not fail the query or fall back to a text journal. Read-only, malformed,
unowned, broad-permission or unsupported state refuses capture. State is not
silently reset. This synchronous durability has a cost: qualify latency and
resource usage before enabling it.

A separately reviewed collector can export the aggregate snapshot without
replaying any events. Export into the distinct
`quipu_search_aggregate_requests_total`,
`quipu_search_aggregate_zero_results_total` and
`quipu_search_aggregate_miss_reasons_total` families. Never add these to live
process counters for the same calls. Repeated exports do not increment counts.
Per-surface last-capture timestamps describe observed calls, not continuous
producer health. Independently verify collector/scrape freshness, expected
surfaces and process capture errors. Idle and missing callers cannot be told
apart from a cumulative counter alone.

Disabling collection retains aggregate state. Re-enabling resumes the retained
counts; deleting or replacing the state would reset counters and requires a
separate deliberate disposition. None of this enables daily RCA, creates repair
seeds, installs a collector, or provides production coverage by itself.

### Export a local snapshot

On Unix, run `quipu-search-metrics /absolute/private/directory 300` to write
Prometheus text to stdout. Supply the directory containing `counts.sqlite`
and a positive maximum capture age in seconds. Choose the age for your
expected traffic. The command opens an existing rollback-mode database
read-only. It needs no capture flags, graph store, or server.

Only `cli_local` and `library` appear. Each surface needs a recent request.
All cumulative series for that surface are retained, including older outcomes.
Missing or stale surfaces are **unknown**. An invalid snapshot or no fresh
local surface produces only `quipu_search_aggregate_collector_success 0`.
This is valid metrics output and exits successfully. Invalid arguments exit 2.

Check collector success, the presence of each expected surface, and the age of
`quipu_search_aggregate_export_timestamp_seconds` before using counts.
A missing or old export is unknown even if a cached success gauge reads 1.
Keep capture domains distinct and avoid counting overlapping server samples.
