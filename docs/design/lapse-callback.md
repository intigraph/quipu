# Lapse delivery through the event stream

Proposed contract, version 1. Quipu records lapses and serves authenticated
reads. It makes no outbound lapse requests and holds no receiver key. The
existing stream consumer on the automation host signs deliveries to its
receiver. The downstream client initiates all its connections and remains
outbound-only. This design adds no listener and activates no delivery.

## Current behavior

| Capability | Status | Evidence |
| --- | --- | --- |
| Atomic event and mark | Exists | `src/store/lapse.rs` appends a ROOT event and mark in the same savepoint. The due scan precedes it. |
| Durable per-target outbox and unlocked delivery | Missing | `src/server/lapse_sweep.rs` sweeps independently every 60 seconds. The separate two-second push loop in `src/server/background.rs` holds the writer across the entire delivery tick. |
| Bounded retries and terminal alert | Missing | The poster sets a ten-second timeout. Failure holds the cursor for another tick indefinitely. |
| Stable identity | Partial | `EventRow::to_json` in `src/store/events.rs` carries the log offset. The lapse payload includes `fact_tx`. Neither identifies a delivery across stores. |
| Sender authentication | Missing | The poster sets only JSON content type. `src/http_auth.rs` protects incoming registration. |
| Destination | Partial | HTTP URL exists via `POST /subscriptions` or `quipu_subscriptions`, action `create`, field `webhook_url`. A configured Unix socket and signed target are missing. |

In `src/store/push.rs`, see `registry_crud_roundtrip`,
`realtime_delivers_in_offset_order` and `failed_delivery_replays_after_revival`.
They inject a poster and do not test transport authentication. In
`src/store/lapse_tests.rs`, `one_transaction_with_several_deadlines_fires_each_fact_once`
shows why deduplicating solely by transaction loses events.

The legacy push worker needs a separate fix. Prepare under the writer,
release it before POST and conditionally advance the cursor only if the
subscription generation and previous offset still match. A regression test
should stall the poster and complete a concurrent write before releasing it.
Do not register a push subscription for this lapse flow.

## Delivery sequence

```mermaid
sequenceDiagram
    participant Q as Quipu ROOT event stream
    participant C as Stream consumer (automation host)
    participant R as Existing receiver
    participant D as Downstream client
    Q->>Q: Commit lapse mark and event together
    C->>Q: Open authenticated stream from saved offset
    Q-->>C: Return entity.lapsed in stream response
    C->>C: Commit pending delivery and cursor together
    C->>R: POST signed event
    R->>R: Commit receipt and work once per event ID
    R-->>C: 204
    D->>R: Pull accepted work over outbound connection
    R-->>D: Return work
```

### Quipu records the lapse

On a writable primary, move due selection inside the sweep transaction.
For each newly marked fact, generate a UUIDv4 once and persist it as
`payload.event_id` alongside `fact_tx`, `predicate` and `expires_at` in the
ROOT `entity.lapsed` event. Store the entity IRI in the event's `subject`.
Roll back detection, mark and event together on failure. Release the writer
before any stream I/O. Requests never wait for a sweep or delivery tick.

The durable event log serves as Quipu's outbox. Retain unread lapses until
the consumer confirms durable intake. A lapse mark alone cannot reconstruct
a pruned event. Require a retention guarantee before activation and alert
on lag or a replay gap. Stop on a gap until the missing events are restored.

### The consumer pulls and checkpoints

Require authenticated reads over verified TLS. Ordinary reads default to
open, so require `read_auth = "bearer"` on the writable server and a valid
store credential (see `src/http_auth/read_auth.rs`). Keep that credential
separate from the receiver signing key.

