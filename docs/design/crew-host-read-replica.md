# Design: the first read replica, on the crew host

> **Status (2026-12-08): design for review. Nothing here is installed, routed
> or authorized to run.** This document picks the replica mechanism for the
> host where the agent crews run, and states how a reader sees its staleness,
> how it fails and how it is rolled back. It composes components that already
> ship as source. Any code it calls for is listed in §8 as a separate,
> reviewable slice. A second replica on a developer laptop (local sync) is out
> of scope; it stays behind its own signed-changeset gates
> (`local-sync-mode.md`).
>
> **Source status on current main.** Slices S1, S2 and S3 of §8 have landed as
> source, and the relay now also serves scoped keyword search. §11 describes
> the current behaviour, and where it differs from the design text, §11
> governs. The design text and the §2 table below are kept as reviewed. The
> rollout in §7 still needs its own admission; landed source installs nothing.

## 1. Goal

Most reads against the primary come from agents on one crew host. Every one of
them crosses the network and competes with the single writer for the primary's
IO. A read replica on the crew host should take that read load, under four
conditions that are part of the ruling and not negotiable here:

1. **Fed by a filtered push.** The replica receives only its slice, pushed by
   the source, rather than polling the whole store.
2. **Staleness shown to the reader.** Every answer says which source
   transaction it reflects and how recently that was confirmed. An age that is
   not known is reported as UNKNOWN, never as zero or fresh.
3. **Read authorization for its slice.** The replica holds only graphs it is
   authorized to hold, and serves each reader only what that reader may read.
4. **Single writer.** The primary stays the only writer. A write sent to the
   replica is refused, never forwarded.

Non-goals: write failover, promotion, leases or fencing; a replica that holds
the whole store; local writes on the replica; routing reads from any host
other than the crew host.

## 2. What already ships

| Piece | Where | What it gives the crew-host replica | Gap |
|---|---|---|---|
| Read-only serving | `[quipu.server.replica]`, `quipu-server --read-only` (`src/server/replica.rs`) | Opens an existing SQLite store read-only; every mutating route answers 503 `read_only_replica` before credential settlement; SQLite's read-only handle refuses a planted writer. | Built for a full-store follower. |
| Full follower | `quipu follow` (`src/cli_follow.rs`, `src/follow.rs`) | Pages `GET /changes`, tails `GET /changes/stream`, through the shared applier. Never splices; another source or a digest mismatch exits 3. | Unfiltered: it holds every graph the feed carries, and `/changes` is not graph-authorized per follower. |
| Staleness headers | `src/server/replica.rs` | `X-Quipu-Replica-Source-Tx`, `-Source-Time`, `-Confirmed-Age-S`, `-Lag-Tx`, each `unknown` when not known. | Emitted only in replica mode. |
| Readiness | `GET /replica/ready` (`src/follow_ready.rs`) | 200 only after the bootstrap reached the primary's watermark on the expected lineage, and while the applier has not stopped. Never asks the primary. | Answers "not a replica" in relay mode. |
| Scoped signed stream | `POST /replicate/stream`, relay role `[quipu.server.relay]` (`shared-applier-api.md` §6) | Graph-scoped bootstrap and tail, coverage trusted only under a pinned source key, multipart transactions with a barrier, rebootstrap on an epoch change. | At review time, the upstream credential was the source's write-class bearer. Closed by S3; see §11.1. |
| Proven freshness | Relay freshness challenge | A bound answered only from an upstream proof requested after the challenge; UNKNOWN while the upstream is down. Every response carries `x-quipu-relay-staleness-ms`. | No source-transaction header beside it. |
| Change-stream filters | `predicate`, `subject`, `member` (`stream-filters.md`) | Per-subscriber push filtering for change consumers. | Record-level; see §3.2 for why a replica does not use it. |
| HA read profile | `ha-read-profile` feature (`sqlite-ha-read-profile.md`) | Same-snapshot `min_tx`, exact-scope policy check, zero-lag and explicit age bound, Query plus Replicate authority. | Library only; no server path constructs it. |

