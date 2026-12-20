# Change-stream filters by subject, predicate and membership

**Status:** implemented for the change stream (sections 3 to 5) and for the
fluent-value subscription on `GET /feed/ws` (section 6).

`predicate`, `subject` and `member` are served on `GET /changes/stream`,
`GET /changes` and `{"feed":"changes"}` subscriptions on `GET /feed/ws`
(`src/server/feed_stream.rs`, `src/server/feed_ws.rs`), with the hub's
membership evaluation in `src/server/feed_hub.rs`. The user-facing contract
is the [REST reference](../book/src/reference/rest-api.md#get-eventsstream-and-get-changesstream).
Sections 1 and 2 record the baseline this design started from (2026-11-11)
and are kept as history; they no longer describe the server.

## 1. Problem (historical baseline)

This section records the baseline before the filters landed; it is historical,
not the current behaviour.

A push consumer that receives every change and then re-runs its board query has
only moved the busy read (2026-11-11). At that time the transaction stream
(`GET /changes/stream`, and `{"feed":"changes"}` on `GET /feed/ws`) filters by
one `graph` only, and the event stream by `types`, `group` and `graph`. Nobody
could subscribe to "status changes on the items assigned to me". An unknown
parameter is refused with 400 (`Params` is `deny_unknown_fields`).

Acceptance: a subscriber for status changes on one assignee's
items receives only those transactions, shown with a positive and a negative
control.

## 2. What the stream already carries

Each `quipu.changes` frame holds every record of one transaction:
`entity` (subject IRI), `attribute` (predicate IRI), `value` or `old_value`,
`graph`, `op`. The hub (`src/server/feed_hub.rs`) reads each commit once and
filters it per subscriber in memory; a subscriber behind the ring floor catches
up from the store with the same filter in SQL. `a_ring_page_equals_the_filtered_store_page`
holds the two paths equal. Every new filter keeps that parity.

## 3. Filters

Three new parameters on the change stream, on SSE (query string) and on the
WebSocket `subscribe` message. All are optional.

| Parameter | Matches a record when | Cost |
|---|---|---|
| `predicate` | its `attribute` is one of the listed IRIs | pure, per record |
| `subject` | its `entity` is one of the listed IRIs | pure, per record |
| `member` | its `entity` satisfies a membership condition before OR after the transaction | one batched store read per commit, shared by all subscribers |

- Lists are comma-separated on SSE and JSON arrays on the WebSocket. At most 64
  IRIs per list, and the existing 2,048-byte cap per filter string still holds
  on SSE.
- Within one parameter the values are OR. Across parameters (and with `graph`)
  they are AND. A frame carries only the matching records of a transaction; a
  transaction with no matching record sends no frame, but it still moves the
  subscriber's scanned watermark (as `graph` does today), so a quiet filter never
  falls into catch-up.
- Filter kinds stay separated: these three are change-stream filters. On the
  event stream they are refused, as `types` and `group` are refused on the
  change stream.

### 3.1 `member`: class and property membership

`member` names a condition on the subject: `<predicate> <value>`, where value is
one RDF term in N-Triples syntax, an IRI or a literal (see value matching below). A class filter is the special case
`rdf:type <Class>`; "items assigned to alice" is
`<assignee> "alice"`. One condition per subscription in the first slice.

**Before OR after.** A subject matches if the condition holds in the state
before the transaction or in the state after it. That is the deletion signal the
local-sync design asked for (`local-sync-mode.md` section 4): when an item is
reassigned away from alice, the transaction that moves it out still reaches
alice's subscriber, carrying the `assignee` retract with its `old_value`, so a
local view can drop the item. The next transaction on that item does not match.

**How it is evaluated.** Membership is not in the frame for a subject whose
type or assignee was set earlier, so it needs a store read. The hub computes it
once per commit, not per subscriber:

1. The hub keeps the set of distinct `member` conditions of live subscribers.
   With none, nothing below runs (no cost for today's consumers).
2. In `read_new`, for each new transaction and each condition, one indexed read
   finds which of the transaction's distinct subjects satisfy the condition as of
   the transaction (after) and as of the previous transaction (before). The read
   uses `idx_current_aev` / the as-of path, bounded by the transaction's subject
   set, never a scan.
3. The result is stored on the ring entry as `{condition -> matching subjects}`.
   Per-subscriber matching stays a pure function of the ring entry, as
   `event-push.md` requires.
4. Catch-up from the store computes the same set for the page with the same
   helper, so ring and store pages stay equal (extend the parity test).

A condition is identified by its normalized `(predicate, value)`, and a
subscription is refused if the hub already tracks 64 distinct conditions (a
bounded per-commit cost; HTTP 503 on SSE like the stream-capacity refusal, a
`quipu.error` on the WebSocket; the refusal names the limit). Graph is not part
of the key: membership is always evaluated in each record's own graph (below),
and `graph=X` already limits records to X, so a per-graph key would only
multiply reads. Each subscription holds a lease on its condition; the last
release removes it.

A ring entry holds membership only for conditions live when the hub read it.
A subscriber whose condition is missing from an entry it would otherwise match
is served from the store (catch-up), which uses the same helper, so the pages
stay equal.

**Graph scope.** A condition is evaluated in one graph, never across graphs:

- with `graph=X`, in X only, so a fact in another graph can never admit a
  subject the subscriber would not otherwise see;
- without `graph`, in the graph of the record being matched (ROOT for ROOT
  records): a record in graph G is admitted only by membership facts in G.

**Value matching.** The value is one RDF term in N-Triples syntax, matched as
an exact term: `<iri>`, `"alice"` (an `xsd:string`), `"5"^^<datatype>`, or
`"x"@lang`. `"alice"` does not match `"alice"^^<other>` or `"alice"@en`. No
case folding, trimming or numeric equivalence (`"5"^^xsd:int` is not
`"5.0"^^xsd:decimal`). The WebSocket takes the same string in a `member`
field. A test holds the typed-literal negative control.

**Catch-up cost.** Predicate and subject filters push down into the store
page (the page query and `records_for_tx` add `a IN (...)` / `e IN (...)` on
term ids), so non-matching transactions are skipped in SQL, as `graph` is.
`member` cannot be pushed down. On the store path it runs on the page the
pushed-down filters already narrowed, with the same batched helper as the hub:
per page (one transaction) at most two indexed reads (before and after) over that
transaction's distinct subjects, chunked at 500 ids. Before and after are one
read (`(before) OR (after)` on the as-of row predicate). A store page walks at
most 256 transactions; a walk that keeps nothing (at the bound, or at the end
of the log) still moves the cursor past what it walked, without a frame. So a
far-behind `member` subscriber costs at most one page read plus one bounded
read per transaction it walks; it never scans the graph.

## 4. Errors and limits

- A malformed IRI, an over-long list, more than one `member`, or a
  `predicate`/`subject`/`member` on the event stream: 400 on SSE, a
  `quipu.error` frame on the WebSocket with the connection left open (existing
  behaviour for refused messages).
- Existing slot limits are unchanged (64 stream slots, 32 subscriptions per
  WebSocket connection, 1,024 per process).

## 5. Tests

- Graph scope: a membership fact in graph Y does not admit a subject for a
  subscriber with `graph=X`, nor for a record in graph X without `graph`.
- Value matching: `member=<assignee> "alice"` does not match an item whose
  assignee is `"alice"^^<other>`.
- Positive and negative control for the acceptance: two items, assignees A and
  B; a subscriber with `predicate=<status>` and `member=<assignee> "A"` gets
  the status change on A's item and nothing for B's. Then reassign A's item to
  B: the subscriber gets that transaction once, and no later change on it.
- `predicate` and `subject` alone, each with a non-matching control.
- Ring/store parity for every filter, including `member` across a catch-up.
- With no `member` subscriber, a commit costs one hub read (the existing
  `ten_subscribers_cost_one_store_read_per_commit` bound still holds); with one
  or more, at most one extra batched read per condition per commit.
- The SSE and WebSocket frames stay byte-identical.

## 6. Fluent-value subscriptions

`GET /feed/ws` serves one fluent's projected current value:

```json
{"op": "subscribe", "sub": "count", "feed": "fluent", "fluent": "<IRI>", "graph": "<IRI>", "since": 713600}
{"sub": "count", "event": "quipu.fluent", "id": "713612", "data": "{\"fluent\":\"<IRI>\",\"value\":[{\"Integer\":5}],\"tx\":713612}"}
```

A `quipu.fluent` frame `{fluent, value, tx}` is sent only at a transaction
that changed the projected value. `value` is the projection's value set, as
`GET /fluent/current` reports `current.values`, or `null` before the
projection has an input. An append that leaves the projection unchanged (a
`sum` increment of zero, a `latest` repeat, a `max` below the maximum) sends
nothing. The value after a transaction is the projection of the observations
committed through it (`Store::fluent_changes`, `src/fluent/transport.rs`):
observations are append-only, so the value is the same however the walk is
split across reads and reconnects. Without `since` the subscription replays
every change from the beginning; to start from now, pass the `snapshot_tx` of
`GET /fluent/current`.

The feed is the change feed's cursor (`src/server/feed_fluent.rs`), so it
keeps that cursor's contract:

- **Per-graph authorization.** `graph` is required. A graph-scoped caller is
  admitted per graph at subscribe time and rechecked before every frame
  (`src/server/feed_gate.rs`;
  [event push, section 0](event-push.md#0-what-shipped-and-what-is-historical)).
  A revoked grant ends the subscription before its next frame, with the cursor
  at the last delivered change.
- **Resume.** The id is the transaction of the change. Subscribing again with
  `since` set to the last applied id loses nothing and repeats nothing.
- **Shared reader and bounded fan-out.** The subscription waits on the hub's
  head after validating the graph and fluent IRI on its first read.
  On each commit the hub's ring answers whether the commit wrote to the
  subscription's graph; a commit to another graph costs no store read. A
  commit to the fluent's graph costs one read of that graph's fluent registry
  and log per subscription. Replay sorts the relevant observations once per
  snapshot and carries projection state across pages of up to 256 input
  transactions. Each read stops at the first change so the feed validates
  and delivers one frame before projecting the next. An oversized value ends
  the subscription with `quipu.error` and leaves the last delivered id intact.
  The subscription counts against the WebSocket's limits of 32 per connection and
  1,024 per process.

A fluent subscription takes no change or event filter (`types`, `group`,
`predicate`, `subject`, `member`) and is refused without `fluent` and
`graph`. An unknown graph ends the subscription with a `quipu.error`. A
fluent is declared by its first observation, so a subscription to a fluent
with no observation yet sends nothing until its first value, where
`GET /fluent/current` refuses it. No SSE route streams fluent values. Building this feed does not
activate fluents on any deployment: a store serves it only once it has loaded
the fluent shapes and declares the fluent's binding.

### Remaining deltas, ranked

The deltas between these designs (this document,
[event push](event-push.md), [the fluent adapter](fluent-transport.md) and
[the fluent contract](fluents-v1-contract.md)) and the source, most needed
first:

1. **Admit graph-scoped credentials to the feed routes.** This is deferred
   and needs a ruling. The cursor enforces per-graph authorization, but
   scoped replication credentials are refused on the feed routes, and the
   scoped tenant-read profile refuses them as well. The ruling must choose the
   credential class, the grant operation (the cursor uses `replicate`) and
   whether ROOT can be named. A scoped push consumer needs this first.
2. **Shared fluent projections.** Each fluent subscription reads its graph's
   registry and log on a commit to that graph. Subscriptions to the same
   fluent could share one projection in the hub. No consumer needs this yet.
3. **A shared reader for the event feed.** This is historical: event streams
   page the store per stream
   ([event push, section 0](event-push.md#0-what-shipped-and-what-is-historical)).
   No work is scheduled.
4. **Fluent valid-time reads and retention.** These gates belong to the
   [fluent contract](fluents-v1-contract.md#activation-and-implementation-gates):
   valid-time selection has no served reader, and retention has no
   disposition.
5. **Configurable WebSocket limits.** The limits are fixed constants, and no
   consumer has asked to change them.

## 7. Change to the local-sync non-goal

`local-sync-mode.md` lists dynamic pattern subscriptions as a non-goal. Stream
filtering by subject, predicate and membership is now in scope (this document);
the before-OR-after rule is the membership deletion signal for push consumers.
Pattern *replicas* (a replica whose content is a pattern slice) stay deferred:
they still need a bootstrap and resync contract beyond the stream.
