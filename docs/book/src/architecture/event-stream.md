# Committed feed streams

`GET /events/stream` replays the existing event log. `GET /changes/stream`
replays complete transaction pages from the fact change feed, including named
graph writes. Both are read-only SSE endpoints. Changes use transaction IDs;
events use event offsets. Never submit a transaction ID to `/events/commit`.

Pass a nonnegative `since`, or `Last-Event-ID`. If both are supplied they must
agree. Each `quipu.events` or `quipu.changes` frame contains one page shaped
like the corresponding ordinary feed response, as JSON; its SSE ID is the
delivered page cursor.
Delivery does not acknowledge a consumer. Persist the applied data and cursor
atomically, and reconnect from that durable cursor after any failure.
The reconnected stream starts after that cursor. A frame received before a crash can replay
if the consumer had yet to persist its cursor.

For a change stream with one named `graph`, one `predicate` and no `subject`
or `member` filter, add `progress=true` to request fresh empty-range proofs.
A `quipu.changes.progress` frame carries the source, scope, observation time
(`observed_at`) and an empty `records` list. Its `next_tx` cursor covers only
that scope. A heartbeat alone gives no such evidence.

Central readers can read every graph. With a
[scoped replication bearer](../reference/rest-api.md#graph-scoped-replication),
specify exactly one named graph in `graph` on each SSE request or
[WebSocket subscription](../reference/rest-api.md#get-feedws). Feeds refuse
ROOT even if the bearer can replicate it. The server checks for a live
`replicate` grant on that graph at subscription time and before every frame.
If the grant lapses, the server sends `quipu.error` in place of the next
frame and ends that subscription without advancing its cursor. Once access
is restored, resume from the last applied cursor.

SQLite commit hooks supply wake hints only. The stream crosses the writer
barrier and reads the committed feed before delivery; a rolled-back savepoint
or failed commit does not authorize an event. A watch channel coalesces hints;
read-after-subscribe prevents a missed commit during subscription. An hourly
backstop also checks for external writers. Fifteen-second heartbeat comments
perform no database reads.

There are at most 64 active streams and one transaction/event per read page.
Frames are limited to 1 MiB. A change transaction too large for one frame is
streamed in pieces: a `quipu.changes.begin` frame, one or more
`quipu.changes.part` frames, and a `quipu.changes.commit` frame that carries
the cursor and the same `source` (store and log epoch) as a whole page. Only the
commit frame advances the cursor and carries an SSE ID, so a reconnect never resumes inside a
transaction; the commit's `digest` is SHA-256 over the parts' `data` in order,
and each part's `digest_before` covers the parts before it. Reassemble every part and apply the
transaction before you durably store that cursor. A single record larger than a
frame cannot be split: the stream ends with `quipu.changes.tx_too_large` and the
cursor is not advanced. The frame limit is an output budget, not a bound on the
memory needed to read one large transaction. Consumers must refuse incomplete frames and retain the
last applied cursor on errors, with bounded reconnect backoff. Event filters
use `types`, `group` and `graph` (one registered committed named graph);
transaction filters use `graph`, `predicate`, `subject` and `member` (design:
`docs/design/stream-filters.md`). Combining unrelated filter kinds is refused.

`GET /feed/ws` carries the same two feeds as subscriptions on one WebSocket;
its frames are the SSE frames byte for byte. Change streams, on either
transport, are served from one shared reader per process once their first page
is read from the store: the reader reads each new transaction once and every
change subscriber filters it in memory, falling back to its own store pages
only when it is behind that reader's bounded ring. Event streams are not
shared: each reads its own pages. A `{"feed":"fluent"}` WebSocket
subscription sends one fluent's projected value only when a transaction changes
it, waking on the same shared reader; a commit to another graph costs it no
store read. No SSE route streams fluent values. The limits (64 streams, 32
subscriptions per WebSocket, 1,024 per process, 64 `member` conditions) are
fixed in the server, not configuration. See the
[REST reference](../reference/rest-api.md#get-feedws).

Streaming is a source capability. Enabling a consumer, replaying production
history, changing subscriptions or claiming scheduled acceptance requires its
separate operational decision and measurements.

## Resume two fluent projections on one WebSocket

Suppose two warehouses each track a count with the `sum` policy. Give each
count its own fluent IRI. A native fluent is bound to one graph, so changing
`graph` cannot reuse the east count's IRI for the west count. The `sub` field
just routes messages on this connection.

Read [`GET /fluent/current`](../reference/rest-api.md#get-fluentcurrent)
once per graph and fluent. In this example the reads straddle a commit.
Save each `current.values` and its own `snapshot_tx` together.

| `sub` | Named graph | Fluent | `current.values` | `snapshot_tx` |
| --- | --- | --- | --- | --- |
| east | `urn:graph:east` | `urn:count:east` | `[{"Integer":3}]` | 40 |
| west | `urn:graph:west` | `urn:count:west` | `[{"Integer":8}]` | 41 |

On [`GET /feed/ws`](../reference/rest-api.md#get-feedws), send each line as
a separate text frame. Each `since` excludes the corresponding snapshot.

```json
{"op":"subscribe","sub":"east","feed":"fluent","graph":"urn:graph:east","fluent":"urn:count:east","since":40}
{"op":"subscribe","sub":"west","feed":"fluent","graph":"urn:graph:west","fluent":"urn:count:west","since":41}
```

1. At transaction 42, east adds 2. The client receives the new total of 5,
   but its east worker stops before saving it. East remains at 3 through 40.
2. At 43, east adds 0. The projected total stays 5, so there is no frame.
3. At 44, west adds 1. Its worker saves the new total of 9 and cursor 44
   atomically. Then the socket disconnects.

The two value frames received before disconnect look like this. Decode
`data` as JSON and replace the total with `value` rather than adding it.

```json
{"sub":"east","event":"quipu.fluent","id":"42","data":"{\"fluent\":\"urn:count:east\",\"value\":[{\"Integer\":5}],\"tx\":42}"}
{"sub":"west","event":"quipu.fluent","id":"44","data":"{\"fluent\":\"urn:count:west\",\"value\":[{\"Integer\":9}],\"tx\":44}"}
```

On a new connection, resume each projection from its last durable cursor.

```json
{"op":"subscribe","sub":"east","feed":"fluent","graph":"urn:graph:east","fluent":"urn:count:east","since":40}
{"op":"subscribe","sub":"west","feed":"fluent","graph":"urn:graph:west","fluent":"urn:count:west","since":44}
```

East replays 42 and can now save 5 with cursor 42. West waits for its next
change. Using 44 for both would skip the only frame that brings east to 5.
A `quipu.heartbeat` carries a timer timestamp, no subscription or transaction
ID. It proves the connection is alive but says nothing about which changes
either worker has applied. Leave both cursors alone.

## Checkpoint one consumer across three event logs

Suppose `reader` has durably applied ROOT through offset 1 and two registered
committed graphs, `urn:board` through 101 and `urn:tasks` through 7. Record
each page's `next_offset` with a separate JSON request using write access.

```text
POST /events/commit
{"consumer_id":"reader","offset":1}

POST /events/graph/commit
{"consumer_id":"reader","graph":"urn:board","offset":101}

POST /events/graph/commit
{"consumer_id":"reader","graph":"urn:tasks","offset":7}
```

To check the saved positions, use `consumer` and omit `since`. Read
`committed_offset` from each response, even if it also contains newer events.

| Request | `committed_offset` |
| --- | ---: |
| `GET /events?consumer=reader` | 1 |
| `GET /events/graph?graph=urn:board&consumer=reader` | 101 |
| `GET /events/graph?graph=urn:tasks&consumer=reader` | 7 |

Resume with `GET /events/stream?graph=urn:board&since=101`. If the stream
refuses access before you apply offset 102, restore access and reconnect
from 101. If you durably apply 102 but the checkpoint is refused, retry
only the board commit with `"offset":102` after correcting the refusal.
Never fall back to `/events/commit` with a graph. Older servers can ignore
the graph and overwrite ROOT.

After success, the board response echoes `"graph":"urn:board"` and
`"committed_offset":102`. ROOT stays at 1 and tasks at 7. Keep
`/changes/stream` transaction cursors (`next_tx`) separate from all three.
See the [event reads](../reference/rest-api.md#get-eventsgraph) and
[checkpoint requests](../reference/rest-api.md#post-eventsgraphcommit).
