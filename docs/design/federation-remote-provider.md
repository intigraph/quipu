# Design: `RemoteProvider` — reaching remote Quipu instances

> **Implementation status (2026-08-12):** ✅ **Built (quipu-tkh).**
> `RemoteProvider` and `federated_from_config()` live in
> `src/provider/remote.rs` behind the `remote` feature and are re-exported
> from `lib.rs`; `RemoteEndpoint` grew the §3 `auth_token`/`timeout_ms`
> fields; `query_all` reports per-provider outcomes with the §4.1 bugs fixed;
> and `POST /query` with `"federated": true` fans out through the federated
> provider per request, returning `providers` + `complete` alongside the
> `_provider`-tagged rows. Startup still health-checks every configured
> remote.
>
> **Reading this document now.** §§1, 3, 4 and 5 were written before the
> feature was built. Their "currently" and "today" statements — the two-field
> `RemoteEndpoint`, the ignored `federation.remotes` warning, the silent skip
> in `query_all` and the two §4.1 bugs — describe that earlier source and are
> historical. [§9](#9-current-behaviour) records the behaviour checked against
> current `main`.

## 1. The dependency question is already answered

Issue #47 says "no outbound HTTP client dependency exists yet … so this needs a
dep decision." That is **stale**. `Cargo.toml` already carries:

```toml
ureq = { version = "2", default-features = false }
```

(That was the declaration when this was written. The dependency is now
`ureq = { version = "2", features = ["tls"], optional = true }`, enabled by the
`remote` feature, because remotes can be HTTPS.)

and the event-push delivery worker already makes outbound POSTs with it
(`quipu-server`'s push tick, via `store::push::deliver_tick`). So:

**Decision: use `ureq`.** No new dependency, no second HTTP stack in the binary,
and the failure modes are ones this codebase has already met. `ureq` is
blocking, which is correct here — every `GraphProvider` method is synchronous by
trait signature, and the server already runs store work on
`tokio::task::spawn_blocking`.

Rejected: `reqwest` (drags in a second TLS stack and an async runtime for a
sync trait); a hand-rolled client (no).

## 2. The remote contract

A remote is another `quipu-server`. Each trait method maps to one endpoint that
already exists:

| Trait method | Endpoint | Request | Response |
|---|---|---|---|
| `query(sparql)` | `POST /query` | `{"query": "<sparql>"}` | `QueryResult` JSON |
| `entities(type, limit)` | `POST /cord` | `{"type": …, "limit": N}` | `{"entities": […]}` |
| `health()` | `GET /stats` | — | `{"facts", "entities", "predicates"}` |

`/stats` is deliberately the health probe rather than `/health`: it is the
cheapest call that proves the remote can actually reach its store, and it
supplies `fact_count` for `ProviderStatus` in the same round trip. It is
generation-cached on the remote, so polling it is O(1) after the first call.

## 3. Config — three fields the current schema lacks

`RemoteEndpoint` is `{name, url}`. That cannot talk to any remote that took the
project's own advice and set `server.auth_token`, and it cannot bound a hung
peer. Extend it:

```toml
[[quipu.federation.remotes]]
name       = "kotare"
url        = "http://quipu.kotare.example:3030"
auth_token = "…"     # optional; sent as `Authorization: Bearer …`
timeout_ms = 5000    # optional; default 5000
```

`auth_token` is `Option<String>` and defaults to `None` (open remote).
`timeout_ms` defaults to 5000 — long enough for a real query, short enough that
one dead peer does not dominate a federated call. Both are additive, so existing
config files keep parsing.

Reading a token from config in plaintext is the same posture the server already
takes for its own `server.auth_token`; this design does not change it, and an
env-var indirection is a separate concern for both.

## 4. Failure semantics — the decision that actually matters

`FederatedProvider::query_all` currently does this:

```rust
if let Ok(result) = provider.query(sparql) { … }
```

A provider that errors is **silently skipped**. With only `LocalProvider` that
was nearly unreachable. The moment a remote exists it becomes the common case —
a peer is down, a token is wrong, a network blips — and the caller receives a
`200` with fewer rows and no indication that a third of the federation did not
answer. That is exactly the failure class #53 was about: successful-looking,
silently incomplete.

**Decision: a federated query reports which providers answered.**

- A remote that is unreachable, times out, returns non-2xx, or returns
  undeserializable JSON **does not abort the federated query** — issue #47 is
  explicit about that, and it is right: one dead peer must not deny the whole
  result.
- But the outcome is **reported**, not swallowed. `query_all` returns the merged
  rows *plus* a per-provider outcome list, and the REST/MCP surface carries it:

```json
{
  "rows": [ … ],
  "providers": [
    {"name": "local", "ok": true,  "rows": 12},
    {"name": "kotare",  "ok": false, "error": "timeout after 5000ms"}
  ],
  "complete": false
}
```

`complete: false` is the one-field answer to "can I trust this result set as
exhaustive?" — the same job the `embeddings` block does for `/context`.

- `health()` keeps issue #47's rule: unreachable → `ProviderStatus { healthy:
  false, message: Some(reason) }`, never an `Err` that aborts `health_all`.

### 4.1 Two existing bugs in `query_all` to fix in the same change

Both are latent today and load-bearing once a second provider exists:

1. **`variables` is taken from the first provider that answers**, and every
   later provider's rows are merged under it. Two providers answering the same
   SPARQL should agree, but a remote running an older quipu may not. Merging
   mismatched rows silently mislabels columns. Fix: if a provider's variable
   list differs from the established one, record it as a provider-level failure
   rather than merging.
2. **`provider_var_added` is computed once, from the first provider.** If the
   first result already contains `_provider`, the flag stays false and *no*
   provider gets tagged — including ones that would have needed it.

## 5. Wiring — retiring the dead config

`unwired_warnings()` currently warns that `federation.remotes` is ignored, and
`config.rs`'s `UNWIRED_TOP_LEVEL` test guard lists `"federation"`. When
`RemoteProvider` lands, **both must be updated in the same change** — the guard
exists precisely to force that, and the repo treats a settable-but-inert knob as
a defect.

Construction happens where the store is built (`quipu-server` startup):
configured remotes become `RemoteProvider`s, joined with a `LocalProvider` in a
`FederatedProvider`. With no remotes configured, the federated path is
byte-identical to today's local-only behaviour.

## 6. Testing

Unit-level against a mock HTTP server, per issue #47's constraint — **no live
interop test** (kotare is memory-contended, aegis-vj9g). A tiny
`std::net::TcpListener` on an ephemeral port serving canned responses is
sufficient and adds no dependency:

- [x] `query` round-trips a `QueryResult` from a canned `/query` response
      (shape-level `parse_query_response` tests + through the mock remote)
- [ ] `entities` round-trips a `/cord` response
- [ ] `health` maps `/stats` to `ProviderStatus` with `fact_count`
- [x] Unreachable remote → `healthy: false`, and `query_all` still returns the
      local rows with `complete: false` and a named failure
- [ ] Timeout is bounded by `timeout_ms`, not by the OS default
- [x] `auth_token` is sent as `Authorization: Bearer …` (mock-server test, via
      `federated_from_config` so the config wiring is what is proven)
- [x] Non-2xx and malformed JSON are provider failures, not panics (every
      provider error becomes a `ProviderOutcome`, asserted in provider tests)
- [x] Variable-list mismatch is a provider failure, not a silent merge
- [x] `_provider` tagging is correct when the first provider already has the key

## 7. Deliberately out of scope

- **Open SERVICE destinations.** SPARQL 1.1 `SERVICE` is now implemented as a
  query-planned subquery path using the same remote declarations and labels.
  It is deliberately separate from `GraphProvider`'s whole-query fanout.
  Variable endpoints remain out of scope by policy: query data cannot widen
  the operator's remote allowlist.
- **Join pushdown.** Every provider gets the full query text and answers
  independently; results are unioned, not joined across providers.
- **Write federation.** Remotes are read-only. There is no distributed
  transaction here and this design does not open one.

## 8. Related

- [federation.md](../book/src/architecture/federation.md) — the user-facing doc,
  whose 🟡 banner comes down when this ships.
- `src/provider.rs`, `src/config.rs` (`FederationConfig` / `RemoteEndpoint`).
- quipu#47 (this feature).

## 9. Current behaviour

Checked against current `main` (`src/provider/remote.rs`,
`src/provider/mod.rs`, `src/config/federation.rs`, `src/query_endpoint.rs`).

**Build and endpoints.** `RemoteProvider` needs the `remote` feature, which
`server` implies. It calls `POST /query`, `POST /cord` and `GET /stats` on the
remote, sending `Authorization: Bearer …` when `auth_token` is set.

**Timeouts.** A remote built from configuration uses `timeout_ms`, which
defaults to 5000 ms. A bare `RemoteProvider::new` uses 30 s until
`with_timeout` overrides it.

**Labels and floors.** A remote can carry an operator-declared label: trust,
trust chain, trust rank and freshness, declared locally and never read from
the remote. A partial declaration is refused. Configured `[quipu.labels]`
floors gate the federated path as they gate the local one, so a remote below a
floor fails the query rather than widening it. `federation.pendants` declares
local verified pendants for exact SPARQL `SERVICE` URLs only. They are not
`GraphProvider` members.

**Federated `POST /query`.** With `"federated": true`:

- `valid_at`, `tx`, `graph` and `row_labels` are refused with `400`, because
  they shape only the local evaluator and are not forwarded;
- the response has `variables`, `rows`, `count`, `providers` (each with
  `name`, `ok`, `rows`, `error` and `label`, which is `null` when undeclared),
  `complete` and the composed dataset `labels`;
- rows already carrying `_provider` keep their tag;
- a provider whose variable list disagrees with the established one is
  recorded as a failed provider, not merged;
- the union is capped at `max_sparql_rows`. When it is cut, the body adds
  `truncated: true`. This is independent of `complete`.

`complete` means every provider answered successfully. It is not a proof that
any provider's underlying data is complete, and `complete: true` with
`truncated: true` is possible.

**SERVICE is separate.** SPARQL `SERVICE` evaluation uses its own planner
path (`src/provider/service.rs`) and does not go through this whole-query
fanout.

**Still unchecked.** The §6 boxes for `/cord` round-trips, `/stats` health
mapping and a hung peer bounded by `timeout_ms` remain open. A dead-port test
does not prove the hung-peer case. Startup health-check coverage is not
established here.
