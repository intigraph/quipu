# Direct pull of lapse events

Proposed contract, version 1. The outbound relay opens one outbound connection
to Quipu and processes lapses directly from the authenticated ROOT event
stream. Quipu never initiates delivery. This design adds no listener and
activates no delivery.

## Current behavior

| Capability | Status | Evidence |
| --- | --- | --- |
| Atomic selection, event and mark | Exists | `src/store/lapse.rs` selects due facts and writes ROOT events and marks in one savepoint. |
| Direct stream read | Exists | `GET /events/stream` replays durable ROOT events by offset. |
| Lost-history detection | Exists | `src/store/events_history.rs` records, per event type, the highest ROOT offset ever deleted. `GET /events` reports `history_lost`; `GET /events/stream?require_history=true` ends with an error frame instead of skipping. |
| Unlocked legacy push | Exists | `src/server/push_worker.rs` prepares a batch into the `push_deliveries` outbox under the writer and posts with it released. `src/store/push_outbox.rs` advances the cursor only if the subscription generation, cursor and row are unchanged. |
| Bounded push retries and terminal alert | Exists | Per-attempt timeout, capped exponential backoff with jitter. Exhausted batches become `undelivered` and increment `quipu_push_undelivered_total`. |
| Stable identity | Exists | The lapse payload carries a UUIDv4 `event_id` minted in the event's savepoint, beside `fact_tx`. A push batch keeps one `delivery_id` across retries. |
| Push sender authentication | Exists | With `events.push_signing_key_file` set, `X-Quipu-Signature` is HMAC-SHA256 over delivery id, timestamp and body (`src/push_signing.rs`). |
| Push destination | Partial | HTTP URL exists via `POST /subscriptions` or `quipu_subscriptions`, action `create`, field `webhook_url`. A configured Unix socket and signed target are missing. |

In `src/store/push.rs`, see `registry_crud_roundtrip`,
`realtime_delivers_in_offset_order` and `failed_delivery_replays_after_revival`.
They inject a poster and do not test transport authentication. In
`src/store/lapse_tests.rs`, `one_transaction_with_several_deadlines_fires_each_fact_once`
shows why deduplicating solely by transaction loses events.

The legacy push worker now prepares under the writer, releases it before
POST and conditionally advances the cursor only if the subscription generation
and previous offset still match. The regression test
`a_hanging_receiver_does_not_hold_the_writer` stalls the poster and completes
a concurrent write before releasing it. Do not register a push subscription
for this lapse flow.

## Delivery sequence

```mermaid
sequenceDiagram
    participant Q as Quipu ROOT event stream
    participant V as outbound relay
    V->>Q: Request entity.lapsed after the saved offset with require_history=true
    Q->>Q: Detect lapse, commit mark and event, release writer
    Q-->>V: Return committed events on the open stream
    V->>V: Deduplicate by event ID and verify canonical subject mapping
    V->>V: Commit local work and processed IDs, then checkpoint page offset
    opt Connection lost
        V->>Q: Reopen after backoff from durable checkpoint
    end
```

### Record the lapse

Use the durable ROOT event log as the outbox. On a writable primary, the
sweep selects due facts inside the transaction that records them. If a
concurrent write invalidates the snapshot, the next sweep selects again
from current facts. For each newly marked fact,
generate a UUIDv4 once and persist it as `payload.event_id` alongside
`fact_tx`, `predicate` and `expires_at`. Preserve the entity IRI in
`subject` and the event timestamp in `ts` on every replay. Roll back
detection, mark and event together on failure. The sweep holds the writer while it selects and records lapses, so concurrent
writes can wait for that work. The sweep releases the writer without waiting
for the relay to process the events.

### Open the stream from the relay

Open the ROOT stream without a graph selector. Substitute the last committed
page offset for `<saved_offset>` in this request.

```http
GET /events/stream?types=entity.lapsed&since=<saved_offset>&require_history=true HTTP/1.1
```

