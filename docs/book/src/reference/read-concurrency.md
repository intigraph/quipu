# Read concurrency: read pool, read processes and replicas

Quipu can serve reads three ways. They solve different problems, so pick by
the problem, not by the name.

| Topology | What it is | Use it for | Default |
|---|---|---|---|
| **In-process read pool** | N read-only SQLite connections inside the server process, beside the one writer | Concurrent reads. This is "multi-read" on every server. | **On**, `read_pool_size = 4` |
| **Read processes** | Separate read-only worker processes under one memory budget; the primary forwards reads to them | Memory isolation of read work from the writer process | **Off**, `read_processes = 0` |
| **Replicas / relays** | Separate follower servers that apply the primary's change stream | Reads on another host, failover, offline crew hosts | Off (configured per follower) |

## In-process read pool (the default multi-read)

Reads take one of `read_pool_size` read-only connections; writes keep the
single FIFO writer connection. SQLite WAL lets those readers run alongside the
writer. Requests wait (in admission) for a free reader until their budget runs
out. See [REST API: Read Concurrency](rest-api.md#read-concurrency) for the
measurement behind the default.

Size it to cores and to the read mix: each reader is one connection with its
own page cache, and concurrent scans contend for memory bandwidth. Watch
`quipu_store_wait_seconds_total` on `/metrics`: rising wait means callers are
queueing for the store. The counter is per caller and endpoint and includes
time spent waiting behind the writer, so it is a saturation signal, not a
reader-queue measurement by itself. `read_pool_size = 0` makes every read serialise behind the writer
(the rollback).

### Prefix bindings before serving

JSON results are compacted with the prefix bindings that the retained shape
history established, so a compact response needs every shape version ever loaded
to have been parsed once. The server does that at startup, on its own thread and
read-only connection. All of the process's connections to that database share
the result: the pool, a connection opened later, and reads inside a
[shared query](#identical-overlapping-queries). A newly loaded shape version
costs only its own parse, once.

The listener waits at most `[quipu.search] startup_warm_wait_ms`, counted from
the start of the replay. It is the same setting, and the same reasons to raise
it, as for the
[vector copy](../architecture/vector-search.md#loading-before-serving); the two
load side by side. Read workers and `--mcp-stdio` servers do not wait. If the
wait runs out, the server starts and the replay continues. A compact read that
needs the bindings then waits for that replay, within its own budget and while
holding its reader, instead of running another. If the replay fails, the server
starts and the next compact read continues from the last version that parsed.

One log line and one step of `quipu_prefix_warm_total{outcome}` on `/metrics`
report how it went:

| Outcome | Log line |
|---|---|
| `ready` | `prefix bindings: replayed the shape history in N ms` |
| `late` | `prefix bindings: still replaying after N ms; serving now, …` |
| `failed` | `prefix bindings: startup replay failed, …` |

If a start reports `late`, raise the setting above the replay time, after
extending the supervisor's start and health-check limits. Graphs that live in
their own store files are not replayed at startup; the first compact read that
uses such a file's shapes does it, once for all readers of the file.

### Cooperative heavy reads

`heavy_read_operations = ["<label>", ...]` with `heavy_read_permits = K` caps
how many requests that declare one of those operations (`X-Quipu-Operation`)
may hold an ordinary reader at once, so a burst of expensive reads cannot take
every reader. A client names its own operations; the deployment lists the ones
it schedules as heavy. Quipu attaches no meaning to any particular label. Each
must be a well-formed declared label (`[a-z][a-z0-9._-]{0,63}`), listed once.
It is scheduling, not authorization, and it does not classify undeclared
queries. `K` must be positive and less than the ordinary reader count (after
`reserve_point_reads`). With `K = 1`, listed requests queue behind each other;
raising `K` lets more run but leaves fewer readers for everything else, so
change it as a measured step.

In process, a heavy read waits for its heavy permit before it competes for
an ordinary reader. The request deadline covers both waits. Expiry at the
heavy permit returns 408 even when early shedding is enabled.

## Read processes (opt-in isolation)

`read_processes = N` starts N read-only worker processes on loopback ports
from `read_process_base_port`. They are sized from **one** aggregate
`memory_budget_mib` that covers the primary and every worker, and the service
manager should enforce the same total (for example systemd `MemoryMax`).
Quipu refuses `read_processes > 0` without `memory_budget_mib`. Workers also need
Linux, an on-disk SQLite store, a fixed HTTP port and SQLite vectors. Startup is
refused with attachments, federation remotes, `reserve_point_reads`, a replica or
`read_only`.

What changes when workers are on, and why it is not a free capacity upgrade:

- The primary forwards a fixed list of bounded read endpoints to the workers:
  read requests using `GET`, `POST` or `HEAD` on `/query`, `/search`, `/search_query`,
  `/unified_search`, `/hybrid_search`, `/search_nodes`, `/search_facts`,
  `/search/nodes`, `/ask`, `/resolve`, `/graphs`, `/entity`, `/fragments` and
  `/reconcile`. On a [split server](central-composed-reads.md) the primary keeps
  `/ask`. It no longer answers those from its own read pool. Every other
  route, including `/stats`, streams, exports, `/health`, `/metrics` and
  writes, stays on the primary.
- Each worker takes **one forwarded ordinary request at a time**. With heavy
  reads enabled, a `/query` that declares one of the configured
  `heavy_read_operations` labels runs on worker 0's separate heavy lane, which
  admits at most `K` such requests service-wide (`K` is never multiplied by the
  worker count).
- A forwarded request body may be at most 4 MiB; a larger one returns 413. The
  forwarding timeout is `request_timeout_ms`, held between 1 and 120 seconds.
  A worker answer over its share of `memory_budget_mib` (at most 64 MiB) returns
  503.
- A read that finds no free worker slot is refused at once
  with HTTP 503 (`all read processes are busy`) by default. With
  [early shedding](#early-read-shedding) enabled, it gets HTTP 429 with
  `workers_busy` and `Retry-After`. Neither case queues or falls back to the
  primary.

So concurrent read capacity with workers is roughly N ordinary + K heavy
requests. One worker is **less** concurrent than the default in-process
pool of 4. Size N to your
measured peak read concurrency, and size `memory_budget_mib` to cover every
connection (at least 64 MiB per connection; Quipu validates this).

Verify workers are live:

- startup stderr: `read process pool: N separate read-only workers; total memory budget …`;
- `GET /health` returns `x-quipu-read-processes-alive: N`, or 503
  with `status: "degraded"`, `reason: "read_process_unavailable"` and the
  counts `read_processes` and `read_processes_alive` when a worker is missing.
- the listening loopback ports `read_process_base_port … +N-1`.

Rollback: `read_processes = 0` and restart. The in-process pool resumes.

## Request budgets

Two budgets bound a read; both answer HTTP 408 when they run out:

- `[quipu.search] request_timeout_ms` (default 0 = off): one wall-clock budget
  for the whole request, stamped at admission, so queue time counts. A request
  that spends it all waiting reports
  `request deadline exceeded: budget …ms (elapsed …ms), including queue and execution time`.
- `[quipu.search] query_timeout_ms` (default 30000): the SPARQL evaluation
  deadline, started when evaluation begins. Overruns report
  `query timeout: exceeded …ms (ran …ms) — narrow the query …`.

The first message points at queueing (capacity or other callers), the second
at the query itself.

A `GROUP BY` over `GRAPH ?g` can stop before `query_timeout_ms`, because it has
no answer until every graph is read. It answers HTTP 422, never a partial
aggregate, in two cases:

- After a sample of 16 graphs, if even the cheapest graph read so far, repeated
  for every graph still to come, would not fit in the time left:
  `query over budget: GROUP BY read … of … graphs in …ms and cannot finish …`.
  Queries over 16 graphs or fewer are not estimated.
- The rows to aggregate exceed `[quipu.search] max_join_rows`. Other aggregates
  that stream their input already had this limit.

Both are errors to act on: restrict the graphs with `FROM NAMED` or
`GRAPH <iri>`, bind the predicate and object, or raise the named setting.

One kind of query can only end at that deadline on a large store: a text filter
over every graph with no subject, predicate, object or graph bound, such as

```sparql
SELECT ?g ?s ?p ?o WHERE {
  GRAPH ?g { ?s ?p ?o . FILTER(CONTAINS(STR(?s), "word")) }
} LIMIT 40
```

`[quipu.search] refuse_unbound_text_scans = true` (default `false`) refuses it
before it runs, with HTTP 400 and the advice of the timeout message. The same
query runs if it binds any position, bounds the graphs (`GRAPH <iri>`,
`FROM NAMED`, `VALUES ?g`, or a string test on `?g`), fixes a variable in the
filter (`?p = <iri>`, `IN`), or joins another pattern. Text filters over the
default graph always run. The setting covers `/query` and `quipu_query`, not the
server's own text fallbacks.

## Early read shedding

`read_admission_wait_ms` (default `0` = off) bounds how long a read waits for
an ordinary reader. With shedding off, an expired request budget returns
408 without a retry hint. If both `read_admission_wait_ms` and
`request_timeout_ms` are zero, neither limits the ordinary admission wait.
With shedding on, a normal read that is not admitted within
`min(read_admission_wait_ms, remaining request budget)` is refused **before it
runs** with HTTP 429, a `Retry-After` header, and a JSON body:

```json
{"error": "…", "code": "read_not_started", "read_started": false,
 "class": "normal", "reason": "wait_exceeded", "waited_ms": 1500,
 "retry_after_s": 2}
```

`error` carries the human-readable refusal text.

A shed read never touched the store, so it is always safe to retry after the
indicated delay. A deadline that expires after execution has started still
answers 408.

Callers that are not latency-critical (status displays, dashboards, pollers)
send `X-Quipu-Priority: background`. With shedding enabled, a background
read skips the ordinary reader queue. It runs
only while more than `read_background_reserve` permits are free, otherwise it
is refused at once with 429. The header can only lower a request's priority;
any other value, or a duplicated header, is treated as `normal`.

`Retry-After` is estimated as the time for the reads queued ahead to drain:
the measured mean read service time, times the waiting reads plus one, divided
by the pool's capacity (reads running plus permits free), rounded up and
clamped to 1–30 seconds. The `reason` field in a 429 response matches the
`reason` label on `quipu_read_shed_total` at `/metrics`.

| Reason | What prevented admission |
|---|---|
| `wait_exceeded` | A normal read ran out of time waiting for an ordinary permit. |
| `background_reserve` | A background read could not immediately take a permit while leaving the reserve free. |
| `workers_busy` | The primary found no free slot for the forwarded request. |

Transport, identity and response-budget failures of a worker stay 503.

Rollback: set `read_admission_wait_ms = 0` and restart.

## Identical overlapping queries

`[quipu.server] query_singleflight = true` opts into per-process sharing of
overlapping identical local `/query` reads. It defaults to false. Complete
input, scope, representation, authority and a live database generation fence
separate flights. Completed results are never cached. At most 32 flights run
at once, each with at most 16 live followers. A request beyond either bound takes
the ordinary path. Sharing requires a successful response with a
known body size of at most 1 MiB. If the leader fails, is cancelled or
cannot share its answer, followers retry independently within their remaining
budget. Each follower uses `request_timeout_ms` when positive. Otherwise it
uses the smaller of a positive `query_timeout_ms` and 30 seconds, or 30 seconds
when both timeouts are off.

Remote/non-deterministic queries use the ordinary path. Mounted and frozen-pack
stores may share reads only when every source generation and evaluation snapshot
is proven. An unavailable source, changed mount registry or replaced file bypasses
sharing. Startup reports `ACTIVE` only after the probes succeed.
The source design document `docs/design/query-singleflight.md` describes the
qualification boundaries.

## Replicas and relays

A follower server (`[quipu.server.replica]`, built by `quipu follow`) serves
reads from its own copy, refuses writes (naming `primary_url`), and answers
`GET /replica/ready` for failover checks. A relay (`[quipu.server.relay]`)
follows an upstream and serves its own children. Check its
[scoped read restrictions](rest-api.md#scoped-relay-reads) before directing
traffic to it. For example, relay `POST /search` requires explicit keyword
mode and a dataset within the subscription. See
[REST API: `GET /replica/ready`](rest-api.md#get-replicaready) and
[change feed](../architecture/change-feed.md).

## Every knob

| Key (`[quipu.server]` unless noted) | Default | Meaning |
|---|---|---|
| `read_pool_size` | `4` | In-process read-only connections; `0` serialises reads behind the writer |
| `reserve_point_reads` | `false` | Reserve one reader for bounded ground point-ASK requests (needs at least 2 readers and a positive `request_timeout_ms`) |
| `query_singleflight` | `false` | Share only overlapping identical local reads; no completed-result cache |
| `heavy_read_operations` | `[]` | Declared `X-Quipu-Operation` labels to cap; each `[a-z][a-z0-9._-]{0,63}`, listed once |
| `heavy_read_permits` | `1` | Max concurrent declared heavy reads; `0 < K < ordinary readers` |
| `read_admission_wait_ms` | `0` | Shed reads not admitted within this many ms with 429 + `Retry-After`; `0` = off |
| `read_background_reserve` | `1` | Permits a `background` read leaves free for normal reads |
| `memory_budget_mib` | unset | One aggregate budget for primary and workers; required for workers |
| `read_processes` | `0` | Read-only worker processes; `0` keeps in-process serving |
| `read_process_base_port` | `3031` | First loopback port for workers |
| `[quipu.search] request_timeout_ms` | `0` | Whole-request budget from admission (queue + execution) |
| `[quipu.search] query_timeout_ms` | `30000` | SPARQL evaluation deadline |
| `replica` / `relay` | unset | Follower / relay serving (separate server) |

## Choosing

- Reads queue (`quipu_store_wait_seconds_total` rising, 408s with
  `request deadline exceeded`): look at the callers first, then raise
  `read_pool_size` within cores and memory.
- Declared heavy reads queue behind each other: consider `heavy_read_permits`.
- Read work must not share memory with the writer: read processes, sized to
  peak concurrency, under one `memory_budget_mib`.
- Reads needed on another host or during primary downtime: a replica.
