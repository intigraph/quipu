# Authenticated lapse callbacks

Proposed contract, version 1. Disabled by default. The existing push endpoint
cannot authenticate a lapse to a receiver. Keep activation off until both
sides pass the checks below.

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

## Proposed sender

Add an optional `[quipu.lapse_callback]` section with `key_file` and exactly
one of `unix_socket` (absolute path) or `url` (HTTPS with verified server
identity). Use a dedicated receiver key and pin the destination to the
configuration. Reject redirects, URL credentials and invalid configuration.
Registry callers cannot choose a signing key or redirect signed traffic.
Read exactly 32 raw secret bytes from a protected file outside the writer
guard. Never log key material, headers or bodies. Fail closed on key errors
and alert. Outbound only, with no Quipu listener.

1. On a writable primary, move due selection inside the sweep transaction.
   For each newly marked fact, append its event and one pending outbox row
   atomically. Roll back all three on failure. Persist a random UUIDv4,
   unique event offset, destination identity, immutable body bytes, state,
   attempts, next due time, lease token and expiry, and last result class.
   Retain rows independently of event pruning. Never reroute queued rows on
   configuration change. Requests return without waiting for either worker.
2. A separate worker claims one due row under a short transaction, increments
   attempts and commits a five-second lease. Drop all guards before signing,
   connecting, sending or waiting. Reacquire briefly to settle only the
   matching lease. Recover expired leases as failed attempts after restart.
   Split legacy push into prepare, unlocked POST and conditional cursor
   commit as well. Check subscription generation and previous cursor before
   advancing. Preserve legacy wire format and keep signed delivery separate.
3. Limit each attempt to 500 ms total including DNS, connect and response,
   always below the configured write budget (cap at one quarter of it).
   Only 2xx confirms receipt. Retry transport errors, timeouts, 408, 429
   and 5xx with uniform jitter between half and all of 1, 2, 4 and 8 seconds
   respectively. Stop after five attempts or immediately on other responses.
   Persist `undelivered` and retain for explicit recovery with the same ID
   and bytes. No automatic reset on restart.
4. Export `quipu_lapse_callback_undelivered` from durable state and alert
   while positive. Also alert on a stalled queue or sender configuration
   failure. Record UTC attempt start/end, duration and outcome alongside
   separate writer wait and hold intervals for claim and settlement. Keep
   IDs out of metric labels.

## Receiver wire contract

Send one HTTP POST per lapse to the configured URL or, over the Unix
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
check the expected service UID via SO_PEERCRED where available.

Delivery is at least once with bounded attempts. A lost acknowledgement can
produce duplicates and exhaustion can leave receipt unknown. Atomically
persist the receipt and local work under a unique event ID before returning
204. Retain the ID and body for the entire replay lifetime, including manual
recovery. Return 204 again for an identical committed duplicate, 409 for
different bytes under the same ID and 503 promptly if durable acceptance
is unavailable. Never wait for a tick or call back into Quipu for a receipt.

## Implementation acceptance

- Inject a failure after enqueue and prove rollback. Restart after commit,
  prune events and verify the same pending bytes survive.
- At entry to a fake transport, acquire the writer independently. Stall the
  transport and complete a concurrent write before releasing it. Exercise
  both signed and legacy delivery, including subscription replacement.
- Use a fake clock and deterministic jitter to verify deadlines, restart
  during a claim, stale settlement, fifth failure, alert and recovery.
- Verify both transports offline against identical signed bytes. Reject
  tampering, expired and future timestamps, wrong keys, peer mismatch and
  redirects. Race duplicate requests, lose an acknowledgement and prove
  exactly one durable local action per ID, including two IDs sharing a tx.