Each `quipu.events` server-sent event carries an events
page. The fact feed at `/changes/stream` cannot report deadlines that pass
without a write. See the [REST reference](../book/src/reference/rest-api.md#get-eventsstream-and-get-changesstream).

Verify Quipu's identity with TLS and authenticate the relay with a scoped
read credential. Ordinary reads default to open. Require
`read_auth = "bearer"` (see `src/http_auth/read_auth.rs`) and verify that
the deployment restricts the credential to the required reads before
activation. The type filter alone grants no access control. The current
event row has no HMAC. Authentication relies on the stream connection.

Keep the stream open while idle. Never poll on a timer. On disconnect,
reconnect with capped exponential backoff and jitter. Space idle connection
attempts at least 60 seconds apart, including after immediate disconnects.
A healthy idle relay makes no further requests. Alert on prolonged outages
and stop on authentication failure until credentials are corrected.

### Process and acknowledge by cursor

Delivery is at least once. Process each page in offset order.

1. Validate the event type, ID, timestamp, subject and `payload.fact_tx`.
   Skip an identical event already committed under that ID. Stop and alert
   if the same ID carries different content or a required field is missing.
2. Resolve each new subject through the verified canonical mapping. Refuse
   unknown or ambiguous subjects, alert and leave the cursor before the
   failed page. Never infer a target from an IRI suffix or display name.
3. In one durable local transaction, record the work and unique event IDs
   and save the page's `next_offset` only after all rows succeed. Roll back
   the page on failure. Retain deduplication records for the replay lifetime.

The saved offset is the relay's acknowledgement. Resume from it after
restart, even if a later frame arrived before the crash. Never advance on
receipt alone or substitute `fact_tx` for the cursor or event ID. A local
checkpoint does not pin the server log. Require retention covering the
recovery window before activation. Filtered offsets can legitimately skip
unrelated events, so the relay cannot judge loss from offset gaps.

With `require_history=true`, Quipu checks every page,
including an empty one, against a durable per-type watermark of deleted
offsets. It ends the stream with a `quipu.error` frame when an
`entity.lapsed` event after the cursor was pruned. On that frame, stop and
alert. Restore missing history if complete delivery is required. A store
with gaps at upgrade reports lost history below its highest offset because
it cannot identify earlier deletions.

Jumping to `pruned_through` waives the whole interval after the checkpoint,
including retained lapses with newer timestamps at lower offsets. If an
operator accepts the missing events, record the reported watermark and
page through `GET /events?types=entity.lapsed&since=<checkpoint>` from the
original checkpoint. Apply the transaction above even on pages reporting
`history_lost`. Use each committed `next_offset` as `since` until it reaches
or passes the recorded watermark or a page is empty. Only then advance the
checkpoint to that watermark if still below it. Resume the same stream with
`require_history=true` from the saved checkpoint. Stop and alert again if
further pruning causes another error.

Registering a consumer cursor (`POST /events/commit`) would instead stop
retention from deleting unconsumed events. Activation of a staged relay
consumer, and the relay's identity for that registration, are separate work.
This design does not depend on them.

## Implementation acceptance

- Fail between mark and event and verify rollback. Restart after commit
  and read the same ID, timestamp, subject and asserting transaction.
- Reject invalid server identity and missing or unauthorized credentials.
  Verify that the relay opens only outbound connections and that no push
  subscription is needed.
- With a fake clock, hold the stream idle and then force repeated disconnects.
  Verify no timer polls, increasing backoff and at most one idle request per
  minute.
- Crash before and after checkpoint commit. Replay the page and verify one
  durable action per ID, including two IDs sharing a transaction. Refuse
  conflicting duplicates and unmapped subjects without advancing the cursor.
- Verify recovery after a disconnect within retention, an alert on lost
  history and normal progress across gaps caused by the type filter.
  Server-side tests exist in `src/store/events_history_tests.rs` and
  `src/server/feed_history_tests.rs`. They cover a pruned matching event, a
  legal filter gap, no prune, empty retained history, restart, a prune
  between catch-up pages and reconnect. Relay-side tests remain intended.