Read ROOT via `GET /events/stream?types=entity.lapsed&since=<offset>`.
This change stream carries events, including deadlines that pass without
a fact write. The fact feed at `/changes/stream` uses transaction IDs and
cannot substitute for it. See the [REST reference](../book/src/reference/rest-api.md#get-eventsstream-and-get-changesstream).

For each page, copy the subject, type and payload fields into the wire
object below. In one local transaction, insert pending deliveries keyed by
event ID and save the page's `next_offset`. Persist immutable body bytes,
destination identity, attempts, next due time, lease and last result.
Only then acknowledge that offset via `POST /events/commit` for the
dedicated consumer. Reconnect from the local checkpoint after failure.
A frame ID alone proves no durable intake. Never use `fact_tx` as a cursor.

Intake is at least once. Ignore identical replays by event ID without
resetting delivery state. Halt and alert on a missing ID or conflicting
content. Keep pending rows independently of Quipu event retention.

### The consumer signs and delivers

Configure the consumer with `key_file` and exactly one of `unix_socket`
(absolute path) or `url` (HTTPS with verified server identity). Reject
redirects, URL credentials and invalid configuration. Never reroute queued
rows on configuration change. Read exactly 32 raw secret bytes from a
protected file. Never log keys, headers or bodies. Fail closed and alert
on key errors.

1. Claim one due row, increment attempts and commit a five-second lease
   before signing or sending. Settle only the matching lease. Count expired
   leases as failed attempts after restart.
2. Limit each attempt to 500 ms total including DNS, connect and response.
   Only 2xx confirms receipt. Retry transport errors, timeouts, 408, 429
   and 5xx with uniform jitter between half and all of 1, 2, 4 and 8 seconds
   respectively. Stop after five attempts or immediately on other responses.
3. Persist terminal `undelivered` rows for explicit recovery with the same
   ID and bytes. Never reset them automatically. Export a consumer gauge
   counting these rows and alert while positive or when the queue stalls.
   Record UTC attempt start/end, duration and outcome. Keep IDs out of
   metric labels.

## Receiver wire contract

The signature authenticates the stream consumer to the receiver.
The consumer sends one HTTP POST per lapse to the configured URL or, over the Unix
socket, to `/v1/lapses` with `Host: localhost`. Require
`Content-Type: application/json`, no content encoding and a UTF-8 JSON
object with exactly these fields and no duplicate keys.

```json
{
  "event_id": "30a39d34-70d6-4ff2-a18b-6afbc074b846",
  "type": "entity.lapsed",
  "subject": "urn:example:task",
  "predicate": "https://quipu.dev/ontology/expiresAt",
  "expires_at": "2026-01-02T03:04:05Z",
  "fact_tx": 42
}
```

Use the entity IRI, original RFC 3339 deadline and asserting transaction
(JSON integer, signed 64-bit range). Require exactly one of each header.

- `Quipu-Event-Id` is the canonical lowercase UUIDv4 in the body.
- `Quipu-Timestamp` is the attempt time in decimal Unix seconds, no sign,
  leading zeros or whitespace. Refresh it for each retry.
- `Quipu-Signature` is `v1=` followed by 64 lowercase hex digits encoding
  HMAC-SHA256 with the shared key over the following byte concatenation.
  LF is one byte (0x0a). Append no trailing delimiter.

```text
ASCII(event_id) || LF || ASCII(timestamp) || LF || raw_body
```

Reject malformed, duplicate, stale or unauthenticated headers with 401.
Allow at most 300 seconds of clock skew in either direction. Compare MACs
in constant time over the received bytes before parsing or deduplicating.
Reject invalid bodies or ID mismatches with 400. For Unix connections also
check the consumer service UID via SO_PEERCRED where available.

Delivery is at least once with bounded attempts. A lost acknowledgement can
produce duplicates and exhaustion can leave receipt unknown. Atomically
persist the receipt and local work under a unique event ID before returning
204. Retain the ID and body for the entire replay lifetime, including manual
recovery. Return 204 again for an identical committed duplicate, 409 for
different bytes under the same ID and 503 promptly if durable acceptance
is unavailable. Never wait for a tick or call back into Quipu for a receipt.

## Implementation acceptance

- Fail between mark and event and verify rollback. Restart after commit
  and read the same ID, subject and asserting transaction by offset.
  Reject missing or invalid stream credentials.
- Crash on either side of the local checkpoint and before acknowledgement.
  Replay the page and verify one pending row per ID. Test retention during
  disconnection, gap alerts and recovery after acknowledged events expire.
- Use a fake clock and deterministic jitter to verify deadlines, restart
  during a claim, stale settlement, fifth failure, alert and recovery.
- Verify both transports offline against identical signed bytes. Reject
  tampering, expired and future timestamps, wrong keys, peer mismatch and
  redirects. Race duplicate requests, lose an acknowledgement and prove
  exactly one durable local action per ID, including two IDs sharing a tx.
- Verify the downstream client pulls work without accepting connections
  and that Quipu needs neither a receiver key nor a push subscription.
