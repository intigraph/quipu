# Write refusal accounting

Quipu counts attempts rejected by instrumented store write gates. An HTTP
request rejected before reaching the store does not enter this count.
One rejected attempt with several violations contributes
one count. Successful writes and hypothetical `speculate` refusals contribute
none. Existing admission decisions and error responses are unchanged.

`GET /metrics` exposes
`quipu_write_refusals_total{reason,shape,graph,client}`. Reasons are `shacl`,
`policy`, `authority`, `owl`, `placement`, `cannot_verify`,
`operational_failure`, `conflict`, or `other`. A refusal does not prove that the
submitted facts are false: `cannot_verify` and operational failures explicitly
preserve that distinction.

Shape identifiers come from structured validation feedback. Missing metadata
is `unknown`, blank-node shapes are `anonymous`, and several distinct shapes
are `multiple`. Graph is the destination graph IRI. Quipu strips control
characters from shape and graph labels, keeps the first 256 characters of
each and uses `unknown` for empty or whitespace-only results. The client
label uses normalized request attribution, limited to 32 lowercase ASCII
letters, digits, dots, underscores or hyphens, with `unattributed` as the
fallback. The metrics endpoint escapes quotes and backslashes.

At most 1024 series are retained. Nine of them are reserved for
one overflow series per reason, so once 1015 distinct series exist, any new
combination is counted under its reason with shape, graph and client all set to
`other`. Counts by reason stay exact.

`GET /stats` and the MCP `quipu_stats` tool include `write_refusals` with
`total`, `by_reason`, `series`, `series_limit`, `event_record_failures`,
`counter_scope`, `reset_on_restart`, and `since_unix_seconds`. This process
snapshot is refreshed independently of graph-count caching. `/metrics` reads
in-memory counters and does not scan the event log or acquire the writer.

## Restart and history

Counters are process-local and reset on restart; they are not durable lifetime
counts. Prometheus can account for observed resets using, for example:

```promql
sum by (reason) (increase(quipu_write_refusals_total[30d]))
```

This query is an illustration, not a supported alerting contract. Its result is
an estimate over retained samples, not an audit count. Missing scrape
history or a missing series is unknown, not evidence of zero refusals.

The store attempts to record a `write.refused` event at a pre-write gate
or after rolling back a rejected write. Query `GET /events?types=write.refused`
for retained audit history. Old records may expire.
Events add `reason_code`, `shape`
(null when unavailable), and normalized `client` to the existing payload.
The payload includes the number of refused datums and up to 500 characters
of free-form reason text. It omits the datum bodies, but the reason can
still contain sensitive details. Event recording remains best effort
so an audit failure cannot mask the original refusal. Such failures increment
`quipu_write_refusal_event_failures_total` and `event_record_failures` in stats;
the refusal counter still advances.