### 2.1 Current source status

The relay now supplies readiness, source transaction headers, a minimum
transaction check and scoped transport credentials (S1–S3). See
[§11](#11-current-behaviour-on-main) for the current contract. The client
still owns display and fallback (S4). The relay never redirects requests.

## 3. Mechanism

### 3.1 Recommendation: a scoped replica on the signed replication stream

Run the crew-host replica as a **childless relay**: the existing relay role,
configured with the crew host's authorized graph slice, serving reads and
serving no children. It already satisfies three of the four conditions:

- **Filtered push.** The source pushes only the configured `graphs` and
  `context_graphs` over `POST /replicate/stream`. Graphs outside the slice
  never reach the crew host.
- **Staleness.** The freshness bound is proven by a challenge round trip and
  falls to UNKNOWN when the upstream is unreachable. No clocks are compared
  across hosts.
- **Single writer.** Every write route except `/replicate/*` answers 503 with
  `reason: relay`; the role runs no writer jobs, reasoner, OWL materialization
  or projection installs.

The fourth condition, read authorization for the slice, is met at the store
level (the replica holds only its slice) but not yet at the transport level:
see §5 and slice S3 in §8.

### 3.2 Why not the alternatives

**Full follower (`quipu follow` + `--read-only`).** It is the most exercised
path and needs no signing key, but it fails conditions 1 and 3: it holds every
graph the change feed carries, and its lag is a 15-second poll of the
primary's watermark rather than a proven bound. It stays the right tool for a
whole-store hot standby (a separate workstream) and is not reused here.

**Record-level filters (`predicate`, `subject`, `member`).** A push consumer
that wants "status changes on my items" should use them. A replica must not.
It answers arbitrary SPARQL, so a replica holding only some records of a graph
returns an empty result where the source has facts. That empty result looks
authoritative and is not. The replica's filter is therefore the graph: it
holds whole graphs from its slice or none of them.

**File-level shipping (WAL or snapshot copy).** It copies the whole store, so
it fails condition 1, and it needs a copy of the primary's file on the crew
host, which this design does not have authority to make.

### 3.3 Slice

The slice is an explicit list of graph IRIs, named in the replica's
configuration and admitted by the source's graph-read authorization
(`graph-read-authorization.md`). Membership is decided by the slice's owner,
not inferred from what crew agents happen to read. This document does not name
the graphs; choosing them is part of the admission packet in §7.

Candidates are graphs whose reads dominate crew traffic and whose writers do
not need read-your-writes within the same second (§4.3). Graphs frozen into
packs, attachments and external vector backends are not carried by the stream
and must stay outside the slice: a query that needs them is answered by the
primary, never with a partial result from the replica.

## 4. Staleness and the reader

### 4.1 What every replica response states

| Header | Meaning | Unknown |
|---|---|---|
| `x-quipu-relay-staleness-ms` | Proven upper bound on how far behind the source this answer can be | `unknown` |
| `x-quipu-replica-source-tx` (new for this role, S1) | The coverage cursor: the highest source transaction covered by the signed coverage frames the replica has applied, in source numbering | `unknown` |
| `x-quipu-replica-source-time` (new for this role, S1) | When that transaction committed at the source | `unknown` |

`unknown` is a value a reader must render, not a missing header. A reader
that cannot parse a header treats the answer as UNKNOWN age.

The coverage cursor is defined on **coverage**, not on applied transactions.
A value of `C` means: every source transaction at or below `C` that touches a
graph in the slice is held in full. It is taken from the signed coverage
frames under the pinned source key, so it advances past source transactions
that touch only graphs outside the slice, which never reach the replica. A
cursor defined as "the last source transaction applied" would stall at the
last in-slice write and report a replica as further behind than it is.

### 4.2 Reader display

A client that reads from the replica shows the source transaction and the
confirmed age beside the answer, in the same form it already uses for the
push-fed board view (`source tx N, freshness bound <= M ms`). When either is
`unknown`, it prints UNKNOWN and does not substitute a local timestamp, the
replica's own transaction number, or zero.

### 4.3 Read-your-writes

An agent that writes to the primary at transaction `T` and then reads from the
replica may not see `T` yet. The read carries a minimum source transaction:

- The client sends `X-Quipu-Min-Source-Tx: T` (new, S2) on a read that must
  observe its own write.
- The replica checks `T` against the coverage cursor (§4.1) on the **same
  SQLite read snapshot** that serves the query, as the HA read profile already does
  (`sqlite-ha-read-profile.md`). A cursor below `T` answers 409 with
  `reason: "min_source_tx_not_covered"` and the cursor it holds; it never waits
  indefinitely and never answers from an older snapshot.
- On that 409, the client reads the primary instead. It does not retry the
  replica in a loop.
- Because the cursor is coverage-based, a write at `T` that touches only
  graphs outside the slice is satisfied as soon as a coverage frame at or
  above `T` is applied. It does not 409 until some later in-slice write
  arrives.

A read without the header is served from whatever the replica holds, with the
staleness headers above.

### 4.4 Readiness

`GET /replica/ready` gains a relay-role answer (S1): 200 only when the initial
scoped bootstrap completed on the pinned source lineage, the applier has not
stopped, and the freshness bound is known and within the configured
`max_staleness_ms`. Otherwise 503 with the reason. It never asks the source
for this answer beyond the freshness proof it already holds. The bound is a
configuration value set at admission; this document does not invent one.

## 5. Authorization

Three checks stay conjunctive; none substitutes for another.

1. **Source to replica.** The stream credential authorizes exactly the slice.
   When this was reviewed, the replication routes required the source's
   write-class bearer. That credential must not be placed on the crew host.
   S3 adds a stream-only
   credential bound to a principal whose graph-read grants cover the slice;
   the source re-checks it on every bootstrap, tail and challenge, as it does
   for relays.
2. **Reader to replica.** The replica applies its own configured read
   policies and principal grants to every request, exactly as the primary
   would. A healthy replica never authenticates a principal, and holding a
   graph does not mean every reader may read it.
3. **Scope.** A request naming a graph outside the slice is refused with a
   reason that names the primary, rather than answered with an empty result.
   The replica answers a query only when its dataset is **provably contained**
   in the slice: every graph it can read is named by an explicit IRI, by
   `FROM`, `FROM NAMED` or the request's `graph` field, and every named IRI is
   in the slice. It refuses, with the same reason, any query that reads:
   - the default graph (ROOT) or the union of all graphs, unless ROOT is itself
     an admitted member of the slice;
   - `GRAPH ?g` with a variable that is not bound by the dataset to
     slice graphs only;
   - `SERVICE`, or any other federated or remote source;
   - full-text or vector search, unless the index is shown to cover exactly
     the slice (§10.3). Keyword search on an explicit in-slice dataset now
     meets this condition; see §11.3.

   Containment is decided from the parsed query and its dataset before
   evaluation. A query whose scope cannot be decided is refused. Answering it
   from the slice alone would return the authoritative-looking partial result
   that §3.2 rejects.

## 6. Failure modes

| Failure | Detected by | Behaviour | Reader sees |
|---|---|---|---|
| Source unreachable | Challenge fails | Replica keeps serving its last snapshot | `staleness-ms: unknown`; readiness 503 once past `max_staleness_ms` |
| Replica behind but connected | Bound above `max_staleness_ms` | Serves with the bound in headers | Numeric bound; readiness 503 |
| Read needs a newer transaction | Same-snapshot `min_tx` check | 409 `min_source_tx_not_covered` | Client reads the primary |
| Epoch change or restore at the source | Session frame names another lineage | Applier stops; `Rebootstrap` | Readiness 503 "rebuild"; no reads routed |
| Digest mismatch or refused record | Applier | Stops; never splices | Readiness 503 "rebuild" |
| Transaction over the frame limit | Multipart barrier | Nothing visible before the barrier | Unchanged until complete |
| Stream credential revoked | Source refuses the session | No new data; bound goes UNKNOWN | `unknown`; readiness 503 |
| Write sent to the replica | Route classification | 503 `reason: relay`, never forwarded | Write error naming the primary |
| Graph outside the slice | Scope check | Refused with the primary named | Client reads the primary |
| Dataset not provably inside the slice (default or union graph, unbound `GRAPH ?g`, `SERVICE`, undecidable scope) | Scope check on the parsed query, before evaluation (§5.3) | Refused with the primary named | Client reads the primary |
| Query needs a provider not carried (packs, attachments, external vectors, full-text search, vector search) | Composition check | Refused, never partial hits | Client reads the primary |
| Query needs a writer-side job (reasoner or OWL materialization at query time, projections, stored queries reading outside the slice) | Composition check | Refused unless the materialized output is carried in slice graphs (§10.4) | Client reads the primary |
| Replica disk full or store error | Applier error | Applier stops | Readiness 503 |
| Crew host overloaded | Read p95 and host load metrics | No automatic action | Operator withdraws routing (§7) |

The rule across the table: a replica that is unsure says so, and the client
falls back to the primary. It never turns doubt into an empty or fresh-looking
answer.

## 7. Rollout and rollback

Nothing below is authorized by this document. Each step needs its own
operator window and admission.

**Admission packet** (before any install): exact producer and consumer build
pair; the slice's graph list and its owner's approval; the pinned source
store ID, log epoch and stream key; the stream-only credential and its grant;
`max_staleness_ms`; disk and memory budgets on the crew host; a named rollback
owner.

**Stages.**

1. Install the replica on the crew host with no readers pointed at it. Prove
   the first complete bootstrap equals the source slice (data and digest,
   including multivalues, bytes and valid time) and that a tail keeps it equal.
2. Record the lag p95 and the staleness bound over a quiet and a busy window,
   against the admitted `max_staleness_ms`.
3. Prove a write directed at the replica refuses, a graph outside the slice
   refuses, and an UNKNOWN bound stays UNKNOWN at the reader.
4. Point reads for the slice at the replica, client-side, one consumer at a
   time, with fallback to the primary on 503, 409 or `unknown`. Record the
   crew-read p95 before and after, and the primary's read load before and
   after.

**Rollback.** Withdraw reads by pointing clients back at the primary. That is
the whole rollback: the primary never stopped serving every read, and no
writer moved. Stop the replica process and keep its store and logs as
evidence. Never promote it, never rewind or splice it into another lineage;
rebuild a refused replica from a fresh bootstrap.

## 8. Implementation slices

Each slice is source-only with private synthetic tests, and none starts a
process, opens a route on a real host or provisions a credential.

| Slice | Change | Proof |
|---|---|---|
| S1 | Relay role emits `x-quipu-replica-source-tx` (the §4.1 coverage cursor) and `-source-time` from the signed coverage frames it has applied, answers `GET /replica/ready` with the §4.4 rules, and refuses queries whose dataset is not provably inside the slice (§5.3). | Synthetic source and relay: the header equals the highest covered source transaction, and advances on a coverage frame for an out-of-slice-only write; `unknown` with the upstream down; readiness 503 before bootstrap, after an epoch change and past the bound; default-graph, union, unbound `GRAPH ?g` and `SERVICE` queries refuse while an explicit in-slice `FROM` query answers. |
| S2 | `X-Quipu-Min-Source-Tx` checked against the coverage cursor on the same read snapshot as the query, 409 when not covered. | A write at `T` on the source, a read with `T` before the tail arrives returns 409, after it returns the row; a write at `T` touching only an out-of-slice graph, read with `T` after its coverage frame, answers 200 with no in-slice write following; the check and the query share one read transaction. |
| S3 | Stream-only credential for `/replicate/stream`, bound to graph-read grants, re-checked per session. | Positive control for a slice inside the grant; refusal for a graph outside it; a write-class route refuses the stream credential. |
| S4 | Client display of source transaction and age, with UNKNOWN preserved. | Reader output for numeric, `unknown` and missing headers. |

S1 and S2 are independent. S3 is required before stage 1 of §7, because the
write-class bearer must not be placed on the crew host.

## 9. Acceptance (falsifiable)

- The replica holds exactly the slice: a graph outside it is absent from the
  replica's store and refused at its API.
- After bootstrap and after a tail, the slice's content digest equals the
  source's at the same source transaction.
- Every replica response carries the staleness headers; with the source
  stopped, they read `unknown` within one challenge interval and readiness
  turns 503.
- A read with a minimum source transaction above the replica's cursor answers
  409; the same read after the tail returns the written row.
- A read with a minimum source transaction equal to an out-of-slice-only
  write answers 200 once that transaction's coverage frame is applied, with no
  later in-slice write.
- A query against the default or union graph, with an unbound `GRAPH ?g`, or
  with `SERVICE` is refused with the primary named, and never answered with a
  result computed from the slice alone.
- A write to the replica answers 503 and the source's transaction count is
  unchanged.
- Under an admitted window, crew-read p95 and primary read load are recorded
  before and after stage 4. The replica is kept only if both improve; the
  thresholds come from the admission packet, not this document.

## 10. Open questions

1. Which graphs form the first slice? Board graphs carry most crew reads but
   are also written most often, which raises read-your-writes traffic.
2. Should the client fallback be in each client library, or in one local
   read proxy on the crew host? This design assumes client-side fallback,
   because it adds no new process and the primary remains directly reachable.
3. Does the crew host need keyword search on the replica? Whether the relay
   role maintains a keyword index for applied graphs is not established by
   this document; until it is measured, a search the replica cannot answer
   completely must refuse rather than return partial hits. Full-text and
   vector search are listed in the §6 composition-check row for that reason.
   *Answered in source:* the relay now serves keyword search over an explicit
   in-slice dataset, and still sends semantic and hybrid search to the
   primary (§11.3).
4. Which query features depend on writer-side jobs? The relay role runs no
   reasoner, OWL materialization or projection installs (§3.1), and a stored
   query may read graphs outside the slice. For each such feature, either its
   materialized output is carried in slice graphs and arrives through the
   stream like any other write, or a read that needs it refuses. Which of the
   two applies is decided per feature in the admission packet.

## 11. Current behaviour on main

This section describes what the source does now. It does not authorize any
installation, route or credential; §7 still applies. The book is the
user-facing contract:
[scoped relay reads](../book/src/reference/rest-api.md#scoped-relay-reads),
[graph-scoped replication](../book/src/reference/rest-api.md#graph-scoped-replication)
and
[relay serving](../book/src/getting-started/configuration.md#relay-serving).

### 11.1 Transport credential (S3)

The relay no longer needs the source's write-class bearer. The source can
admit a follower in one of two ways:

- **Graph-scoped replication** (`[quipu.server.scoped_replication]`). A
  dedicated verifier registry and an owner read-policy database grant
  `replicate` per graph. Every scope and context graph must hold a current
  grant, or the whole request is answered `403`. The source rechecks grants
  on every poll and before each buffered frame is released, so revoking a
  grant stops delivery on an open stream.
- **Replication-only identities** (`replication_credentials_file`). These are
  for a full-store standby, not for a crew-host slice. The credential
  authorizes only `POST /share/asof`, `POST /replicate/stream` and
  `POST /replicate/challenge`.

The relay reads its bearer from `upstream_credential_file` before each stream
connection and each freshness challenge. It never falls back to an anonymous
request or a previously loaded token.

The source defaults to denying scoped shape requests. When enabled, it
filters bootstrap and tail by the owner’s per-name bindings before sizing,
hashing and signing history. The [replication reference](../book/src/reference/rest-api.md)
describes the graph and store-wide grants and rollback order. Revoking a
grant cannot recall history that a follower has already stored.

After bootstrap, the shape-aware relay holds up to 256 consecutive whole
transaction frames totaling at most 1 MiB until their signed coverage
arrives. Readers can still use the previous verified snapshot. The relay
applies the group under the writer and applier locks, so reads cannot see
the gap between the final fact and its coverage. Larger or interrupted
groups retain the normal refusal checks. A stream ending discards any
pending frames and invalidates the session proof.

### 11.2 Status codes: reads compared with readiness

Reads and readiness answer different questions. A read is served from the
covered snapshot whenever it can be. Readiness says whether a router should
send reads to this relay. So a facts-only relay that has lost its upstream, or is past
`max_staleness_ms`, still answers covered reads with `unknown` or numeric
staleness headers, while `GET /replica/ready` answers `503`.

`/query` and `/search` on a relay:

| Status | `reason` | When |
| --- | --- | --- |
| `200` | none | Served from the snapshot that also produced the evidence headers. |
| `400` | `invalid_min_source_tx` | `X-Quipu-Min-Source-Tx` is repeated or is not a decimal integer. |
| `400` | `unsupported_relay_field` | A `/query` field outside `query`, `graph`, `limit`, `verbose` and `row_labels`. |
| `403` | `outside_replica_scope` | The dataset is not provably inside the slice, or the route is not served by a relay. The error names the primary. |
| `409` | `min_source_tx_not_covered` | The coverage cursor is below the requested minimum. The body carries the held `source_tx`. |
| `503` | `bootstrap_incomplete` | No signed coverage has been applied yet (`/query`). |
| `503` | `shapes_revision_unknown` | A shape-aware relay lacks current signed coverage of the facts and local history, including after disconnect or restart. |
| `503` | `coverage_unknown` | A relay with `request_shapes = false` holds an applied fact that signed coverage does not reach yet. |
| `503` | `rebuild` | The applier stopped, the covered lineage is another source or has ended, or the stored coverage disagrees with the applier. |
| `503` | `index_unknown` | Keyword search before bootstrap, or without a complete scoped keyword index. |
| `503` | `requires_primary` | Semantic, hybrid or automatic search. The body carries `"fallback": "main"`. |
| `503` | `relay` | Any write route except `/replicate/*`. |

For `/query`, a valid minimum takes precedence over the bootstrap check.
With no cursor, the relay returns `409` with `source_tx: null` if a minimum
was supplied and `503 bootstrap_incomplete` otherwise. An implicit ROOT
outside the subscription, an unbounded `GRAPH ?g` without a named dataset,
`SERVICE`, `DESCRIBE` and mounted attachments fail the dataset check.

`GET /replica/ready` on a relay returns `200` with `ready`, `source_tx`,
`source_time` and `staleness_ms` only when all of these hold: signed coverage
exists, the staleness bound is known, `max_staleness_ms` is configured, and the
bound is within it. Otherwise it returns `503` with `ready: false` and one of
these reasons: `bootstrap_incomplete`, `staleness_unknown`,
`max_staleness_unconfigured`, `max_staleness_exceeded`, `rebuild` or
`snapshot_unavailable`. Every read and readiness response carries
`x-quipu-replica-source-tx`, `x-quipu-replica-source-time` and
`x-quipu-relay-staleness-ms`, each `unknown` when not known.

The relay omits the full follower's `x-quipu-replica-confirmed-age-s` and
`x-quipu-replica-lag-tx` headers.

A client therefore falls back to the primary on `403`, `409` or `503`. It
treats a `400` as its own request error, and it routes by readiness rather
than by the result of a single read.

### 11.3 Keyword search

`POST /search` with `"mode": "keyword"` is served locally when the request
names its dataset with `graph` or a nonempty `graphs` list, and every graph is
in the relay's data subscription. Subscribed ROOT is named
`urn:quipu:graph:root`. An omitted dataset, `all`, or an out-of-slice graph is
refused with `403 outside_replica_scope`. The search checks
`X-Quipu-Min-Source-Tx` and returns the same evidence headers as `/query`. It
answers `503 index_unknown` when the bootstrap is incomplete, when parallel
search is configured, when the relay store has attachments, or when the
graph-aware keyword index is not verified complete. Other modes return
`503 requires_primary`. The relay never forwards a search and never computes
embeddings, so vector search stays on the primary.
