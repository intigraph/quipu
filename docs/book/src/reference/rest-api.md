# REST API

Request logs distinguish caller-declared host and agent from the receiver's
observed network hop. Direct HTTP requests include `transport_peer` and
`transport_peer_source: "socket"`; unavailable transport context is `null` with
source `"unavailable"`. A proxy's socket identifies that proxy, not the originating
agent. Internal MCP or stdio dispatch may have no socket context. Forwarded
headers do not establish this observation, and neither a socket address nor a
declared agent authenticates a writer. Credentials and request bodies are not
included in these fields. Existing authorization outcomes remain separate.

Write-route logs also include the bounded declaration class in
`request_provenance` and missing required field names in
`request_provenance_missing`. These describe requests, including refusals;
they do not assert that a transaction committed and must not replace committed
write-coverage metrics. Model and session values are not added to logs.

The `quipu-server` binary exposes the Quipu server API over HTTP (Axum). Not
every operation is an HTTP route: some, such as applying the namespace registry,
are CLI-only. Which routes need which credential depends on the authentication
profile the server runs with.

## Entity namespaces

`GET /namespaces` and `POST /namespaces` list the registered entity namespaces.
The listing is read-only; configuration changes are applied with
`qp namespaces apply`. See [entity namespaces](namespaces.md) for registry
configuration and audience-bound publication. Authenticated `POST /entity_ref`
accepts `action: "mint"` or `action: "resolve"` with the request fields described
there; resolution returns a descriptor without fetching the resolver.

## Queued write timeouts

Under `[quipu.search]`, `request_timeout_ms` covers queueing and execution
for handlers using request admission. Its default of `0` disables this budget.
For `/episode`, `episode_request_timeout_ms` overrides it when positive and
inherits it at the default of `0`. The separate `query_timeout_ms` clock starts
at query evaluation.

When a request budget expires before a tool write starts, the server returns
HTTP **503**, `Retry-After: 1`, and a JSON error with `code: "write_not_started"`,
`write_started: false`, and `waited_ms`. This covers write admission and the
first writer acquisition of the tool endpoints, including `/episode` and
`/set`. The check runs before signed nonce settlement. The tool did not run,
so the caller can retry after the indicated delay.

A real query timeout still returns **408** with query-specific advice. Do not
infer that a write was unrun merely from a 408, a zero elapsed time, a transport
failure, or a gateway error. A timeout after execution begins may have committed;
verify the requested facts and preserve the same payload before retrying.
These diagnostics do not change the configured request budget or bound direct
protocol handlers that bypass tool-write admission.

## Shed reads

Under `[quipu.server]`, `read_admission_wait_ms` defaults to `0` (early
shedding off). A positive value limits the wait for ordinary read admission
to the smaller of that interval and any remaining request budget. A read
that misses this deadline returns HTTP **429** with `Retry-After` and
`code: "read_not_started"`, `read_started: false`. The read did not run, so
retry after the indicated delay. Send `X-Quipu-Priority: background` on
non-critical reads. With shedding enabled they never queue and must leave
`read_background_reserve` permits free (default `1`). With one admission permit
and the default reserve, every background read is shed while this mode is on.
See
[Read concurrency](read-concurrency.md#early-read-shedding).

## Unrecognized request fields

Successful tool-backed JSON endpoints report unrecognized top-level request keys
in a sorted `ignored_fields` array. Requests containing only recognized keys omit
that field. The accepted keys come from the tool's input schema, with HTTP adapter
fields accounted for separately. `/reason`, `/subscriptions`, `/graph/create`,
and `/graph/label` also report unrecognized keys. Errors retain their existing status and response body.

This is reporting, not rejection or a preview mode. For example, a successful
`POST /knot` containing `"dry_run": true` still **writes** and includes
`"ignored_fields": ["dry_run"]`. `/knot` does not support dry runs.

`POST /export` and `/query` responses negotiated as standard SPARQL results or RDF
preserve their standard bodies and report the JSON array in the
`X-Quipu-Ignored-Fields` response header instead. `/search/nodes` reports `verbose`
as ignored; the separate `/search_nodes` endpoint supports it.

Reporting covers undeclared top-level fields, not nested keys, value types, or
whether a recognized option applies to a particular action. It does not cover
non-tool endpoints such as `/share`, `/import`, `/import/promote`, entity GETs,
SPARQL protocol form fields, or direct Rust library calls. An absent warning on
those surfaces is not evidence that every supplied field was used.

## Starting the Server

The `quipu-server` binary requires the `shacl`, `onnx` and `server` features.
For ordinary HTTP startup it reads `[quipu]` from the first file found,
checking `.bobbin/config.toml` in the working directory before
`$HOME/.config/bobbin/config.toml`. An unreadable or invalid file stops startup.
If neither exists, the server uses built-in defaults. Command-line overrides
apply after loading the file.

```bash
quipu-server --db my.db --bind 127.0.0.1:3030
```

| Flag | Description |
|------|-------------|
| `--db <path>` | Store database path (default: `.bobbin/quipu/quipu.db`) |
| `--bind <addr>` | Bind address (default: `127.0.0.1:3030`) |
| `--check-config <path>` | Validate one configuration file and exit; takes no other option |
| `--read-only` | Serve a read-only SQLite replica |
| `--primary-url <url>` | The replica's primary, named in write refusals and polled for lag |
| `--max-tx <n>`, `--max-duration <d>`, `--exit-on-refusal` | Bound a [relay](#scoped-relay-reads) run: stop after `n` committed transactions, after a duration (`ms`, `s`, `m`, `h`; default seconds), or at the first refused frame |
| `--embed-backfill` | Embed every entity before serving; startup fails if that fails |
| `--local-endpoint <path>` | Serve only the local profile from that configuration, on a Unix socket |
| `--mcp-stdio`, `--mcp-token-file <path>` | Serve [MCP](mcp-tools.md) on stdin/stdout instead of HTTP, with an optional private bearer file for writes |
| `-V`, `--version`; `-h`, `--help` | Print and exit |

To validate a candidate file, run `quipu-server --check-config path/to/config.toml`
on its own. This checks configuration and credentials without opening the
store or binding a listener. It does not select a file for subsequent starts.

`--read-only` selects a SQLite replica. Supply its primary HTTP(S) URL via
`--primary-url` or `[quipu.server.replica] primary_url`. The flag preserves
the configured `expected_store_id` used by [replica readiness](#get-replicaready).
Setting `[quipu.server] read_only = true` alone disables ordinary writes
without selecting replica mode.

### Scoped current reads

The optional [scoped read profile](scoped-reads.md) runs a dedicated read-only
HTTP service. Its route list takes precedence over the endpoint descriptions
below. It serves POST `/query`, `/export` and `/acquire` and GET `/graphs` under
a verified identity and read grant. Public GET/HEAD `/health` and `/version`
return fixed metadata (GET body `{"service":"quipu","profile":"scoped-current/v1"}`).
Other routes, including `/stats` and `/replica/ready`, are denied. Invalid
profiles refuse startup and there is no fallback to unrestricted handlers.

## `GET /.well-known/void`

Returns a live VoID and SPARQL 1.1 Service Description projection. The default
representation is Turtle; send `Accept: application/ld+json` for JSON-LD. The
document advertises the query endpoint, exact dataset and named-graph counts,
used vocabulary namespaces, executable result formats, and compiled entailment
features. Quipu's share `manifest.json` remains the integrity contract.

## Read Concurrency

Ordinary reads use a pool of read-only connections by default. Writes keep the single
FIFO-fair writer connection. WAL already permits N concurrent readers alongside
one writer — before the pool, every read took the writer's mutex, so that
capability was present and unused.

```toml
[quipu.server]
read_pool_size = 4    # default, 0 disables the pool
read_processes = 0    # default, no reader processes
```

MEASURED on a 160k-fact store, same binary, pool the only variable (`server-CPU`
divided by wall time, so it counts cores actually used rather than inferring
them):

| | N=8 concurrent | N=16 |
|---|---|---|
| `read_pool_size = 0` | 1.09s, **1.00 cores** | 2.18s, **0.99 cores** |
| `read_pool_size = 8` | 0.43s, **6.40 cores** | 0.80s, **6.80 cores** |

`quipu_store_wait_seconds_total` — time spent acquiring, exported on `/metrics` —
fell to **0.000s** with the pool on in this measurement. The counter includes
writer contention. Check the caller and endpoint before attributing a rise
to the [reader queue](read-concurrency.md#early-read-shedding).

Wall-clock speedup is smaller than the core count because each query costs more
CPU when eight run at once (2.6x for a full scan, 1.4x for an index lookup —
shared-cache contention, not a lock). The pool removes the serialisation; it
cannot make a memory-bandwidth-bound scan free.

Three cases where the pool disables itself, all announced on stderr at startup:

- **an in-memory store** — each `:memory:` connection is its own empty database,
  so a pool there would not be slow, it would be wrong;
- **a configured vector delegate or local vector backend** — those are not
  shareable with a read-only connection, and several pooled handlers
  (`/search_nodes`, `/search_facts`, `/unified_search`, `/ask`) are vector-backed.
  Rather than answer the same question from two different indexes depending on
  which connection took it, the pool stands down;
- **configured attachments** — a plain read-only open does not mount them, so
  reads use the composed writer connection.

If opening a reader fails, the server warns and stops opening more. It sets
aside one successful connection, if available, for replication. Ordinary read
admission gets one permit per ordinary reader, with a minimum of one.
With [reader processes](read-concurrency.md#read-processes-opt-in-isolation)
enabled, the primary opens no local pool. It still handles `/stats` itself.

`read_pool_size = 0` is the rollback. It is startup
configuration: edit the config and restart the server (no rebuild or redeploy),
but a running server does not pick it up live.

## Authentication

**Legacy migration profile: reads are open; writes need a bearer token.** When
required session keys are disabled and an auth token is configured, write endpoints require:

```text
Authorization: Bearer <token>
```

In that legacy profile, reads such as `/query`, `/search`, entity lookups,
`/health` and `/version` need no credential. `/identity` always requires a signed
session identity.

A bearer refusal returns HTTP 401 with a JSON `reason` of
`missing_or_invalid_bearer_token`, `credential_type: "bearer"`, the endpoint,
and provisioning guidance. Clients should configure a matching
`QUIPU_AUTH_TOKEN` or `QUIPU_AUTH_TOKEN_FILE`; retrying an absent or rejected
credential does not repair it. Signed authentication uses the existing protected
registry with a registered, unexpired identity and write scope; read routes also
accept that signature. Signed mutations are accepted on `/knot`, `/update`,
`/episode` and `/graph/create` only, and signed requests cannot carry URL query
strings. A refused signature returns 401 with `reason: "attestation_refused"`
and a `verdict`, and never falls back to a bearer on the same request.

Set `[quipu.server] session_keys = { required = true, onboarding_read_paths = [] }`
only after completing the client and distinct-OS-user migration. This policy
requires signed keys even for reads; a shared or named bearer is insufficient.
The optional onboarding list admits only unique exact `/health` and `/version`
GET/HEAD paths. Other paths, wildcards and duplicates fail startup validation.
Strict mode refuses OPTIONS outside CORS, requiring a same-origin client or an
authenticated broker. This option is default OFF and performs no enrollment.

### Require credentials for reads

To keep a writable store private, opt in to bearer checks on reads:

```toml
[quipu.server]
read_auth = "bearer" # default: "open"
# Provision auth_token or crew_credentials_file through your credential system.
read_auth_exempt_paths = ["/health", "/version"] # default; [] protects both
```

Anonymous reads and another store's bearer receive the existing JSON HTTP 401
refusal. The current bearer, an unexpired previous bearer, or a registered named
credential authenticates reads, including `/query` with a `tx` pin, `/watermark`,
`/validate`, `/stats`, search, and entity reads. Write authorization is unchanged,
and that cuts both ways: with only named credentials configured and no shared
`auth_token`, reads require a named bearer but ordinary writes stay open. Set a
write bearer (or read-only mode) as well if writes must be closed.
A read-only server can also serve authenticated reads. Signed reads additionally
need an accepted bearer when this profile is enabled; strict session-key policy
continues to apply independently.

Exemptions accept only unique exact `/health` and `/version` paths, for GET/HEAD
only. CORS OPTIONS preflight bypasses the read bearer check. Invalid paths,
duplicates, a missing credential authority, or combining this profile with
scoped reads, a replica, or a relay refuse startup and `--check-config`.

### Provision a client credential

The server administrator issues credentials through the deployment's approved
secret distribution channel. For a shared bearer, the supplied value must match
an active server bearer. For a named credential, the administrator registers its
verifier and activates the validated registry before supplying the plaintext to
the client. Installing an arbitrary token on a client cannot grant access.

Shantytown and Tambo use `~/.config/quipu/token` as the default credential
file. A nonempty `QUIPU_AUTH_TOKEN` overrides `QUIPU_AUTH_TOKEN_FILE`, which
overrides this default. Files are read at request time. This is a client
convention; the server neither reads your home directory nor distributes secrets.

```sh
install -d -m 700 "$HOME/.config/quipu" && install -m 400 /secure/issued-token "$HOME/.config/quipu/token"
st ops doctor quipu --no-latest
# Or, on a Tambo host:
tambo doctor
```

Keep an existing explicit file override until provisioning and rotation move
together. Do not create independent copies that can diverge at rotation. Never
put a token value in command arguments, logs, issues, or version control.

The doctor check POSTs an empty object to `/episode`. Authentication and
read-only policy run before episode parsing: an accepted request receives
HTTP 400 with `invalid episode JSON: missing field ...`, and stores nothing.
HTTP 401 means a missing or rejected bearer; HTTP 403 with
`reason: server_is_read_only` means no credential can permit the write.
Network failures and unexpected responses leave authorization unproven. This
check proves access to the write handler, not a successful storage commit.

### Additive named credentials

`[quipu.server].crew_credentials_file` optionally points to a local JSON registry
of SHA-256 verifiers for administrator-issued, high-entropy bearer tokens. Keep
`auth_token` in place: named credentials are additional identities and do not
replace the current or previous shared bearer. Public reads and read-only mode
retain their behavior. An unconfigured registry changes nothing.

The file has `version: 1` and a `credentials` array. Each entry contains
`credential_id` (a unique non-secret identifier), `principal` (an absolute crew
IRI), `audience` (exactly `quipu`), and `token_sha256` (64 lowercase hex digits,
the SHA-256 of the presented token string). Issue at least 32 cryptographically
random bytes per credential and encode them for transport; this fast verifier
is not suitable for human passwords. The issuer must verify that the principal
is an existing crew identity. Parsing a registry checks syntax, not graph membership.
No bearer plaintext belongs in this file or in the graph.

Set `"read_only": true` on an entry to issue a named reader. Omitting it or
setting it to `false` preserves the ordinary named writer grant. A reader can
authenticate an ordinary or central `/query` but cannot authorize write-class
requests, including graph-store PUT, POST and DELETE. This restriction does
not limit which graphs an otherwise authorized read can see. Use a distinct
token and keep `auth_token` configured to prevent anonymous writes.
Use `read_auth = "bearer"` to protect ordinary reads from anonymous access.

Upgrade the server before adding `read_only` entries. Release 0.19.27 rejects a
registry that contains one. With `read_auth = "bearer"` it refuses to start.
With `read_auth` unset it starts with a warning and activates no named
credential from the file, including ordinary writers.

To revoke a reader, atomically replace the registry without its entry.
Central composed queries check the current registry before execution and
again before releasing results. Restart the server to replace the startup
snapshot for ordinary requests. Public reads remain public.

Ordinary authentication captures an immutable policy at startup. Invalid optional registries are
reported without their contents; shared authentication remains available. Validate
and atomically install a complete registry before provisioning clients. A restart
with an invalid registry will not activate its named credentials; preserve the
last validated file and verify candidate configuration before a rollout. This
registry does not issue or rotate tokens.

Named writes produce `authenticated_request_start` and
`authenticated_request_complete` JSON audit events with credential ID, principal,
method, route, and a process-local correlation ID. Missing completion is
indeterminate. The credential principal is independent of declared actor, task,
and source values. Import/promotion and RDF graph-store transactions use the
registry principal through their existing authenticated-actor paths. Locally
created fact transactions also retain separate authenticated evidence, exposed
as `authenticated` by `/transactions`. Generic handlers preserve caller-declared
`actor` and `source`; neither can replace this credential evidence.

The evidence is inserted inside the fact transaction's savepoint, including fork
materialization and overlay tombstones. Rollback removes it. Owned request
context crosses blocking dispatch and deferred snapshot promotion, and is
restored before a worker thread is reused. Schema/registry operations without a
fact transaction retain request-level audit only. Library/CLI writes without an
HTTP identity and copied historical transactions have null local authentication
evidence; a foreign actor is not proof of possession of a local credential. End-to-end MCP attribution
requires the proxy to select the corresponding downstream Quipu credential.

### Read-side provenance object

Each entry of `GET /transactions` and `POST /entity_history` (and the MCP
`quipu_transactions` and `quipu_entity_history` tools) carries an additive
`provenance` object beside the unchanged `authenticated` and `declared` keys.
It is computed on read, never stored:

```json
"provenance": {
  "effective": {
    "agent":   {"value": "urn:crew:signer", "basis": "attested"},
    "session": {"value": "binding-s1",      "basis": "attested"},
    "harness": {"value": "claude",          "basis": "declared"}
  },
  "superseded": {"session": {"value": "forged-session", "basis": "declared"}},
  "completeness": "complete",
  "state": "observed"
}
```

- On an `attested_session` transaction the effective agent is the verified
  principal and the effective session is the binding session. A declared
  `X-Quipu-Agent` or `X-Quipu-Session` on that transaction appears only under
  `superseded`. A signed row written before the binding session was persisted
  has no effective session.
- On any other transaction, including bearer writes, every field is
  `declared`. Harness, host and model are always declared.
- `completeness` is the class `quipu_write_provenance_total` counted for the
  same request (`complete`, `partial` or `absent`), computed by the same
  classifier, or `unknown` when there is no declaration to read.
- `state` is `observed` when a declaration row exists, `unknown-no-row` when
  the transaction wrote none (an engine write, an import, or a write from
  before declarations were retained), and `unknown-no-table` on a read-only
  open of a store that predates the table. An unknown state is not an empty
  declaration.

Host and session are disclosed only to an authenticated reader: a named
bearer or an attested session. Any other reader, including an unauthenticated
request on a no-auth server, the legacy shared bearer, and an in-process MCP
call with no request identity, gets the literal string `"redacted"` as the
`value` of `host` and `session` in `effective` and `superseded` (the `basis`
is kept), and as their value in the `declared` block. A redacted field is
never omitted, because an omission would read as "not declared". Agent,
harness and model are readable under the same graph read authorization as
the transaction `actor` and `source`. Redaction is applied after
classification, so `completeness` and `state` are the same for every reader.
The shared bearer remains `legacy-shared-bearer`, including if a registry entry
accidentally duplicates its verifier.

### Replication-only identities

`[quipu.server].replication_credentials_file` selects a **separate** version-1
verifier registry for an operator-authorized full-store standby. Its entries use
the same verifier format above, but never enter the graph-writer registry.
A matching credential authorizes only `POST /share/asof`,
`POST /replicate/stream` and `POST /replicate/challenge`. Other methods, paths,
graph mutations and ordinary reads refuse that presented credential rather than
falling back to anonymous access. This does not change existing public reads
made without that credential. It is not the tenant scoped-read/lease profile.

The source must retain write authentication. An absent, empty or invalid
configured replication registry prevents startup, as does overlap with a current,
previous or named writer credential. An unreadable writer registry cannot be
ignored when separation must be verified. Replica, relay, read-only and scoped
serving profiles and strict session-key-only mode refuse this bearer source-only
setting. Omission changes no policy.
The registry is captured at startup; atomic candidate validation and a normal
restart are required for installation or revocation. A credential has bearer
possession semantics: bind issuance and secret delivery to the admitted standby
host; a caller-supplied hostname is not host authentication.

This grants transport access, not proof of a complete replica. Bootstrap/cut
identity, source signing-key pinning, exact graph scope, retained history,
provider completeness, atomic shared-applier progress and challenge freshness
remain separate admission gates. Do not use the unsigned legacy follow path,
silently omit unsupported graphs, or enable read traffic from a successful
authentication check. No credentials are issued by configuring this file.

#### Graph-scoped replication

For a filtered follower, configure this profile on the signing source.

```toml
[quipu.server.scoped_replication]
credentials_file = "/etc/quipu/follower-verifiers.json"

[quipu.server.scoped_replication.policy]
policy_path = "/var/lib/quipu/owner-read-policy.db"
owner = "urn:example:owner"
```

Use a separate version-1 verifier registry and an existing, owner-controlled
read policy database outside the data store. This profile requires a single
source store without attachments. Give the follower only its dedicated bearer
and the pinned public key. Keep writer credentials on the source.

Issue a current `replicate` read grant to the registered principal for each
approved graph IRI. A query grant alone is insufficient. Bootstrap and stream
requests must explicitly name a nonempty scope. Every graph, including ROOT
and any context graph, must be covered or the entire request receives 403.
Challenges require the opening credential and a current grant for that scope.

The source checks grants on every poll and before releasing buffered frames.
Revocation, expiry, unreadable policy or a changed verifier registry stops
delivery. Discard incomplete cuts and transactions. Grant changes take effect
without restarting. Restart after replacing the verifier registry to activate
the new credentials. Bytes already delivered cannot be recalled.

##### Beside full-store replication identities

This profile may be configured together with
`replication_credentials_file`, for example to keep a full-store standby while
adding a filtered relay. The two registries must be disjoint: no principal IRI,
credential identifier or verifier may appear in both. A principal listed in
both refuses startup, and the error names the principal and both registry
files. Either registry being absent, empty or invalid also refuses startup.
With only one of the two configured, behaviour is unchanged.

Each replication bearer authenticates against exactly one registry:

- A bearer from `replication_credentials_file` keeps full-store (unscoped)
  replication. Owner read grants are not consulted for it, and it cannot
  challenge a session opened by a scoped credential.
- A bearer from the scoped registry receives only its current `replicate`
  grants. It cannot challenge a full-store session.
- Only the scoped registry also permits [feed subscriptions](#get-eventsstream-and-get-changesstream)
  to one named graph per subscription. Even an explicit ROOT grant cannot
  authorize a ROOT feed.
- Neither bearer can write, perform ordinary reads, or fall back to shared
  or named writer credentials.

#### Which routes are writes

The Access column of the [route index](#route-index) names every write route. It
is kept equal to `http_auth::WRITE_ENDPOINTS` in `src/http_auth.rs` by
`tests/rest_doc_drift.rs`.

Four entries surprise people, and all are deliberate:

| Endpoint | Why it is a WRITE |
|---|---|
| `/project` | Looks read-only — `stats`, `pagerank`, `ppr`, `components` only read — but `louvain` with `persist: true` **writes** `quipu:memberOfCommunity` and supersedes any prior derivation. The route is gated as a whole. |
| `/impact` | The answer is a report, but `remove: true` retracts speculatively under the writer and rolls back. |
| `/share/asof`, `/replicate/*` | They write nothing. They are write-class so that a standing copy of a store is never available to an unauthenticated or read-only caller. |
| `/shapes` | Gated even to *list*. Loading a shape set persists it, and a listed-but-unloaded set validates nothing while still reporting success. |

A refusal is never silent. Both refusals return a JSON body naming
the cause, so `curl -s` cannot render an auth failure as an empty result:

```json
{"endpoint":"/project","reason":"missing_or_invalid_bearer_token","error":"unauthorized: ..."}
{"endpoint":"/knot","reason":"server_is_read_only","error":"read-only mode: ..."}
```

`reason` is the stable field to branch on; `error` is prose and may be reworded.

## Request Attribution

Callers can attach two optional headers to every endpoint:

| Header | Meaning | Missing/invalid value |
|--------|---------|-----------------------|
| `X-Quipu-Client` | Stable caller kind, such as `query-first` or `graph-extract` | Falls back to `User-Agent`, then `unattributed` |
| `X-Quipu-Task` | Work-item join key, normally a bead id such as `aegis-3aybc` | `unattributed`; there is deliberately no inferred fallback |

Both values appear in request start/completion logs. The `client`, `task`, and
route-template dimensions are also exported by
`quipu_http_client_requests_total` and
`quipu_http_client_request_seconds_total`. Client and task identities have
independent cardinality budgets; excess caller-controlled values fold into a
visible `other` bucket instead of growing the registry without bound. Use
`increase(...[window])` for counter comparisons so process restarts do not
invalidate the result.

## Endpoints

POST endpoints take a JSON body (`Content-Type: application/json`) unless the
endpoint's section says otherwise. These POST endpoints accept other media
types:

| Endpoint | Accepted request media types |
|----------|------------------------------|
| [`POST /query`](#get-query-and-post-query) | `application/json`, `application/sparql-query`, `application/x-www-form-urlencoded` |
| [`POST /update`](#post-update) | `application/sparql-update`, `application/x-www-form-urlencoded` (not JSON) |
| [`POST /patch`](#get-diff-and-post-patch) | `application/sparql-update`, `application/rdf-patch` (not JSON) |
| [`POST /rdf-graph-store`](#getheadputpostdelete-rdf-graph-store) | `text/turtle`, `application/n-triples` (not JSON) |

Each of these returns 415 for any other `Content-Type`.

A request body may be up to 64 MiB unless the route's section states a lower
limit; a larger one returns 413. A JSON endpoint returns 415 without a JSON
`Content-Type`, 400 for malformed JSON and 422 when a field has the wrong shape
for a typed request.

Handler errors are JSON with an `error` message:

| Status | Cause |
|---|---|
| 400 | Any refusal without a status of its own: an invalid value, an unknown graph or a SHACL violation. A violation also lists the first 50 `violations` and sets `violations_truncated` |
| 403 | A policy, scope or feature switch denies the operation, or the server is read-only |
| 408 | The request or query deadline passed after admission |
| 409 | A conditional write lost, or a cursor crosses a [member migration boundary](#get-changes) |
| 422 | The query exceeds the join complexity limit |
| 429 | [A read was shed](#shed-reads) before it started |
| 503 | [A write did not start](#queued-write-timeouts), or a required reader, owner or upstream is unavailable |

`[quipu.server] cors_allowed_origins` limits browser origins; the default empty
list allows any. CORS admits GET, POST and OPTIONS with the `Content-Type`,
`Authorization`, `X-Quipu-Client` and `X-Quipu-Task` request headers, and exposes
`X-Quipu-Truncated`.

### Route index

Every route, with the credential class the server applies to it:

- **read** is open unless [read authentication](#require-credentials-for-reads)
  is on;
- **credential** is a read that asks for an accepted credential even while
  ordinary reads are open. Its section names the credential;
- **write** needs a write credential when one is configured, and is refused on a
  read-only server;
- **by method**: GET and HEAD are reads; PUT, POST and DELETE are writes.

Opt-in and platform-specific routes are listed too. The MCP transport is mounted
separately at `/mcp` ([MCP tools](mcp-tools.md)).

| Route | Methods | Access |
|---|---|---|
| [`/`](#ui-assets-not-documented-individually) | GET | read |
| [`/.well-known/void`](#get-well-knownvoid) | GET | read |
| [`/acquire`](#source-acquisition-post-acquire-acquirecomposed-acquireeligibility) | POST | read |
| [`/acquire/composed`](#source-acquisition-post-acquire-acquirecomposed-acquireeligibility) | POST | read |
| [`/acquire/eligibility`](#source-acquisition-post-acquire-acquirecomposed-acquireeligibility) | POST | read |
| [`/align/apply`](#cross-graph-alignment-post-alignpropose-aligndecide-alignapply) | POST | write |
| [`/align/decide`](#cross-graph-alignment-post-alignpropose-aligndecide-alignapply) | POST | read |
| [`/align/propose`](#cross-graph-alignment-post-alignpropose-aligndecide-alignapply) | POST | read |
| [`/ask`](#post-ask) | POST | read |
| [`/attest/challenge`](#attested-writes-post-attestchallenge-post-attestcommit-post-attestreceipt) | POST | write |
| [`/attest/commit`](#attested-writes-post-attestchallenge-post-attestcommit-post-attestreceipt) | POST | write |
| [`/attest/receipt`](#attested-writes-post-attestchallenge-post-attestcommit-post-attestreceipt) | POST | read |
| [`/cas`](#post-cas) | POST | write |
| [`/changes`](#get-changes) | GET | read |
| [`/changes/stream`](#get-eventsstream-and-get-changesstream) | GET | read |
| [`/context`](#post-context) | POST | read |
| [`/cooccurrence`](#post-cooccurrence) | POST | read |
| [`/cord`](#post-cord) | POST | read |
| [`/current`](#post-current-and-post-predicatecas) | POST | credential |
| [`/datalinks.js`](#ui-assets-not-documented-individually) | GET | read |
| [`/datasets`](#post-datasets) | POST | write |
| [`/deck/attest`](#decision-deck-post-deckpresent-post-deckattest-post-deckreceipt) | POST | write |
| [`/deck/present`](#decision-deck-post-deckpresent-post-deckattest-post-deckreceipt) | POST | write |
| [`/deck/receipt`](#decision-deck-post-deckpresent-post-deckattest-post-deckreceipt) | POST | read |
| [`/diff`](#get-diff-and-post-patch) | GET | read |
| [`/embed_backfill`](#post-embed_backfill) | POST | write |
| [`/embed_backfill_graph`](#post-embed_backfill_graph) | POST | write |
| [`/embed_refresh`](#post-embed_refresh) | POST | write |
| [`/entity`](#get-entityiri) | GET | read |
| [`/entity/{iri}`](#get-entityiri) | GET | read |
| [`/entity/{iri}/html`](#get-entityiri) | GET | read |
| [`/entity/{iri}/json`](#get-entityiri) | GET | read |
| [`/entity/{iri}/ttl`](#get-entityiri) | GET | read |
| [`/entity_history`](#post-entity_history) | POST | read |
| [`/entity_ref`](#entity-namespaces) | POST | write |
| [`/episode`](#post-episode) | POST | write |
| [`/episode/retract`](#post-episoderetract) | POST | write |
| [`/episodes/complete`](#post-episodescomplete) | POST | write |
| [`/events`](#get-events) | GET | read |
| [`/events/commit`](#post-eventscommit) | POST | write |
| [`/events/graph`](#get-eventsgraph) | GET | read |
| [`/events/graph/commit`](#post-eventsgraphcommit) | POST | write |
| [`/events/stream`](#get-eventsstream-and-get-changesstream) | GET | read |
| [`/explain`](#post-explain) | POST | read |
| [`/export`](#post-export) | POST | read |
| [`/feed/ws`](#get-feedws) | GET | read |
| [`/fluent/current`](#get-fluentcurrent) | GET | read |
| [`/fluent/observations`](#post-fluentobservations) | POST | write |
| [`/fragments`](#get-fragments) | GET | read |
| [`/graph`](#post-graph) | POST | read |
| [`/graph-canvas.js`](#ui-assets-not-documented-individually) | GET | read |
| [`/graph-sets/query`](#routed-graph-set-reads-opt-in) | POST | credential |
| [`/graph/create`](#post-graphcreate) | POST | write |
| [`/graph/freeze`](#post-graphfreeze-and-post-graphthaw) | POST | write |
| [`/graph/label`](#post-graphlabel) | POST | write |
| [`/graph/thaw`](#post-graphfreeze-and-post-graphthaw) | POST | write |
| [`/graph/writer-instance`](#get-graphwriter-instance) | GET | credential |
| [`/graphs`](#get-graphs) | GET | read |
| [`/health`](#get-health) | GET | read |
| [`/hybrid_search`](#post-hybrid_search) | POST | read |
| [`/identity`](#post-identity) | POST | credential |
| [`/impact`](#post-impact) | POST | write |
| [`/import`](#post-import) | POST | write |
| [`/import/promote`](#post-importpromote) | POST | write |
| [`/knot`](#post-knot) | POST | write |
| [`/knot/cancel`](#resumable-snapshot-promotion-and-cancellation) | POST | write |
| [`/knot/promote`](#resumable-snapshot-promotion-and-cancellation) | POST | write |
| [`/knot/stage`](#resumable-snapshot-promotion-and-cancellation) | POST | write |
| [`/knot/status`](#completion-evidence-after-a-lost-response) | POST | credential |
| [`/mapping/apply`](#version-pinned-shape-mappings) | POST | write |
| [`/mapping/decide`](#version-pinned-shape-mappings) | POST | read |
| [`/mapping/propose`](#version-pinned-shape-mappings) | POST | read |
| [`/merge/apply`](#merge-decisions-post-mergedecisions-mergeresolve-mergeapply) | POST | write |
| [`/merge/decisions`](#merge-decisions-post-mergedecisions-mergeresolve-mergeapply) | POST | read |
| [`/merge/resolve`](#merge-decisions-post-mergedecisions-mergeresolve-mergeapply) | POST | read |
| [`/metrics`](#get-metrics) | GET | read |
| [`/mini/hold`](#mini-stores-post-minilist-minirecover-minihold-minipromote) | POST | write |
| [`/mini/list`](#mini-stores-post-minilist-minirecover-minihold-minipromote) | POST | credential |
| [`/mini/promote`](#mini-stores-post-minilist-minirecover-minihold-minipromote) | POST | write |
| [`/mini/recover`](#mini-stores-post-minilist-minirecover-minihold-minipromote) | POST | write |
| [`/namespaces`](#entity-namespaces) | GET, POST | read |
| [`/ontology`](#post-ontology) | POST | write |
| [`/overlay/compose`](#post-overlaycompose) | POST | read |
| [`/overlay/create`](#post-overlaycreate) | POST | write |
| [`/overlay/write`](#post-overlaywrite) | POST | write |
| [`/owner/knot`](#owner-ingest-pilot-opt-in) | POST | write |
| [`/owner/knot/seal`](#owner-ingest-pilot-opt-in) | POST | write |
| [`/owner/knot/status`](#owner-ingest-pilot-opt-in) | POST | credential |
| [`/owner/query`](#owner-ingest-pilot-opt-in) | POST | credential |
| [`/patch`](#get-diff-and-post-patch) | POST | write |
| [`/path/backtest`](#post-pathbacktest) | POST | read |
| [`/path/cone`](#post-pathcone) | POST | read |
| [`/policy/check`](#post-policycheck) | POST | read |
| [`/predicate/cas`](#post-current-and-post-predicatecas) | POST | write |
| [`/preview/{iri}`](#get-previewiri) | GET | read |
| [`/project`](#post-project) | POST | write |
| [`/projections`](#post-projections) | POST | read |
| [`/proposal/accept`](#post-proposalaccept) | POST | write |
| [`/proposal/reject`](#post-proposalreject) | POST | write |
| [`/proposals`](#post-proposals) | POST | read |
| [`/propose`](#post-propose) | POST | write |
| [`/queries`](#post-queries) | POST | write |
| [`/query`](#get-query-and-post-query) | GET, POST | read |
| [`/quipu-components.js`](#ui-assets-not-documented-individually) | GET | read |
| [`/rdf-graph-store`](#getheadputpostdelete-rdf-graph-store) | GET, HEAD, PUT, POST, DELETE | by method |
| [`/reason`](#post-reason) | POST | write |
| [`/reconcile`](#post-reconcile) | POST | read |
| [`/render`](#post-render) | POST | credential |
| [`/replica/ready`](#get-replicaready) | GET | read |
| [`/replicate/challenge`](#post-replicatechallenge) | POST | write |
| [`/replicate/stream`](#post-replicatestream) | POST | write |
| [`/report`](#getpost-report) | GET, POST | read |
| [`/resolve`](#post-resolve) | POST | read |
| [`/retract`](#post-retract) | POST | write |
| [`/retract/source`](#post-retractsource) | POST | write |
| [`/rule_query`](#post-rule_query) | POST | read |
| [`/search`](#post-search) | POST | read |
| [`/search/nodes`](#post-searchnodes) | POST | read |
| [`/search_facts`](#post-search_facts) | POST | read |
| [`/search_nodes`](#post-search_nodes) | POST | read |
| [`/search_query`](#post-search_query) | POST | read |
| [`/set`](#post-set) | POST | write |
| [`/shapes`](#post-shapes) | POST | write |
| [`/share`](#post-share) | POST | read |
| [`/share/asof`](#post-shareasof) | POST | write |
| [`/spotlight`](#post-spotlight) | POST | read |
| [`/stats`](#get-stats) | GET | read |
| [`/subscriptions`](#post-subscriptions) | POST | write |
| [`/transactions`](#get-transactions) | GET | read |
| [`/ui`](#ui-assets-not-documented-individually) | GET | read |
| [`/unified_search`](#post-unified_search) | POST | read |
| [`/unravel`](#post-unravel) | POST | read |
| [`/update`](#post-update) | POST | write |
| [`/update/seal`](#routed-update-status-and-seal) | POST | write |
| [`/update/status`](#routed-update-status-and-seal) | POST | credential |
| [`/validate`](#post-validate) | POST | read |
| [`/vendor/codemirror.css`](#ui-assets-not-documented-individually) | GET | read |
| [`/vendor/codemirror.js`](#ui-assets-not-documented-individually) | GET | read |
| [`/vendor/theme/0.16.0-0f96e5647cad/theme.css`](#ui-assets-not-documented-individually) | GET | read |
| [`/vendor/theme/0.16.0-0f96e5647cad/tokens.css`](#ui-assets-not-documented-individually) | GET | read |
| [`/vendor/three.module.min.js`](#ui-assets-not-documented-individually) | GET | read |
| [`/verdict/verify`](#post-verdictverify) | POST | read |
| [`/verifier/authorized`](#post-verifierauthorized) | POST | read |
| [`/version`](#get-version) | GET | read |
| [`/watermark`](#get-watermark) | GET | read |
| [`/workflow/capabilities`](#get-workflowcapabilities) | GET | read |

### `GET /replica/ready`

On a read-only follower, whether it may serve reads in its primary's place,
for example as a failover router's fallback check. It reads only the
follower's own records and never asks the primary, so it keeps answering
while the primary is down.

- `200` with `ready: true`, `lineage`, `source_tx` and `caught_up_at` when
  the follower was built by `quipu follow`, holds the configured
  `server.replica.expected_store_id`, and its bootstrap reached the primary's
  watermark at least once on its current lineage.
- `503` with `ready: false` and a `reason` otherwise: no expected store
  configured, not an applier-built follower, another lineage, a bootstrap
  still in progress, a follower the applier stopped, or a lineage that ended
  (an epoch change at the source). The last two need a rebuild.
- On a server that is not a replica: `503` with `reason: "not a replica"`.

`lineage` identifies the source store. `source_tx` is the last fully applied
source transaction. `caught_up_at` records the **first** catch-up on this
lineage, so it cannot tell you how far behind the follower is now.
Follower readiness is independent of lag. Scoped relays also check freshness.

#### Scoped relay reads

Set `max_staleness_ms` under `[quipu.server.relay]` to the maximum acceptable
age of a challenge proof. The relay refreshes proofs in the background.
Readiness is local and returns 200 only after signed coverage on the pinned
subscription and a current proof within that limit. A missing limit, an
unknown or expired bound, incomplete bootstrap or a stopped applier returns
503 with a reason. Rebuild a relay whose stored subscription is missing or
differs from the configured source, key or graphs before restarting it.

By default a relay requests `X-Quipu-Shapes: v1` on the stream, and one that
cannot verify shapes never answers as current. For graph-scoped
credentials the source refuses this request unless
the server starts with `QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES=true`. The
default is off. With the switch on, classify each history by its exact
registry name on the source. For example, add this table to an existing
scoped replication profile.

```toml
[quipu.server.scoped_replication.shape_scopes]
board_rules = { graph = "urn:graph:board" }
project_rules = { graph = "urn:graph:project" }
common_rules = "store_wide"
```

The classification covers **all versions**, including closed rows. Use a
new name if ownership changes. Never assign a mixed history to one graph.
The source omits unclassified names and histories outside the requested,
authorized graphs. A board subscription in this example receives only
`board_rules` in full. To include `common_rules` in full, the owner must add
`"store_wide_shapes": ["common_rules"]` to an active `replicate` grant for a
graph in this subscription. This optional array cannot override graph
ownership. Existing grants default to an empty array.

If any unnamed store-wide rule is current, the full `shapes_v1` object has
a `store_wide` field containing the SHA-256 of the ASCII string
`quipu.shapes/store-wide/present`. This single marker reveals existence
without names, counts, contents or edit history. The signed revision binds
the visible history and marker. Compare pins only within the same view.
An edit outside the view sends no shape notification. Requested freshness
proofs still use the global transaction watermark.

**Compatibility and rollback.** Leave the source switch off while upgrading
both ends. Older scoped sources can disclose the entire registry. Older
relays reject the new marker. Review all name bindings and reconnect with a
fresh bootstrap before accepting pins. Existing Rust struct literals need
empty defaults for `ReadGrant.store_wide_shapes` and
`ScopedReplicationConfig.shape_scopes`. To roll back, disable the switch
and restart the source before downgrading either end. A disconnected
shape-aware relay refuses reads with 503 until it verifies fresh coverage.
Revocation stops delivery but cannot recall previously copied history.
Retire old copies according to the owner's retention policy.

To follow a graph-scoped source without that grant, set `request_shapes = false`
under `[quipu.server.relay]`. The relay then omits the header and copies facts
only, both when serving and in a finite run. It never claims shape coverage:
`X-Quipu-Shapes-Revision` is `unknown`, `shapes_revision` on readiness is `null`,
and any read with `X-Quipu-Require-Shapes-Revision` returns 409
`shapes_revision_mismatch`. A follower that requests shapes from this relay gets
no coverage. Reads need signed coverage of every applied fact, otherwise they
return 503 `coverage_unknown`. The setting widens no grant: the source still
refuses every graph outside it.

Upgrade the source before every pinned relay, including relays using
full-store credentials and relays with `request_shapes = false`. A relay that
is not upgraded keeps working with an upgraded source. Only scoped credentials
that request shapes need the grant. To revoke
it, unset the variable, restart the source and verify that a scoped stream
request with `X-Quipu-Shapes: v1` returns 403.
A `[quipu.server.replica]` hot standby fed by
`quipu follow` needs neither the header nor the opt-in. See
[Breaking changes and corrections](breaking-changes.md).

The first complete coverage after connecting and every change carry a
`shapes_v1` frame inside signed coverage. It includes all six columns in load
order, a SHA-256 revision and a signature binding the revision to that
coverage signature. Unchanged coverage can reference the same revision.
Shape-only changes can advance the revision without advancing the fact
cursor. The relay installs history and coverage atomically. A history too
large for one stream frame stops replication. Reconnects require a fresh
full frame. During partial bootstrap or tail catch-up, the source sends no
heartbeat until a complete page establishes a shapes revision covering all
transactions sent so far.

Read the verified `X-Quipu-Shapes-Revision` response header or
`shapes_revision` on successful readiness. To pin a query or keyword search, send
`X-Quipu-Require-Shapes-Revision`. A different revision returns 409
`shapes_revision_mismatch`. Missing or invalid evidence prevents reads
(503 `shapes_revision_unknown` or `bootstrap_incomplete`). A revision
identifies the covered snapshot. Check readiness separately for freshness.

**Retry a pinned query after a relay restart.** Suppose your last successful
`POST /query` used `SELECT * FROM <urn:graph:board> WHERE { ?s ?p ?o }`
and you saved its verified revision as `$PIN`. Signed fact coverage and
shape history can survive a restart. The proof that the local history matches
the revision covering every applied fact belongs to the stream session.

1. Check `request_shapes` under `[quipu.server.relay]`. With `false`, a
   facts-only relay can report `ready: true` with `shapes_revision: null`.
   A pinned query then returns 409 `shapes_revision_mismatch`. Stop here.
   Reconnecting in this mode cannot establish a shape pin.
2. With shapes enabled, a restarted relay with a stored cursor can return
   503 `shapes_revision_unknown` on both `GET /replica/ready` and the query.
   Let the relay reconnect and verify a fresh full `shapes_v1` frame in
   signed coverage. Check `GET /replica/ready` again. Wait for HTTP 200
   with `ready: true` and compare `shapes_revision` with `$PIN`.
3. Only if they match, repeat the same query with the original
   `X-Quipu-Require-Shapes-Revision: $PIN` header. This also catches a
   change between the readiness check and the read. If the revision differs
   or the retry returns 409 `shapes_revision_mismatch`, stop and review the
   change. Never drop or replace the pin to make the retry succeed.

If the source denies the scoped stream (403) or the relay rejects the query
with 403 `outside_replica_scope`, stop and check the requested graph and
shape access with the grant owner. Keep the existing grants intact.

Use `/query` with explicit `FROM`, `FROM NAMED` or the JSON `graph` field.
Only configured data graphs are admitted. Every graph must be in scope,
including nested patterns. Bind variable graphs with `FROM NAMED`.
Send federated reads, non-keyword searches and other unsupported reads to the
primary. An unprovable dataset returns 403 without rows.

A relay accepts only these `/query` request fields: `query`, `graph`, `limit`,
`verbose` and `row_labels`. Any other field returns 400 with `reason` set to
`unsupported_relay_field`, and no rows. This includes `include_kinds` and
`entailment`, which would add graphs outside the configured scope. It also
includes `tx` and `valid_at`, which pin the read to the relay's own
transaction numbering instead of the source's. `fork` and `federated` are
refused the same way.

Besides `/query`, `POST /search` (keyword mode only, see
[Scoped keyword search on a relay](#scoped-keyword-search-on-a-relay)) and
`/replica/ready`, a relay answers `/health`, `/version`, `/metrics` and its
children's `/replicate/stream` and `/replicate/challenge`. Every other read
returns 403 with `reason` set to `outside_replica_scope`, including `/mcp`,
`/watermark`, `/hybrid_search`, `/unified_search` and the other search routes.
A relay's watermark counts its own transactions, so it can't be compared with
the source. Use `X-Quipu-Replica-Source-Tx` instead. Writes return 503 with
`reason` set to `relay`.

Query, keyword search and readiness responses include the signed coverage
watermark in `X-Quipu-Replica-Source-Tx`, its source commit time in
`X-Quipu-Replica-Source-Time` and the proven age bound in
`X-Quipu-Relay-Staleness-Ms`. Unavailable values are `unknown`, including
commit times from older sources. Disconnection or excessive age withdraws
readiness but leaves covered data readable. A stopped or ended lineage
requires a rebuild.

Send `X-Quipu-Min-Source-Tx` with a nonnegative source transaction number
for read-your-writes. The query snapshot must cover it, even if the source
write affected only other graphs. Otherwise the relay returns 409 with
`reason` set to `min_source_tx_not_covered` and the held `source_tx`.
Read the primary on that response. Duplicate or malformed minima return 400.

##### Scoped keyword search on a relay

A relay serves `POST /search` from its local keyword (FTS5) index, and only
for an explicit dataset inside its data subscription. A server that is not a
relay ignores this subsection: its [`POST /search`](#post-search) behavior is
unchanged.

- `mode` must be `"keyword"`, given explicitly. Any other or omitted mode
  (`semantic`, `hybrid`, `auto`) returns 503 with `reason` set to
  `requires_primary` and `fallback` set to `main`, and no results. Retry on
  the primary. The relay never forwards the request or computes embeddings.
- The request may contain only `query`, `mode`, `limit`, `fields`,
  `require_complete`, `verbose`, and exactly one of `graph` or `graphs`. Any
  other field, such as `embedding` or `all_graphs`, returns 403 with `reason`
  set to `outside_replica_scope`.
- `graph` names one subscribed graph; `graphs` is a nonempty list of them.
  Select a subscribed ROOT with its IRI, `urn:quipu:graph:root`. The shorthands
  `ROOT` and `all`, an omitted dataset, both fields together, or any graph
  outside the subscription return 403 with `reason` set to
  `outside_replica_scope`, and no results.
- `X-Quipu-Min-Source-Tx` is checked as for `/query`: 400 for a duplicate or
  malformed value, 409 with `reason` set to `min_source_tx_not_covered` and
  the held `source_tx` when the snapshot does not cover it.
- A missing bootstrap cursor, parallel search enabled, attached stores or an
  unavailable scoped keyword index (disabled, absent or incomplete) return
  503 with `reason` set to `index_unknown`. Set `[quipu.search] parallel = false`
  for relay keyword reads. A
  relay whose lineage stopped returns 503 with `reason` set to `rebuild`.
- Every response, including refusals, carries `X-Quipu-Replica-Source-Tx`,
  `X-Quipu-Replica-Source-Time` and `X-Quipu-Relay-Staleness-Ms`, as for
  `/query`.

Refusals are checked in that order: mode, then fields and scope, then the
minimum source transaction, then the index. A successful response has the
normal keyword shape, including `complete`. See
[Relay serving](../getting-started/configuration.md#relay-serving) for the
configuration.

```json
{"mode":"keyword","query":"clockwork","graphs":["urn:quipu:graph:root","urn:graph:board"],"require_complete":true}
```

### `GET /watermark`

A bounded, read-only metadata endpoint for replication observers. Returns
`{"store_id":"<store lineage>","watermark_tx":123}` using the indexed latest
transaction ID. It does not enumerate facts, advance a cursor or create a
transaction. A shared store ID establishes lineage, not proof that two copies
have identical contents.

Opt-in [read-only followers](../getting-started/configuration.md#read-only-follower-serving)
poll their configured primary every 15 seconds (two-second HTTP timeout). Their
responses carry `X-Quipu-Replica-Lag-Tx`: primary minus follower transaction IDs
from the last fresh observation, or `unknown`. An observation is fresh for 30
seconds; after that, with no newer poll, lag reads `unknown` (-1 in metrics). Metrics
`quipu_replica_lag_transactions` (-1 for unknown) and `quipu_replica_lag_known`
expose the same bounded observation. Failure, stale metadata or mismatched
lineage never means zero lag. Replica writes return 503 naming the primary;
they are not forwarded.
Responses also carry `X-Quipu-Replica-Source-Tx` and
`X-Quipu-Replica-Source-Time` (the last source transaction the follower holds
and when it committed at the source) and `X-Quipu-Replica-Confirmed-Age-S`
(seconds since a primary last confirmed the lag), each `unknown` when it cannot
be established; metrics `quipu_replica_source_tx` and
`quipu_replica_confirmed_age_seconds` use -1. A follower kept current by
`quipu follow` measures lag against the source it follows.

### `GET /health`

For [scoped current reads](#scoped-current-reads), use the fixed response above.

```bash
curl localhost:3030/health
```

The ordinary handler returns HTTP 200 with `{"status": "ok"}` without
accessing the store. A successful probe establishes liveness. Check
[replica readiness](#get-replicaready) before routing reads to a follower
and use `GET /version` for the running build.

With reader processes enabled (`read_processes > 0`), the primary checks every
configured worker first (`src/server/process_pool.rs`). If any worker is gone it
answers 503:

```json
{"status": "degraded", "reason": "read_process_unavailable",
 "read_processes": 2, "read_processes_alive": 1}
```

When all workers are alive, it answers the normal `{"status": "ok"}` with an
`x-quipu-read-processes-alive` header carrying the live count.

### `POST /identity`

Requires an existing session-attestation signature. Returns the principal,
public key ID and session selected from the protected binding, with
`authenticated: true` and `auth_class: "attested_session"`. A bearer or unkeyed
request returns 401. Agent/session declaration headers (`X-Quipu-Agent`,
`X-Quipu-Session`) are declared provenance. They must match the verified binding
only when session keys are required (`[quipu.server.session_keys] required =
true`); with it off, a differing declaration is admitted and the returned
principal is still the binding's. Replay, expired/revoked bindings and wrong keys
refuse.
No private key is returned. Use `sd identity --json` with an enrolled own key;
plain curl without a signed envelope cannot produce the authenticated result.

### `GET /stats`

Store statistics, and the store id that signed writes bind to
([`quipu-write-v2`](../concepts/security-and-access.md#what-a-signed-write-contains)).

```bash
curl localhost:3030/stats
```

This example omits the [write refusal counters](write-refusals.md).

```json
{"facts": 1234, "root_live_triples": 1234, "entities": 56, "predicates": 12,
 "counts_scope": {"graph": "ROOT", "population": "live_assertions",
                  "unit": "distinct_subject_predicate_term_key",
                  "facts_alias_for": "root_live_triples"},
 "store_id": "urn:uuid:...", "counts_as_of_tx": 9876, "counts_stale": false}
```

`root_live_triples` counts distinct visible ROOT triples, deduplicating repeated
assertions and equivalent value encodings by `(subject, predicate, term_key)`.
`facts` is a compatibility alias for that count. Closed/retracted rows and all
named graphs are excluded. Entities and predicates are distinct members of that
same visible triple population. The MCP `quipu_stats` transport uses this route.

Even a cache hit goes through ordinary read admission before checking out a
connection. If all ordinary readers are busy, checkout waits for a reader.
Only an **empty** ordinary pool (for example, `read_pool_size = 0`) sends the
read through the shared writer connection.

Each request reads `store_id` and the current transaction generation from the
store. File copies share the same ID. The response also includes process-local
`write_refusals` counters. Only the aggregate counts are cached.
`counts_as_of_tx` records the generation counted. If it still matches, the
server reuses those counts regardless of age. After a write, it can return
the previous counts with `counts_stale: true` during the five-minute minimum
refresh interval or while another request recomputes them.

The metrics endpoint counts a different unit: physical live ROOT assertion
rows. Repeated assertions count separately there. For one unchanged snapshot,
`root_live_triples <= quipu_root_live_assertion_rows`; equality holds when there
are no repeated/equivalently encoded live assertions. Separate cache generations
and refresh times mean independently collected live responses cannot be used
as an exact same-snapshot inequality check.

### `GET /workflow/capabilities`

Reports whether direct workflow processing is enforced on this server, so a
client can confirm the guard is on before it writes. It exposes processing
capability only, never deployment configuration or keys
(`src/server/base.rs`: `workflow_capabilities`).

```json
{"enabled": true, "signature_version": 2, "revision_required": true,
 "scope": "same-graph", "write_surface": "/update"}
```

`enabled` mirrors the store's governance `enforce_workflows` setting; the other
fields are constants of the current contract. See
[Direct workflow processing](workflow-processing.md).

### `GET /query` and `POST /query`

Execute a SPARQL query. Quipu implements the SPARQL 1.1 Query Protocol GET and
direct-query POST transports, while retaining its JSON POST extension:

```bash
# Standard GET (request target limited to 8 KiB)
curl -G localhost:3030/query \
  -H 'Accept: application/sparql-results+json' \
  --data-urlencode 'query=SELECT ?s WHERE { ?s ?p ?o } LIMIT 5'

# Standard direct-query POST (body limited to 1 MiB)
curl localhost:3030/query -X POST \
  -H 'Content-Type: application/sparql-query' \
  -H 'Accept: text/turtle' \
  --data 'CONSTRUCT { ?s ?p ?o } WHERE { ?s ?p ?o } LIMIT 5'

# Standard form POST (body limited to 1 MiB)
curl localhost:3030/query -X POST \
  -H 'Accept: application/sparql-results+json' \
  --data-urlencode 'query=SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 5'

# Quipu JSON extension
curl -s localhost:3030/query -X POST \
  -H "Content-Type: application/json" \
  -d '{"query": "SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 5"}'
```

`POST /query` accepts three request media types:

- `application/sparql-query`: the body is the query text, UTF-8.
- `application/x-www-form-urlencoded`: the body holds exactly one `query`
  field. Zero or several `query` fields return 400. Other form fields are
  ignored.
- `application/json`: the Quipu extension, with the request fields described
  below.

Any other `Content-Type` returns 415. Every `POST /query` body, whatever its
media type, is limited to 1 MiB (1,048,576 bytes); a larger body returns 413.
A GET request target over 8 KiB returns 414.

The protocol transports (GET, `application/sparql-query` and form POST) also
take the SPARQL Protocol dataset parameters `default-graph-uri` and
`named-graph-uri`. Put them in the request URL's query string, repeated for
several graphs. They are read only from the URL, never from form fields, and
the JSON extension ignores them; select graphs there with `FROM`, `FROM NAMED`
or the `graph` field. Each `default-graph-uri` adds a `FROM` clause and each
`named-graph-uri` adds a `FROM NAMED` clause to the query, so the same dataset
rules apply as for an explicit `FROM`. For example, this local `SELECT` reads
only one named graph as its default graph:

```bash
curl 'localhost:3030/query?default-graph-uri=http%3A%2F%2Fexample.org%2Fg' \
  -X POST -H 'Accept: application/sparql-results+json' \
  --data-urlencode 'query=SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 5'
```

For `SELECT` and `ASK`, request `application/sparql-results+json` or
`application/sparql-results+xml`, `text/csv`, or
`text/tab-separated-values`. CSV and TSV follow the SPARQL 1.1 Results
formats, including term spelling and escaping. For `CONSTRUCT` and `DESCRIBE`, request
`text/turtle` or `application/n-triples`. Without a supported `Accept`, the
protocol transports answer SPARQL JSON or Turtle, and a JSON request gets the
Quipu JSON below. All transports share the configured
query deadline and return HTTP 408 when evaluation exceeds it.

Standard result formats carry `X-Quipu-Truncated: true` when the server row
ceiling (`max_sparql_rows`) removed results, otherwise `false`, and
`X-Quipu-Inference` when type expansion was applied. For lossless typed terms,
request `application/vnd.quipu.rdf-terms.v2+json`; see
[strict RDF terms](rdf-terms-v2.md). `X-Quipu-Require-Substring: v6` requires a
complete [substring index](substring-search.md) for a current local read.

#### JSON query options

The Quipu JSON answer is `{"variables", "rows", "count", "truncated"}` for
`SELECT`, `{"result"}` for `ASK` and `{"triples", "count", "truncated"}` for
`CONSTRUCT` and `DESCRIBE`. It adds `labels`, and inference or entailment detail
when they apply.

Quipu's JSON extension compacts result IRIs to CURIEs by default using prefixes
established by retained shape history. Shape versions are replayed in insertion
order, independent of their names or declared timestamps; the first binding reserves both its
prefix and namespace. Later aliases or conflicting declarations cannot rename
published terms, including after reload, removal, or restart. Aliases introduced
in the same shape version use the shortest prefix, then lexical order. Only
parsed Turtle declarations count, never comments or embedded SPARQL strings.
Unknown namespaces remain full IRIs. Pass `"verbose": true` in a JSON request, or `?verbose=1` on GET, to
return full IRIs. Standards result formats always retain their prescribed RDF
term representation.

Optional fields: `valid_at` (ISO-8601), `tx` (integer), `graph` (a
named-graph IRI or dataset name that scopes the query's *default* graph
without writing a `FROM`/`GRAPH` clause — an unknown IRI yields an empty
default graph, never a silent ROOT fall-through), and `fork` (a fork name
registered by `quipu fork`; unknown or dropped forks are refused loudly;
mutually exclusive with `graph`), `row_labels` (boolean, labels each row's
graph), `entailment` (`"rdfs"`, the only regime) and `execution_profile`
(boolean, adds actual path counts and timings; local Quipu JSON only).

`include_kinds` (array of `dataKind` tokens, e.g. `["archive"]`) widens the
default graph set with every registered graph declaring one of those kinds —
the explicit opt-in for composing cold/frozen graphs into a hot read. Silence
never widens: absent or empty means the scope is unchanged, a `FROM` clause in
the query text still overrides the request-level scope, and `fork` +
`include_kinds` is refused (one scope authority). The response's composed
`labels.kind` then honestly reports every kind that contributed.

With `"federated": true` the whole query text fans out through the federated
provider — the local store plus every `[[quipu.federation.remotes]]` — and the
response adds a per-member `providers` list (each carrying the remote's
operator-declared `label`) and a `complete` flag, with every row
`_provider`-tagged and, for declared remotes, `_trust`/`_freshness`-stamped.
The composed dataset `labels` fold the remotes in as members, and configured
`[quipu.labels]` floors refuse a federated query exactly as a local one — an
undeclared remote fails a configured freshness/trust floor (quipu-fd1). The
`valid_at`, `tx`, `graph` and `row_labels` fields are refused on a federated
query (they only shape the local evaluator's context). See
[Federation](../architecture/federation.md).

### `POST /rule_query`

Returns a typed rule answer (`supported`, `refuted`, `both` or `neither`) for
one claim over current ROOT. The body and the optional `witness_limit` are
described in [Rule answers](../concepts/rule-answers.md#request-and-interfaces).

### `POST /cas`

Use [conditional additions](scoped-writers.md#conditional-additions) to fill an
empty child subject and advance its parent's revision atomically. This JSON
endpoint requires a scoped writer and an explicit owner policy. The request body
may be at most 65,536 bytes.

### `POST /update`

Execute SPARQL 1.1 Update using either `application/sparql-update` or an
`application/x-www-form-urlencoded` body containing exactly one `update`
parameter. The endpoint requires write authentication when a bearer is
configured. Every affected graph passes through Quipu's authority and
governance gates. All graph changes commit atomically.

An update with an open subject and an open predicate, such as
`DELETE WHERE { ?s ?p ?o }`, needs a copy of the whole store. It is refused with
400 when the store holds more than `server.update_full_copy_max_facts` facts
(default 250000, `0` for no limit). Use constant subjects or predicates.

#### Update datasets and routing

The default graph is ROOT. Use `GRAPH <iri>` to target a named graph. To
choose the dataset read by a `DELETE`/`INSERT WHERE`, put `using-graph-uri`
(default) or `using-named-graph-uri` (named) in the URL query string. Repeat
them for multiple graphs. These parameters select inputs to `WHERE`, leaving
the write templates unchanged. The server ignores them in form fields and
rejects the query-only URL parameters `default-graph-uri` and `named-graph-uri`
with 400.

The server inserts `USING` or `USING NAMED` clauses before the last
case-insensitive occurrence of `WHERE` in the text. With protocol dataset
parameters, a missing `WHERE` or a standalone word `USING` or `WITH` anywhere
in the text returns 400. This check includes comments and string literals.

With a graph-set router installed (`[quipu.graph_sets]`), the server must
identify a fixed set of graphs before evaluation. Open-ended access such as
`GRAPH ?g`, `USING` (including protocol dataset parameters), `WITH` or graph
management returns 409 even if no routed graph is named. For a fixed set,
the ordinary writer handles requests with no routed graphs. Otherwise all
reads and writes must belong to one routed owner. Mixing owners or combining
a routed graph with ROOT or a legacy graph returns 409.

#### Update receipts

For example, insert a triple into ROOT.

```bash
curl localhost:3030/update -X POST \
  -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/sparql-update' \
  --data 'INSERT DATA { <http://example/s> <http://example/p> "value" }'
```

If the triple was absent, a successful insert returns `200` with a receipt
like this one.

```json
{"tx": 4182, "asserted": 1, "retracted": 0,
 "graphs": [{"graph": null, "tx": 4182, "asserted": 1, "retracted": 0}]}
```

`asserted` and `retracted` count net changes across the request. Each changed
graph has its own transaction ID in `graphs`, with ROOT represented by
`null`. The top-level `tx` is the last of those IDs. If the triple already
exists, the receipt is `{"tx":null,"asserted":0,"retracted":0,"graphs":[]}`.
A conditional update whose `WHERE` matched nothing has the same receipt as
one that matched but left the data unchanged.

A routed receipt also identifies the owner with `owner.store_id` and
`owner.log_epoch`. Its `owner.local_tx` equals `tx`, which is local to that
owner. After a commit, `owner.cut` captures a graph-set head for
[routed reads](#routed-graph-set-reads-opt-in). Capture can observe later
writes. If it fails, the receipt includes `cut: null` and `cut_unavailable`.
The commit still stands.

Attribute a write with the optional `actor` and `source` query parameters (or
form fields beside `update=`), each at most once, 1–256 characters, no control
characters: `POST /update?actor=agent:wu&source=seeds:claim`. They are recorded
on the transaction as declared, like `/knot`'s fields; the verified caller is
recorded separately as its `authenticated` principal. Without `actor` the
transaction's actor is unknown (`null`); `source` defaults to `sparql-update`.

#### Durable write IDs on routed updates

Before opting in, read `GET /version`'s `routed_update_completion` object.
It names the `/update` operation, `request_contract`, `status_contract`,
`status` and `seal` paths, and `enabled` (true only with an installed graph-set
router). A missing object or `enabled: false` is not write admission. The
general `/knot` v2 advertisement alone does not establish `/update` support.
Clients must separately verify their configured composed-read credential and
graph selection; this capability object grants no authority.

For a single routed owner, use a named, stable authenticated credential
and send each of these headers exactly once. Generate a fresh ID of 64
lowercase hexadecimal characters for each new intent.

```http
X-Quipu-Completion-Contract: quipu.knot-completion/v2
X-Quipu-Write-Id: <write-id>
```

An ID alone is ignored on `/update`, so the write can run without durable
admission. An unsupported or repeated contract, a contract without exactly
one ID, or a durable request to the ordinary writer returns 400.

The owner binds the ID to the principal, credential ID, authentication class
and SHA-256 of a JSON object containing `update` and, if supplied, the
normalized `write_membership` set. The server starts with the UTF-8 update
text or the decoded form value, applies URL dataset clauses, then prefixes
`BASE <http://HOST/update>` and a newline. `HOST` is the request's `Host`
including any port, defaulting to `localhost`. The resulting text is the
value of `update` in the binding. Preserve whitespace and the original Host.

Scoped writers must pass graph authorization for the full referenced reach and
declared mutation membership before an ID consumes ledger capacity. Authorization
is checked again when the effect executes. An unauthorized request reserves no ID.

The ID is admitted in the owner's file before the effect, in its own
`update_attempts` ledger (existing `/knot` attempts are untouched). The commit
witness is recorded inside the update's own multi-graph commit, so data,
provenance and witness commit or roll back together. The complete receipt is
recorded after the effect. Sending the same ID again never re-runs the update:

| Retry finds | Response |
| --- | --- |
| `finished` with a receipt | `200` with the original receipt |
| `committed` (receipt never recorded) | `200` with the status, carrying `commit.tx_id` |
| `admitted`, `stopped` or `sealed` | `409` with the status |

On the same owner, reusing an ID with a different binding returns `409`
(`write ID already used`) without disclosing the original receipt. At 65,536
admissions per owner file a new ID is refused before any effect. Existing
IDs still answer.

#### Routed update status and seal

Send the following JSON shape to `POST /update/status` or `POST /update/seal`
with the original credential and Host. Use the original update text, decoding
a form value first. Include the same `write_membership` set if declared.
Omit the server-added `BASE` and the request contract. Both routes rebuild
the prefix for `/update` and reject unknown JSON fields. Neither reconstructs
URL dataset clauses. The router refuses such updates before admission.

```json
{"write_id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
 "update": "INSERT DATA { GRAPH <https://example.test/project/p> { <urn:i> <urn:p> 1 } }"}
```

Status only reads evidence. Its response carries `contract` set to
`quipu.update-completion/v1`, `write_id` and `state`. A known binding adds
`store_id` and `log_epoch`, plus `commit.tx_id` and `receipt` when recorded.
A finished no-op can have a receipt without a commit witness. A missing or
mismatched binding or an update that does not resolve to a routed owner
returns `unknown` without store or epoch. This gives no proof of non-execution.

Seal changes only a matching `admitted` attempt to `sealed` and returns its
status. Once confirmed, a late worker cannot commit that attempt and the
caller may retry the intent with a **new** ID. If the commit wins the race,
the attempt is already terminal, or the binding is absent, seal returns an
error. After an error or lost seal response, check status before deciding
what to do. An `unknown` response never authorizes a retry.

#### Declaring write membership

With a routed write ID, a form-encoded request may also carry a
`write_membership` field: a JSON array
of distinct absolute graph IRIs (1–128 members, at most 2048 bytes per IRI;
order is irrelevant, the set is what binds). A declaration without a write ID
is refused.
The declaration only narrows the authenticated bearer's existing authority.
The server checks parsed write templates and evaluated mutation graphs against
it before committing, and checks the declared members through the owner catalog
and existing bearer scope. Authorization covers the declaration and every
referenced graph, including WHERE reads:
scoped bearers still need an Update grant for each dependency graph even when
the declaration excludes it from mutation. The declaration is part of the
admission context digest; changing it cannot reuse a consumed ID. Status and
seal JSON must carry the same `write_membership` array.

The receipt then adds `owner.write_authorized` (the bound declaration),
`owner.dependency_cut` and `owner.dependency_cut_phase: "post_commit"`.
`owner.write_mutated` echoes the existing `graphs[]` committed mutation deltas, possibly empty on a
no-op, and forms a subset of the authorized membership. The dependency cut covers
the referenced reach, including WHERE reads; it is a post-commit observation,
never a precondition snapshot or write authorization. An unavailable capture
is null; a client requiring complete custody must preserve indeterminacy.
Requests without a declaration keep the existing receipt and binding behavior.

### `GET /diff` and `POST /patch`

Change-sets in the store-wide `quipu-changeset` v1 format: parent-bound SPARQL
Update (ground `DELETE DATA`, then ground `INSERT DATA`) under a `# key: value`
comment header naming `base-tx`, `target-tx`, `store-id`, `valid-time`,
`source`, `shapes-hash` and a `digest` over the statements. Share deltas
(`delta.ru`) use the same format. The spec is
[`docs/design/changeset-format.md`](https://github.com/intigraph/quipu/blob/main/docs/design/changeset-format.md).

`GET /diff?from=<side>&to=<side>` returns the change-set that turns `from` into
`to`. A side is `tx:N` (ROOT as of transaction N), `main` (ROOT now) or
`fork:<name>` (a fork now, rendered as a change to ROOT). Add
`graph=<iri>` to diff a registered named graph instead of ROOT (not with a
fork side). Send `Accept: application/rdf-patch` for the
[RDF Patch](https://afs.github.io/rdf-patch/) form; the default is
`application/sparql-update`. Blank nodes are refused: skolemize first. A
side holding more statements than `server.update_full_copy_max_facts` (default
250000, the same ceiling `/update` uses for a whole-store copy) is refused with
`422`. The JSON response includes `error` set to `diff_too_large`, `side`,
`statements`, `limit` and `message`. The ceiling applies to each side's
population before comparison. Even adjacent transactions can exceed it.
Use `graph=` to scope both sides to a smaller registered graph.

```bash
curl 'localhost:3030/diff?from=tx:4180&to=main' -H 'Authorization: Bearer <token>'
```

The `store-id`, `shapes-hash` and `digest` values below are abbreviated for
illustration; real headers carry the full values.

```sparql
# quipu-changeset: v1
# base-tx: 4180
# target-tx: 4182
# store-id: 0b6f…
# source: diff:tx:4180..main
# shapes-hash: 6f1c…
# digest: sha256:9a0e…
DELETE DATA {
  <http://ex/s> <http://ex/status> "open" .
};
INSERT DATA {
  <http://ex/s> <http://ex/status> "closed" .
};
```

`POST /patch` applies a change-set sent as `application/sparql-update` or
`application/rdf-patch`. It is a write: it needs write authentication and
passes the same authority, placement, policy, OWL and reject-mode SHACL gates
as `/update`. A refusal writes nothing. The touched statements are compared
with the store first:

| Store state | Response |
|---|---|
| Post-state already holds (deletes absent, inserts present) | `200`, `"already_applied": true`, `tx` null, nothing written |
| Pre-state holds (deletes present, inserts absent) | `200`, `"applied": true` with the `/update` report (`tx`, `asserted`, `retracted`, `graphs`) |
| Anything else | `409`, `already_deleted` and `already_inserted` list the statements already in their post-state; nothing written |

Retrying a patch whose response was lost is therefore safe. The header's
`valid-time` becomes the inserted statements' `valid_from` (default: now).
It must be an RFC 3339 timestamp, otherwise the patch is refused with `400`
before anything is written. Transaction time is always the server's. `source` is recorded as the
transaction source unless a `source` query parameter overrides it; `actor`
and `source` parameters work as on `/update`. A declared `digest` that does
not match the statements is refused. `shapes_hash_matches` reports whether
the sender's `shapes-hash` equals the server's current one, and is `null` when
the change-set carries no `shapes-hash` header. It is advisory: the server
always validates applied statements against its own shapes. An
already-applied patch writes nothing, so it is not revalidated.

```bash
curl 'localhost:3030/diff?from=tx:4180&to=main' \
  -H 'Authorization: Bearer <token>' > change.ru
curl localhost:3030/patch -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/sparql-update' --data-binary @change.ru
# {"applied":true,"already_applied":false,"digest":"sha256:9a0e…",
#  "tx":5120,"asserted":1,"retracted":1,"graphs":[…],"shapes_hash_matches":true}
```

### `POST /knot`

Assert facts from Turtle data.

Every HTTP 4xx from `/knot` includes a bounded, machine-readable `reason_code`
and the server's `request_id`. A correlated `knot_refused` log event records
the same reason and HTTP status, never the Turtle, credentials or error text.
Typed errors use codes such as `invalid_value`, `validation_failed`,
`policy_denied` and `revision_conflict`; authentication, extraction and other
HTTP refusals use a finite status-based code such as `authentication_required`,
`bad_request` or `unsupported_media_type`. Existing JSON error fields are
preserved up to 64 KiB; larger diagnostics are replaced with a bounded error
and `diagnostic_truncated: true`. Status and retry headers remain unchanged.
These diagnostics do not authorize retry or prove that no earlier step wrote.

```bash
curl -s localhost:3030/knot -X POST \
  -H "Content-Type: application/json" \
  -d '{"turtle": "@prefix ex: <http://example.org/> . ex:alice a ex:Person ."}'
```

Optional fields: `shapes` (SHACL Turtle), `timestamp`, `valid_from`, `actor`,
`source`, `replace_snapshot` + `snapshot` (diffed replacement of a producer's
prior facts under a stable key), and `graph` (a named-graph IRI that must
already be registered committed-class via `POST /graph/create`; unknown IRIs
error, overlay-class targets are refused, omitted means ROOT), and
`blank_node_scope` (an explicit blank-node document identity: distinct IDs
separate repeated identical input, and the same ID shares blank nodes across
graphs only for byte-identical input; by default the document bytes and the
destination graph define the scope).

`timestamp` is **transaction** time (when this store came to believe the facts,
queried with `tx`/`as_of_tx`); `valid_from` is **valid** time (when they became
true of the world, queried with `valid_at`). Omitting `valid_from` reuses
`timestamp` for both, which is the historical behaviour. `valid_from` is RFC
3339 and is normalised to `YYYY-MM-DDTHH:MM:SSZ` — valid-time is compared as
text, so an un-normalised offset sorts wrongly rather than merely looking
untidy. A malformed value is refused before anything is written.

```bash
# a commit authored in March, ingested tonight
curl -s localhost:3030/knot -X POST \
  -H "Content-Type: application/json" \
  -d '{"turtle": "@prefix ex: <http://example.org/> . ex:c1 a ex:Commit .",
       "valid_from": "2026-03-04T09:15:00+01:00"}'
```

Response (abridged): `{"tx_id": 1, "count": 1, "conforms": true,
"valid_from": "2026-03-04T08:15:00Z", …}` — the Turtle holds one triple, so
`count` is 1. The full response also carries the `source`, `snapshot` and
`replaced` fields. The echoed `valid_from` is the normalised key the facts
were actually stored under.

#### Completion evidence after a lost response

For an ordinary `/knot` request, persist a fresh random 64-character lowercase
hex ID alongside the exact request object **before sending it**, then send that
ID in `X-Quipu-Write-Id`. The server records completion independently of the HTTP
future. A client timeout or disconnect does not stop a blocking write.

Inspect it with `POST /knot/status`:

```json
{"write_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","request":{"turtle":"<urn:example:item> <urn:example:label> \"example\" ."}}
```

Use the same authenticated principal and credential as the original request.
The lookup binds the ID to the original JSON object, not to a caller-supplied
claim about its outcome. A missing or different credential or request cannot
read another receipt. With configured bearer authentication, status lookup
requires that credential even though it is a read and works on a read-only
server. Scoped-current read profiles retain their existing unsupported-route
refusal; this endpoint does not bypass that profile.

Every successful status lookup declares `"contract":"quipu.knot-completion/v1"`.
The same contract appears in `/version` under `write_contracts`.

| State | Evidence and permitted next step |
| --- | --- |
| `queued`, `running` | The worker can still commit. Retain custody; do not resend. |
| `not_started` | A retained record proves the uncalled worker was dropped. It cannot later start. |
| `finished` | All synchronous work, including deferred embedding, ended. `receipt` retains bounded native transaction fields. Verify the exact effect before resolving custody. |
| `stopped` | The worker ended with an error or panic. This does **not** prove rollback: an error can follow a commit. Read back the effect before resolving custody. |
| `unknown` | No usable proof. Retain custody; do not resend. |

Only explicit `not_started` evidence, or `finished`/`stopped` followed by complete
readback proving non-application of the pending effect, permits a **new** write
with a new ID. An exact matching effect is verified without another write.
Partial, truncated, conflicting or unreadable effects remain indeterminate.
Missing/malformed contract fields, HTTP errors, and expired or disabled request
timeouts supply no completion proof.

Receipts are process-local, capped at 512 entries and one hour from registration.
The oldest entry may be evicted under load, including an in-flight entry;
its eventual completion cannot recreate the receipt. Evicted, expired,
never-seen, restarted-server and foreign-owner lookups all return `unknown`,
never `not_started`. Losing a receipt can therefore require operator recovery.
This is not durable idempotency: never replay a `/knot` request to poll it, or
reuse a write ID. A still-retained duplicate ID is refused before dispatch.
Callers omitting the header retain the ordinary write interface and have no
per-write completion proof. No maximum write lifetime is promised.

#### Durable completion evidence (v2)

New callers may opt in to durable admission by sending both
`X-Quipu-Write-Id` and
`X-Quipu-Completion-Contract: quipu.knot-completion/v2`. This requires a named,
stable authenticated credential; a declared agent header or a shared bearer
without a credential identity is insufficient. Keep the original request and ID
before sending. The server consumes the ID before dispatch and records its
commit witness in the same transaction as the ordinary governed write. Ordinary
SHACL, policy, ownership and writer-scope gates still apply.

Status uses the existing read-only route with an explicit contract:

```json
{"contract": "quipu.knot-completion/v2", "write_id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "request": {"turtle": "<urn:example:item> <urn:example:label> \"example\" ."}}
```

Use the same principal, credential, authentication class and original JSON
object. The result binds the current store identity and log epoch; foreign
bindings or absent evidence remain UNKNOWN. Status reads never admit, seal or
replay a write. Malformed or unreadable evidence is an error, not an empty result.

| State | Meaning |
| --- | --- |
| `admitted` | The ID is consumed; there is no completed-effect proof. Retain custody. |
| `committed` | `commit.tx_id` was recorded atomically with the native effect. Worker or deferred work may remain. Do not replay. |
| `finished` | All synchronous and deferred work ended; validate the bounded native `receipt` and exact effect. |
| `stopped` | The worker ended in error; an optional `commit` witness survives. This is not rollback proof. |
| `sealed` | An explicitly authorized native operation fenced this attempt at its commit boundary. Do not automatically resend. |
| `unknown` | There is no usable evidence for this binding. Do not resend. |

A successful native commit and worker completion are separate durable facts.
A crash between them must preserve `committed` rather than manufacture
`finished`. An admitted attempt with no commit witness is not evidence that a
worker can never start. A seal does not erase a committed effect, and there is
no `/knot/seal` route. The [routed update seal](#routed-update-status-and-seal)
only applies to the separate `/update` ledger.

The ledger retains at most 65,536 admissions per store and refuses new admission
at capacity; it does not evict unresolved attempts or automatically forget old
IDs. Retention changes require a separate governed policy. A consumed v2 ID is
also refused if submitted through the legacy v1 write interface. Existing v1
requests are not retroactively assigned durable evidence. Restarting the server
or installing this capability cannot resolve an old UNKNOWN write by itself.

The contract is advertised alongside v1 in `/version`. Consumer adoption and
installed qualification remain separate from source availability. It provides
completion evidence and a no-replay fence, not automatic idempotent retries.

### Resumable snapshot promotion and cancellation

`POST /knot/stage` stores inert, content-addressed parts. Transport parts are
limited to 512 KiB; the assembled upload is limited to 128 MiB and 512 parts.
Those are byte limits, **not a bound on promotion memory**. Promotion still
validates and replaces the complete producer snapshot atomically.

Start or poll with `POST /knot/promote` and `{"upload_id":"sha256:..."}`.
A pending response includes `"pending":true`, `"lease_seconds":30` and
`"state":"running"`, or `"state":"cancellation_requested"` once a cancel has
been accepted but the worker has not yet exited.
Poll regularly (for example once per second) using the same authenticated
identity. Each live poll renews the lease. Bound the heartbeat request timeout
and retry sequence below the lease (for example a five-second timeout with
three attempts). A 30-second request timeout can itself exhaust this lease;
a network partition can therefore cancel a still-running client. If the producer stops polling, its
lease expires and the worker cooperatively cancels before committing the
snapshot. A late poll cannot revive an expired lease. Only one promotion per
store is admitted at a time; another upload receives an admission refusal.

For an explicit stop, send the same upload ID to `POST /knot/cancel`, using the
identity that started promotion. Caller-declared `actor` is not authority.
`"cancellation_requested":true` acknowledges the request, **not worker exit**.
Poll `/knot/promote` until `{"pending":false,"state":"cancelled","cancelled":true}`
confirms the worker has exited without committing its snapshot replacement.
The previous snapshot and other producers' facts remain active. Durable policy
and refusal audit records are preserved; validation advisories from the aborted
payload are discarded. Inert staged
bytes and dictionary terms can remain until their normal cleanup; cancellation
is not deletion of staging or an undo of an earlier successful promotion.

Cancellation competes with a single final commit claim. If commit wins,
`/knot/cancel` reports `"cancellation_requested":false` and `"state":"committing"`
or `"complete"`; the client must read the final promotion result. Once committed,
deferred embedding may still be finishing and cannot be undone by cancellation.
Checks run between upload parts, RDF rows, retraction comparisons and staged
fact writes, and before commit. This is cooperative cancellation, not a promise
that every validation or individual SQLite statement can be interrupted within
30 seconds. Measure stop latency and peak memory for the intended workload
before admitting a larger publication; raising memory limits is not a substitute.

Terminal receipts are retained for an hour in a process-local cache of at
most 512 receipts.
Cancelled jobs stay terminal while their receipt is retained; polling does not
restart them. To deliberately resume after confirmed terminal cancellation, the
same identity can send `{"upload_id":"sha256:...","retry_cancelled":true}` to
`/knot/promote`. This flag cannot restart a still-running worker, a failed job
with an indeterminate commit, or a completed job. A fresh server process does
not retain these receipts. After a
restart or an indeterminate response, verify snapshot contents before starting
another promotion. Staging remains content-addressed and independently
expires: the stage response reports `expires_in_seconds` (3600), after which
an inert staged upload is no longer promotable.

### `POST /cord`

List current entities. Send `{}` to list up to 100 distinct subjects without a
filter. The limit applies to subjects, and `count` is the number returned.

```bash
curl -s localhost:3030/cord -X POST \
  -H "Content-Type: application/json" \
  -d '{"type": "http://example.org/Person", "limit": 50}'
```

Optional `type` (class IRI) or `predicate` (IRI) filters the entities; when
both are given, `type` wins. `limit` defaults to 100. The response is
`{"entities": [{"iri", "facts": [{"predicate", "value"}, ...]}, ...], "count"}`
over current facts. `/cord` takes no time parameter; use `/unravel` to read as
of a transaction or valid time.

### `POST /unravel`

Time-travel query.

```bash
curl -s localhost:3030/unravel -X POST \
  -H "Content-Type: application/json" \
  -d '{"tx": 5}'
```

Optional `tx` (transaction ID) and `valid_at` (timestamp) select the point in
time. The response is `{"facts": [{"entity", "predicate", "value",
"valid_from", "valid_to", "tx"}, ...], "count"}`.

### `POST /episode`

Ingest an episode. The curl examples below show request bodies and omit
credentials. Follow [Authentication](#authentication) for your server profile.
For example, in the legacy bearer profile add
`-H "Authorization: Bearer $QUIPU_AUTH_TOKEN"` to writes. This includes
`/shapes` even for `list`, `/retract/source` even for preview, and `/reason`.
Protected reads also require authentication.

With `[quipu.graph_sets] episodes = true`, an exact routed `graph` selects its
enrolled owner for resolution, provenance and commit. Resolution sees all
graphs in that file. The transaction ID is local to that owner. The server
refuses signed routed episodes, missing or mismatched ROOT shape registries
and owner errors without retrying on legacy. Loaded shapes must match ROOT's
admission snapshot by name and Turtle bytes. Validation uses facts in the
destination graph only. A reference requiring legacy ROOT facts may therefore
fail validation. Omitted and unrouted graphs keep the ordinary behavior.

Ordinary episode SHACL validation resolves referenced nodes' types from ROOT and the
episode's destination `graph`, matching `/knot`. A node used only as an edge
endpoint can satisfy `sh:class` from those stored types without appearing in
`nodes` or receiving new `prov:wasGeneratedBy` provenance. Types in unrelated
graphs do not satisfy the constraint. This applies to inline shapes and loaded
reject or emit shapes; omitting `graph` keeps ROOT validation.

```bash
curl -s localhost:3030/episode -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "name": "deploy-v2",
    "nodes": [{"name": "myapp", "type": "WebApplication"}],
    "edges": [{"source": "myapp", "target": "kotare", "relation": "runs_on"}]
  }'
```

A bare node `type` such as `WebApplication` names a class under the store's
`base_ns`. To name a class in the public Quechua vocabulary instead, prefix it:
`"type": "quechua:WorkItem"` asserts
`<https://scbrown.github.io/quechua/ns#WorkItem>`. The prefix changes only the
class. `quechua:` is the only abbreviated class prefix. When loaded shapes
define a nonempty vocabulary, every class must belong to it. An empty
vocabulary skips this check. Other validation still applies.

Check `write_contracts` in `GET /version` before using either option below.

- `quipu.episode-addresses/v1` supports an absolute HTTP(S) or URN subject
  in a node's `iri` and an independent absolute class IRI in `type`. Use the
  node's `name` in edges. Without `iri`, the store derives the subject from
  `base_ns` and the name.
- `quipu.episode-strict-new/v1` supports `"strict_new_entities": true` on
  this request. Authenticate the principal and set `graph` to an existing
  local writable committed named graph. The server can refuse a near-duplicate new entity with HTTP 400. Reusing an existing IRI
  is allowed. This option grants no write access.

Set `"replace_snapshot": true` for producers whose payload is the complete
current state of an inventory. Facts previously asserted by the same episode
name but absent from the new payload are retracted atomically with the new
assertions. The default is `false`, preserving additive knowledge-ingestion
semantics. Reusing a stable episode name is required for replacement.

Other optional fields are `episode_body` (description text), `group_id`, `source`,
`shapes` (inline SHACL Turtle) and `graph` (default ROOT).

#### `outcome`: what the ingest DID — branch on this, never on `count`

The server checks the activity's current content hash in the destination
graph. After a lost response, retry the same name and payload in the same
graph. If the hash still matches, the retry returns `unchanged`. A matching
activity in ROOT does not deduplicate a write into another graph. Retracting
the activity permits recreation. If another writer has updated the episode,
replaying the old payload can update it again.

The response says which of three things happened:

| `outcome` | Meaning | `count` | `tx_id` |
|---|---|---|---|
| `created` | The episode did not exist; its facts were written. | > 0 | > 0 |
| `updated` | It existed with DIFFERENT content; stale activity facts were retracted and the new content written. | > 0 | > 0 |
| `unchanged` | It already existed with identical content. Nothing was written and nothing needed to be. **This is success.** | 0 | 0 |

**Why this field exists.** Before it, the idempotent no-op returned `count: 0,
tx_id: 0` — byte-for-byte what a write that achieved nothing returns — while the
documented success check for callers of this API was "HTTP 200 with `count > 0`".
So a successful retry reported as a failure. The natural recovery from "my
episode did not land" is to re-post it under a different name or with re-worded
nodes, and *that* mints duplicate entities. The safe mechanism was steering
callers into the unsafe action.

So the success check is:

```bash
# Check the JSON response saved in response.json
jq -e '.outcome == "created" or .outcome == "updated" or .outcome == "unchanged"' response.json
```

`count > 0` remains a useful *"did this call write anything"* question. It was
never a *"did the write land"* question, and only looked like one because the
first post and the only post were usually the same post.

Two things it does **not** promise, both still on the caller:

- **The activity IRI matters.** Changing the name can mint a new activity.
  Names that sanitize to the same local part address the same activity.
- **A `200` still is not proof of retrievability.** A node filed under a type
  nobody queries is `created` and unreachable. Ask it back the way a reader
  would.

#### Work-item context without duplicate entities

An episode may carry one `aegis:aboutWorkItem` edge from its generated activity
(`episode_` plus the sanitized episode name) to an existing WorkItem IRI. This
claims the episode's context, not that the work is implemented or complete.
Knowledge remains reachable by joining `prov:wasGeneratedBy` to that activity.
Do not copy the WorkItem into the knowledge graph merely to create a reference.

The shipped `AboutWorkItemShape` constrains the reference to one IRI. The
producer must first verify the target's direct WorkItem type in its authoritative
records graph, behind a passing control, and read the edge back after writing.
SHACL does not prove a target's type in a graph outside its validation dataset.
The property has no global domain or range, so linking cannot manufacture the
type assertion used by that verification. Historical episodes may omit it.

Select both graphs explicitly when retrieving bead-related knowledge. For
example, with `ex:` bound to the deployment vocabulary, join the records graph's
`ex:WorkItem` to the knowledge graph's activity and generated entities:

```sparql
PREFIX ex: <https://example.org/vocab/>
PREFIX prov: <http://www.w3.org/ns/prov#>
SELECT DISTINCT ?knowledge WHERE {
  GRAPH <urn:example:records> {
    <https://example.org/vocab/task-123> a ?type .
    FILTER(?type = ex:WorkItem)
  }
  GRAPH <urn:example:knowledge> {
    ?episode ex:aboutWorkItem <https://example.org/vocab/task-123> .
    ?knowledge prov:wasGeneratedBy ?episode .
  }
}
```

The producer chooses the primary task explicitly; do not guess it from every
identifier mentioned in free text. Direct `/episode` calls do not parse task
markers automatically. This relationship does not repair historical omissions
or establish that a tracker backlog has drained.

#### Edge `relation`: which vocabularies `/episode` can write

`/episode` represents the caller's predicate faithfully or refuses it with
an explanation of which path to use. It never silently rewrites a predicate.

| `relation` | Emitted |
|---|---|
| `runs_on` | `aegis:runs_on` — the domain vocabulary, unchanged |
| `owl:sameAs`, `rdfs:seeAlso`, `rdf:*`, `skos:*`, `prov:*`, `quipu:*`, `xsd:*`, `sh:*` | verbatim, in that namespace |
| `<http://example.org/p>` | verbatim (full IRI in angle brackets) |
| `foo:bar` (undeclared prefix) | **400**, naming `/set` and the angle-bracket form |
| `runs on` (would not round-trip sanitization) | **400** — spaces are not accepted in a bare relation |

The declared prefix set is `KNOWN_PREFIXES` in `src/episode/edge_predicate.rs`, kept
in lockstep with the `@prefix` block `episode_to_turtle` emits in
`src/episode/mod.rs`. The namespace IRIs come from `src/namespace.rs`.
The generated `aegis:` binding for bare relations uses the store's `base_ns`.

#### Asserting an alias — entity dedup with `owl:sameAs`

`owl:sameAs` is this graph's alias convention, and `/episode`'s `resolution_hints`
exist to tell you at ingest time that you are about to split an entity. Acting on that
hint means asserting an edge after confirming that both identifiers refer to
the same entity. If both nodes already exist under the store's base namespace,
use `"nodes": []` and name them only in `edges` to avoid adding node provenance.
If you intend to assert the nodes too, supply a nonempty `type` for each.
One untyped node causes the server to refuse the whole episode.

This example assumes both names denote web applications and the store
admits `WebApplication` and the alias edge.

```bash
curl -s localhost:3030/episode -X POST -H "Content-Type: application/json" \
  -d '{"name": "alias-fix", "source": "agent:example",
       "nodes": [{"name": "myapp", "type": "WebApplication"},
                 {"name": "myapp-v2", "type": "WebApplication"}],
       "edges": [{"source": "myapp", "target": "myapp-v2",
                  "relation": "owl:sameAs"}]}'
```

On an episode, `source` is recorded as the transaction's actor; the transaction's
`source` is always `episode:<name>`.

Two rules that are not obvious from the 200:

- **Check the subject IRI first.** Without an explicit `iri`, ordinary names
  are appended to `base_ns` after replacing characters outside ASCII letters,
  digits, `-`, `_` and `.` with `_`. Valid relative paths such as `apps/myapp`
  retain their slashes. Use the stored local name even if the display label
  differs. A new spelling can create another subject.
- **`count > 0` proves the write landed, not that a reader can find it.** Follow every
  alias write with the query a reader would actually run:

  ```bash
  curl -s localhost:3030/query -X POST -H "Content-Type: application/json" \
    -d '{"query":"PREFIX ex: <http://example.org/> SELECT ?o WHERE { ex:myapp <http://www.w3.org/2002/07/owl#sameAs> ?o }"}'
  ```

  With `base_ns = http://example.org/` and ROOT, expect `http://example.org/myapp-v2`.
  Adjust the prefix and dataset for your store. A
  `0` here on a `200` write can mean the fact is present under a different IRI
  (another base namespace, graph or name). Pair it with a control (query a predicate
  you know is populated) before believing an empty result; a zero alone cannot
  diagnose which.

Historical note, since the answer is not guessable from the data: the alias pairs
predating this fix were written through **`/knot`** (Turtle). Their transaction
`source` strings are free text — e.g. `"schema-gate ruling 2026-07-20"`. Some are
stamped `actor: null, source: null`: `/knot` called with neither, which at the time
landed a structural identity fact with no audit trail.

Today `/episode` always stamps `episode:<name>`. `/knot`, `/set` and `/retract`
accept a caller-supplied `source`; without one they derive `<endpoint>:<actor>`
(for example `set:agent-wu`), or `<endpoint>:anonymous` when no actor is given
(`src/store/source_tag.rs`). Pass `actor` and `source`.

### `POST /current` and `POST /predicate/cas`

Both require a dedicated [predicate grant](scoped-writers.md#conditional-writes-to-one-root-predicate).
The grant selects where to check explicit subject types (`class_graph`,
default ROOT). The value and its transaction always come from ROOT.
Send the subject and predicate IRIs to `POST /current`.

```json
{"subject":"https://example.org/lease/1","predicate":"https://quipu.dev/ontology/expiresAt"}
```

The response is JSON `null` for absence or an object such as
`{"value":"2030-01-01T00:00:00Z","fact_tx":42}`. Send that transaction
number to `POST /predicate/cas` to replace the literal conditionally.

```json
{
  "subject": "https://example.org/lease/1",
  "predicate": "https://quipu.dev/ontology/expiresAt",
  "expected": 42,
  "value": "2031-01-01T00:00:00Z"
}
```

Use `"expected":"absent"` to create only if missing. A JSON string supplies
the lexical form of the configured datatype. Send `"value":null` to clear.
Success returns `{"fact_tx":43}` with the resulting assertion transaction,
or `{"fact_tx":null}` after clearing. An unchanged value keeps its transaction.
A stale transaction, failed absence check or multiple active assertions
returns HTTP 409. Read again before deciding whether to retry. A predicate,
class or stored datatype outside the grant returns HTTP 403.

### `POST /set`

Atomic single-call supersede: set `(entity, predicate)` to exactly `value` in ONE
transaction. Every other current object on that predicate is retracted; if `value`
is already current it is kept (not retracted and re-asserted, so `asserted` is 0),
otherwise it is asserted.
Re-parenting (`reports_to` A → B) is one call with no window where the predicate is
empty and no way to end up multi-valued by forgetting the retract half.

```bash
curl -s localhost:3030/set -X POST -H "Content-Type: application/json" \
  -d '{"entity": "http://example.org/svc",
       "predicate": "http://example.org/reports_to",
       "value": {"iri": "http://example.org/new-boss"},
       "actor": "<who>"}'
```

Optional: `timestamp`, `actor`, `source` (the transaction source; defaults to
`set:<actor>`). Returns
`{"tx_id", "retracted": N, "asserted": 0|1, "entity", "predicate"}`; setting the
already-sole-current value is an idempotent no-op (`tx_id: 0, retracted: 0,
asserted: 0`).

This operation is **ROOT/default-graph only**. Named-graph facts are untouched.
A supplied `graph` field, including `null` or ROOT's IRI, is refused with HTTP
400 before mutation. Omit it for ROOT; use graph-scoped `/update` for a named graph.

- The **predicate is a full IRI**, from any vocabulary. This is the endpoint
  `/episode` names in its refusal when an edge relation uses an undeclared prefix.
- **SINGLE-VALUE semantics**: all current objects are replaced. For
  add-without-remove, assert via `/knot`.
- The **entity must already exist** — `/set` on a typo'd IRI must not mint an
  unlabelled orphan node. The predicate may be new.
- The `value` shape discipline is the same as `/retract`: a bare string is a
  *literal*; an edge must be `{"iri": "..."}`. The server refuses a bare string if the
  current slot holds references and no strings. It also refuses a bare string
  containing `://` without whitespace on an empty slot. The guard skips mixed
  reference/string slots. Use `{"str": "..."}` to request a literal explicitly.

When write validation is enabled, SET validates the replacement against loaded
SHACL shapes, including the existing subject's types. A tagged IRI does not
bypass a string datatype constraint. Refusal preserves the previous value.
Operation-level shape policy still applies when persistent validation is off.
The `/set` body has no inline `shapes` field.
A concurrent change to the complete predicate slot produces a conditional-write
conflict instead of silently overwriting a value the request did not observe.

### `POST /validate`

Dry-run SHACL validation.

```bash
curl -s localhost:3030/validate -X POST \
  -H "Content-Type: application/json" \
  -d '{"shapes": "@prefix sh: <http://www.w3.org/ns/shacl#> .\n@prefix ex: <http://example.org/> .\nex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ; sh:property [ sh:path ex:name ; sh:minCount 1 ] .\n",
       "data": "@prefix ex: <http://example.org/> .\nex:alice a ex:Person .\n"}'
# {"conforms":false,"violations":1,"warnings":0,"issues":[{"severity":"Violation",
#   "focus_node":"http://example.org/alice","path":"http://example.org/name",
#   "component":"http://www.w3.org/ns/shacl#MinCountConstraintComponent",
#   "message":"MinCount(1) not satisfied","source_shape":"_:…","value":null}]}
```

Both fields are complete Turtle documents (prefix declarations included); a
literal `...` placeholder is not valid Turtle. Omit `shapes` to validate against
the stored shapes, as of now or of an optional `valid_at` or `as_of_tx`.

### Decision deck: `POST /deck/present`, `POST /deck/attest`, `POST /deck/receipt`

A curated decision request is settled by an enrolled human's `WebAuthn`
assertion. These routes are **off by default**. After authentication and
request extraction, they answer `403` unless
`[quipu.server] deck_http = true`. Even then they settle nothing until an
operator has configured and enabled the store's deck, which no route can do.

- `/deck/present` (write): `{"request", "revision", "credential", "choice"}`
  returns `{"challenge", "webauthn_challenge"}`. Sign `webauthn_challenge`
  (unpadded base64url) exactly as returned. Never rebuild the challenge
  client-side: the server verifies against the challenge it stored.
- `/deck/attest` (write): `{"nonce", "client_data_json", "authenticator_data",
  "signature"}`, each byte field base64url, returns `{"decision", "nonce",
  "recorded_at"}`. A challenge settles once: a replayed, expired or stale
  one is refused. After a lost response, look the receipt up; do not resubmit.
- `/deck/receipt` (read): `{"nonce"}` returns `{"found", "verified", "receipt", "tx"}`.
  `verified` runs the native historical signature re-verifier on the protected
  receipt. An absent receipt returns `found: false`, `verified: false`, and null
  receipt/transaction. A present receipt whose signature fails remains visible
  with `verified: false`; verifier errors fail the request. Lookup and verification
  make no writes, enroll no signer and consume no new challenge. Historical
  verification remains available after deck disablement or credential revocation;
  it grants no execution authority or current enrollment. Consumers must enforce
  their own action binding, expiry, revocation and one-use execution policy.

Unknown fields are refused on all three.

### Attested writes: `POST /attest/challenge`, `POST /attest/commit`, `POST /attest/receipt`

An ordinary governed write that is admitted only when an enrolled human
signer approved its exact content on their own device (`WebAuthn`). These
routes are **off by default**: they answer `403` unless `[quipu.server]
attest_http = true`. Even then they admit nothing until an operator has
enabled the store's attested writes, enrolled a signer and marked the target
graph attested-only, which no route can do.

- `/attest/challenge` (write): `{"signer", "graph", "datums", "expect"?}`.
  `datums` are 1 to 64 `{"s", "p", "o"}` triples and `expect` up to 16 live
  preconditions `{"graph", "s", "p", "o"}`, where `o: null` expects no value.
  Objects are typed: `{"kind": "str"|"int"|"iri", "value": ...}`. Returns
  `{"challenge", "message", "webauthn_challenge"}`: `message` is the exact
  signed bytes and `webauthn_challenge` the value for
  `navigator.credentials.get()`, both unpadded base64url. Sign what is
  returned; never rebuild it. Preconditions are checked now and again at
  commit.
- `/attest/commit` (write): `{"nonce", "client_data_json",
  "authenticator_data", "signature"}`, each byte field base64url. Nothing
  else is sent: the server writes exactly what its stored challenge names.
  One savepoint verifies the assertion, re-checks every precondition, runs
  the normal graph gates, consumes the challenge, writes, and records a
  receipt, returning `{"nonce", "receipt_iri", "content_hash",
  "recorded_at"}`. A refusal admits nothing; the refusal audit is kept. A
  replayed, expired or stale challenge is refused. After a lost response,
  look the receipt up; do not resubmit.
- `/attest/receipt` (read): `{"nonce"}` returns `{"found", "verified",
  "receipt_iri", "receipt", "tx"}`. `verified` re-checks the retained
  assertion against the enrolled key snapshot.

The signed message is the canonical JSON of the stored challenge under the
domain `quipu-attested-write-v1`; a frozen test vector pins its bytes.
Unknown fields are refused on all three.

#### Dedicated attestation gateway credentials

`[quipu.server] attest_gateway_credentials_file` selects a separate,
verifier-only credential registry. It is unset by default. A selected profile
requires operator authentication and native `attest_http`; incompatible
read-only, replica, relay, scoped-read and required-session-key profiles refuse
startup. Credential IDs and verifiers must be distinct from operator, crew,
replication and ordinary scoped-writer identities.

The credential permits only exact `POST /attest/challenge` and
`POST /attest/commit`, and refuses those routes with a query string. It cannot
update graphs, enroll signers, manage grants, protect graphs or change switches.
Read-only receipt recovery (`POST /attest/receipt`) is an ordinary read, not part
of this credential: it is uncredentialed only under the default open-read
profile; with bearer read auth it needs a read credential. A credential is transport
authority, never a substitute for the enrolled passkey signature.

An operator separately enrolls a one-shot native proposal grant with
`quipu signer gateway-grant packet.json --db store.db`. The packet contains
`grant` and, for an active grant, its full `proposal`. The grant binds the
principal and credential ID, enrolled signer, canonical proposal SHA-256,
answer graph instance, optional closed `pattern`, sorted unique instances for every other precondition
graph, and a validity interval capped by
`[quipu.server] attest_gateway_max_lifetime_secs` (default 900 seconds).
The configured cap must be between 1 and 604800 seconds (seven days). Both the
owner CLI and server must use the same configuration; library stores default to
900 and can set their connection's cap with `set_attest_gateway_max_lifetime_secs`.
The cap is checked at apply, challenge, commit and release. A pattern grant must
also end no later than the pinned manifest's `expiresAt`. Term types and datum
and precondition order remain significant. Changing the request revision,
destination or proposal requires fresh admission. Graph pins are native owner
observations; never derive them from graph names or numeric graph IDs.

With `pattern: null` the SHA-256 binds one exact proposal. A pattern instead
uses a domain-separated policy digest in that field. It declares the exact
operation-ID and reference positions, a pinned literal request manifest and
its authoritative revision, and the finite action/choice alternatives. Only
a 64-character lowercase hex ID and a plain string comment may vary.
Pattern matching refuses proposals outside 1–64 datums, over 16 expectations
or over 32,768 bytes when serialized as JSON. Choose and Later permit one
optional comment. Omit it instead of sending an empty string. Comment requires
nonblank text. A supplied comment must fit in 4096 UTF-8 bytes. Among ASCII
control characters below U+0020, only tab, line feed and carriage return are
allowed. Predicates, datum order, request/item preconditions, destination,
signer and graph instances remain fixed. All displayed alternatives must be
present; a grant must not preselect the human's answer. No generic templates
or arbitrary term masking are supported. The full native challenge, passkey
signature and receipt always retain the original proposal, never the policy
digest or normalized terms. The literal manifest is read again under the same
writer barrier, including before release; changing content at the same numeric
revision invalidates the old grant.

One identity may have concurrent pattern grants for different request IRI and
revision pairs. At most one active grant may bind the same identity and request
pair. Exact-proposal grants retain one active grant per identity and cannot
coexist with an active pattern grant for that identity. Challenge and commit
select by the request revision precondition in the proposal, using an additive
expression index over retained payloads; migration does not rewrite grant rows.

A question stays signable until it is signed, withdrawn or expired, and it is
signed exactly once. Issuing a challenge spends nothing: after a dismissed
passkey prompt, a reopened page or an expired challenge, ask for a new one. A
new challenge leaves the open ones valid for their own five minutes, also in
another tab or on another device. The first commit across all admitted
alternatives uses the grant revision up, atomically with the nonce and receipt.
Every other challenge and commit of that revision is then refused with HTTP 403
and `this grant was already signed`. A failed commit uses nothing up. Lost
responses recover through the exact nonce receipt, without resending.

One grant revision can have 16 open challenges. The next request is refused
with HTTP 403 and `too many open challenges for this grant; retry in N seconds`.
Expired challenges do not count, and the next gateway challenge removes them, so
the limit clears by itself. A removed challenge is refused as
`unknown challenge`. A challenge issued through a gateway grant cannot be
committed with the operator credential.

The limit is shared by everybody who can reach the gateway. Somebody who keeps
asking can hold all 16 places, one request about every 19 seconds, and so delay
the signature for as long as they continue. They cannot sign, change or use up
the question, and a challenge that is already on a screen stays valid. When they
stop, a place is free within 300 seconds. Quipu does not tell senders apart, so
limit challenge requests per sender in the gateway deployment, below 16 in 300
seconds.

Stores from versions that spent the grant on its first challenge are changed
once, when a writer opens them. `attest_gateway_uses` is then keyed by nonce,
with a unique index that admits one committed row per grant revision. Names,
columns and rows stay the same: a committed grant stays used up, and one that
was only reserved can be signed again. The version before can still open the
changed store. There a grant also gets more than one challenge, without the
limit of 16, but the index still refuses a second commit.

The native transaction checks scope before challenge insertion and again
against the stored proposal before consuming its nonce. Validity, revocation
and graph instances are rechecked before transaction release. A refusal rolls
back the nonce, counter, answer and receipt together. Ambiguous active grants
refuse. Each request lookup is indexed and bounded to two matches, with the number of
lookups bounded by the native proposal expectation limit. Two rows for the same
request refuse as ambiguous.

Grant revisions strictly increase. To withdraw, apply a higher revision with
`revoked: true`; withdrawal still works after expiry or graph replacement.
Grant apply, replacement and revocation and `signer enable` / `signer disable`
are read from the live store under the writer barrier and take effect without a
server restart. Changing the configured lifetime cap requires a server restart;
the CLI loads configuration on each invocation. The `gateway_live_server`
integration test proves live CLI changes against a disposable running server.
Enrollment does not enable signing or protect any graph. A gateway deployment
must separately enforce exact origin, methods and paths, verified upstream
TLS, body and time limits, challenge rate limits, private server-side secret
custody and no commit retries. No bearer belongs in browser assets or storage.

### `POST /retract`

Retract facts for an entity.

```bash
curl -s localhost:3030/retract -X POST \
  -H "Content-Type: application/json" \
  -d '{"entity": "http://example.org/old-service"}'
```

Optional: `predicate` (only retract matching), `timestamp`, `actor`, `source`
(transaction source; defaults to `retract:<actor>`), `value` (retract only the one
matching triple) and `allow_orphan` (default `false`). The response is
`{"tx_id", "retracted", "entity"}`.

The entity, and the predicate when given, must already be known to the store: an
unknown IRI is an error (`entity not found` / `predicate not found`), not
`{"retracted": 0}`. A zero count only follows a successful lookup. With the default
`allow_orphan: false`, a retraction that would remove an entity's last `rdf:type`
while other facts about it survive is refused, since it would leave a typeless
node; retracting the whole entity stays allowed. Pass `allow_orphan: true` to
accept that deliberately.

This operation retracts **ROOT/default-graph facts only**; named-graph facts
survive. Supplying `graph`, including `null`, is refused with HTTP 400 before
mutation. Use an explicitly scoped `/update` for named-graph retractions.

**The `value` shape matters.** An object that is an IRI reference — the target of
an edge such as `reports_to` or `rdf:type` — must be given as a tagged object, not
a bare string:

```bash
# retract exactly  <svc> reports_to <boss>
curl -s localhost:3030/retract -X POST -H "Content-Type: application/json" \
  -d '{"entity": "http://example.org/svc",
       "predicate": "http://example.org/reports_to",
       "value": {"iri": "http://example.org/boss"}}'
```

A **bare string** (`"value": "http://example.org/boss"`) is matched as a string
*literal*, which can never equal a stored IRI reference. Rather than silently
report `{"retracted": 0}` — indistinguishable from "the triple was already gone" —
the endpoint now **returns a 400 error** naming the `{"iri": ...}` form whenever a
bare string cannot match: either the predicate's stored objects are IRIs, or the
string itself parses as an IRI (has a `scheme://`). A correctly shaped `{"iri":
...}` (or a genuine string literal) for a triple that does not exist is still a
quiet, idempotent `{"retracted": 0}`.

### `POST /retract/source`

Preview or apply a retraction by the **exact transaction source** string. Requires
`source` and a nonempty `repair` ticket/reason. The default `apply: false` only
previews; `apply: true` retracts the planned facts and stamps the transaction source
as `repair:<ticket>`. Optional fields are `graph` (defaults to ROOT), `timestamp`,
and `actor`. The graph must be committed; source matching is literal, not a prefix
or pattern (surrounding whitespace in `source` and `repair` is trimmed). As a
write route, even preview requires write authorization.

**`apply: true` alone is refused (HTTP 400).** Applying is a plan-then-confirm
handshake: send `expect` with the integer `planned` count from the preview you are
confirming. A missing `expect`, or one that no longer matches the current plan,
refuses without writing. Run the preview again and confirm the new count.
A matching count still leaves the plan subject to rejection by SHACL shapes.

```bash
curl -s localhost:3030/retract/source -X POST -H "Content-Type: application/json" \
  -d '{"source": "agent:old-producer", "repair": "cleanup-42"}'
# {"planned": 3, "applied": false, ...}
curl -s localhost:3030/retract/source -X POST -H "Content-Type: application/json" \
  -d '{"source": "agent:old-producer", "repair": "cleanup-42", "apply": true, "expect": 3}'
```

The response reports `planned`, the affected `entities` count, a bounded `sample`,
`sample_truncated`, and `repair_source`. A preview has `applied: false` and null
`tx_id`/`retracted`; an applied result reports the actual retraction transaction
and `remaining`, a fresh read of live statements that still carry the source.

Source cleanup removes only that source's ownership claims. A statement remains
visible while another recorded claim survives. **This protection is forward-only
for newly recorded claims.** Older versions skipped identical assertions from
later producers, leaving no recoverable claim. Reassert the relevant producer
snapshots before cleaning up old shared data; this release does not backfill it.
The `retracted` count reports source-owned statements processed, not necessarily
statements removed from the visible graph.

### `POST /episode/retract`

Episode-scoped **logical** retraction. Retracts the facts an episode's ingest
contributed — its activity node, generated entities, the bare relationship
triples (edges), and any reified confidence statements — by closing their
`valid_to` via the bitemporal retract path. Facts are never physically deleted,
so time-travel reads (`/unravel` with `tx` or `valid_at`, and `/entity_history`)
still show them. `/cord` reads current facts only.

**Identity of surviving nodes is preserved by default.** Identity triples
(`rdfs:label`, `rdf:type`) are ordinary facts, so a naive scope retraction would
strip them from any node this episode *named* even when edges from other episodes
keep that node alive — leaving a "ghost": a node that answers predicate queries
but is invisible to every label scan and type query. The `on_orphan` parameter
decides that contract:

| `on_orphan` (alias `orphan_policy`) | Behaviour |
|-------------------------------------|-----------|
| `preserve` (**default**) | Keep `rdfs:label` / `rdf:type` alive for nodes that retain surviving references. So the default does **not** retract "every currently-active fact" — it spares the identity of nodes that would otherwise be orphaned. |
| `refuse` | If the retraction would orphan any node's identity, reject the whole operation (400) and change nothing. The safe mode when you do not want to strand entities. |
| `allow` | Legacy behaviour: retract every currently-active fact the episode wrote, orphaned identity included. |

Successful responses report `identity_orphans` and list affected nodes in
`identity_orphan_entities`. A refusal returns an error instead.

The retraction unit is the episode's ingest transaction(s), identified by their
`source = "episode:{name}"` tag. Identical assertions are deduplicated to one
fact, but each source that asserts it holds its own claim. Retracting an episode
removes only that episode's claims: a fact disappears from current reads when its
last claim goes, and entities and facts contributed by other episodes or sources
(even identical triples about the same shared IRIs) survive untouched. This is the safe way to undo a
specific episode's contributions without SQL surgery on shared entities.

**Named graphs.** An episode source can write into ROOT and into registered
named graphs. Each fact is retracted in the graph that owns it, so a named-graph
fact leaves that graph's current reads, and ROOT gains nothing. The retraction
writes one transaction per owning graph, and `graphs` in the response lists them.
Identity orphans are judged within each graph. Every graph's shapes are checked
before anything is written, and the per-graph writes commit together. A refusal
in any graph leaves every graph unchanged: a shape violation, a frozen graph or
another graph-write check. An episode that re-asserted a value another source
already owns is a co-owner. Its retraction counts the released claim, but the
value stays current for the remaining owner, in ROOT and named graphs alike.
Facts in a frozen graph live in its archive pack and are not selected; thaw the
graph first to retract them.

```bash
curl -s localhost:3030/episode/retract -X POST \
  -H "Content-Type: application/json" \
  -d '{"episode": "goldblum-deploy-verify-032"}'
```

Aliases for `episode`: `episode_id`, `name`. Optional: `timestamp`, `actor`,
`on_orphan` (`preserve` | `refuse` | `allow`, default `preserve` — see the table
above). **Idempotent** — retracting an already-retracted or unknown episode
reports `retracted: 0` and changes nothing.

The request has no `graph` selector. If `refuse` finds orphans or a shape
check rejects the retraction, the server returns HTTP 400 with the affected
nodes or violations instead of the success counters below.

Response fields: `tx_id` (the last retraction transaction), `retracted`
(count), `episode`, `statements` (the retracted facts), `graphs` (one entry per
owning graph: `graph` IRI, `tx_id`, `retracted` count), and the identity
accounting — `on_orphan` (the policy applied), `identity_preserved` (count) with
`identity_preserved_statements`, and `identity_orphans` (count) with
`identity_orphan_entities` (`entity`, `graph`, `lost_label`, `lost_type`). ROOT
is reported as `urn:quipu:graph:root`.

> **Auth.** Retraction is a write — and a *more* sensitive one than assertion,
> since it removes facts from current views. The endpoint is in
> `http_auth::WRITE_ENDPOINTS`, so it honours read-only mode and the same write
> credential checks as every other write, including named writer credentials
> (`crew_credentials_file`) where configured. There is no separate, higher
> retraction privilege yet. Route-specific grants for other writes do not
> authorize this endpoint.

### `POST /resolve`

Ask what entity resolution *would* say about a name, without writing anything.

Returns the same candidate list the ingest path computes, so "is this a duplicate
of something we already have?" can be answered **before** minting the entity.

```bash
curl -s localhost:3030/resolve -X POST \
  -H "Content-Type: application/json" \
  -d '{"name": "example-service", "properties": {"type": "DatabaseService"}}'

# {"candidates":[{"iri":"http://example.org/ontology/example-service",
#                "score":0.9,"matched_on":"canonical_name:jaro_winkler:0.90"}],
#  "count":1,"has_matches":true,"vector_scope":{"kind":"whole_store"}}
```

`name` is required. `properties` (object; only string values are used, others
are ignored), `top_k` and `threshold` are optional;
`top_k` and `threshold` default to `[quipu.resolution]` config, so this route and
the ingest path agree by construction rather than by convention.

Both matchers run: Jaro-Winkler over `rdfs:label` (`matched_on:
canonical_name:jaro_winkler:<score>`) **and** vector similarity when an embedding
provider is configured (`matched_on: embedding:<score>`). The embedding half is
the reason a client-side name check is not a substitute.

Notes:

- **It does not write — and that is guaranteed by a test, not by the type.** The
  handler takes a `&Store`, but do not read that as a read-only capability:
  `Store` writes through `&self` methods via interior mutability, so a `&Store`
  handler *can* commit. Several routes registered the same way do write, which is
  why `/overlay/create` sits in `WRITE_ENDPOINTS` despite its signature. What
  actually holds this route read-only is the explicit assertion in
  `tool_resolve_entity_is_a_genuine_read_commits_nothing`.
- **It is not a write endpoint** (absent from `http_auth::WRITE_ENDPOINTS`), so it
  answers normally on a `read_only = true` server — where `POST /episode` returns
  403. Under the default open-read profile it needs no bearer token; with bearer
  read auth (`read_auth = "bearer"`) it needs the read credential like any other
  read.
- **`vector_scope` says what the embedding half searched.** `{"kind":
  "whole_store"}` means it covered what the name half reads; `{"kind":
  "local_only", "attached_layers": N}` means N attached layers were not searched
  by embedding, so an empty list does not prove there is no duplicate there.
- **It does not require `[quipu.resolution].enabled`.** Resolution being off
  disables the *ingest-time* hints; this route still answers.
- Not to be confused with `POST /reconcile` — the W3C Reconciliation API, which
  has its own substring scoring on a 0-100 scale and does not consult embeddings.
  See the [linked-data endpoints](#linked-data-surface).

### `POST /shapes`

Manage persistent SHACL shapes.

```bash
# Load (the turtle field is a complete Turtle document)
curl -s localhost:3030/shapes -X POST \
  -H "Content-Type: application/json" \
  -d '{"action": "load", "name": "person", "turtle": "@prefix sh: <http://www.w3.org/ns/shacl#> .\n@prefix ex: <http://example.org/> .\nex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ; sh:property [ sh:path ex:name ; sh:minCount 1 ] .\n"}'

# List
curl -s localhost:3030/shapes -X POST \
  -H "Content-Type: application/json" \
  -d '{"action": "list"}'

# Remove
curl -s localhost:3030/shapes -X POST \
  -H "Content-Type: application/json" \
  -d '{"action": "remove", "name": "person"}'
```

Rule Turtle (`a rule:Rule` subjects) may be stored alongside SHACL shapes.

**A load is checked before it is stored.** A set with a rule the reasoner cannot
run (a syntax error, a string constant, an atom without exactly two arguments,
unsafe negation, or a negation cycle, alone or with the rules already stored)
returns 400 with every fault by rule id, and the stored sets stay as they were.
A set that was already bad does not block another one.

**A load or remove takes effect at once**, in a server built with the
`reactive-reasoner` feature (part of `full`) that is not a follower. The next
write derives under the new rules, and the facts already stored are settled
before the answer is sent:

- a new or changed rule derives from the existing facts, in every graph that
  holds a premise of it;
- a removed rule's derivations are withdrawn. A fact that another rule or OWL
  also derived stays;
- rules that read either are evaluated again.

An answer that involves rules has a `rules` object:

```json
{"action": "loaded", "name": "infra",
 "rules": {"live": 3, "asserted": 120, "retracted": 0,
           "rejected": [], "unfinished": []}}
```

`rejected` names each stored rule that is not live, with its error. Only a rule
stored before loads were checked, or brought by a route that does not check, can
be there. The server also names it in its log at startup and after each load; it
does not stop the other rules. `unfinished` names each graph whose derivations
are incomplete, with the reason. If the rules could not be put in force at all,
`rules` holds only `error`.

Other writers are not blocked while a large rule is settled: rules are
evaluated on a read connection, and the result is written at most 1,000 facts
at a time. Until a graph is complete, its companion graph carries
`<http://quipu.local/graph#derivationPending> "<rule id>"`, and a query with
`entailment` reports `worstLagSeconds: null` and the `pendingRules` of that
graph. A restart finishes an interrupted settlement, and so does
`POST /reason` for its graph.

An accepted shape proposal (`POST /proposal/accept`) is checked and settled in
the same way.

### `POST /reason`

Run a Datalog ruleset to fixpoint and persist its derivations
(`source = reasoner:<rule-id>`). A write endpoint — derivations assert and
retract through the fact log — so it requires write authorization.

Derivations land in the target graph's **companion inferred graph**
(`<graph>#inferred`; ROOT's is `urn:quipu:graph:root#inferred`, quipu-0b6).
A premise graph IRI that already contains `#` gets `-inferred` appended
instead (`<graph>-inferred`), so `http://example.org/g#main` pairs with
`http://example.org/g#main-inferred`.
Read them composed: `FROM <urn:quipu:graph:root> FROM
<urn:quipu:graph:root#inferred>` in a `/query` body. The suffix is reserved —
external writes to a companion graph are refused.

Body fields, all optional: `rules` (inline rule Turtle; absent, the stored
combined shapes are used), `prefix` (default IRI prefix for unqualified
predicate names; defaults to the store's `base_ns`), `graph` (a named-graph IRI
for premises, default ROOT, with results in its companion), `timestamp`
(valid-from for derived facts; defaults to now).

A rule that cannot run does not stop the others. The response lists it in
`rejected` with its error, together with any rule that negates what it should
have derived. The request fails with an error when no rule is left to run, when
the rules are not valid Turtle, or when `graph` names an unknown graph.

`withdraw`, sent alone, takes a list of ids of rules that are **no longer
stored** and withdraws what they derived from every graph. Use it for rules that
were run inline, or removed before removal did this by itself. An id that is
still stored is refused.

```bash
# Evaluate the rules already loaded via /shapes, against ROOT
curl -s localhost:3030/reason -X POST \
  -H "Content-Type: application/json" -d '{}'

# In an existing staging graph, derive h(x,y) from p(x,y).
curl -s localhost:3030/reason -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "graph": "http://example.org/graphs/staging",
    "prefix": "http://example.org/",
    "rules": "@prefix rule: <http://quipu.local/rule#> .\n<http://example.org/r1> a rule:Rule ; rule:id \"R1\" ; rule:head \"h(?x, ?y)\" ; rule:body \"p(?x, ?y)\" ."
  }'
# With one matching premise and no prior derivation
# {"rules":1,"strata_run":1,"asserted":1,"retracted":0,
#  "per_rule":[{"rule":"R1","asserted":1}],"rejected":[]}

# Withdraw what that inline rule derived
curl -s localhost:3030/reason -X POST \
  -H "Content-Type: application/json" -d '{"withdraw": ["R1"]}'
# {"asserted":0,"retracted":1,"unfinished":[]}
```

The Turtle declaration binds `rule:` for the rule document. The JSON `prefix`
expands `p` and `h` inside the rule strings. To read both premises and results,
include `FROM <http://example.org/graphs/staging>` and
`FROM <http://example.org/graphs/staging#inferred>` in the same query.

### `POST /explain`

Walk a fact's derivation chain from the provenance in the fact log. Read-only;
under the default open-read profile it needs no bearer token. Body: `s`, `p`,
`o` (IRIs; a non-IRI `o` is treated as a string literal), optional `depth`
(default 5). The route is registered in every build, but a binary built without
the `owl` feature answers it with an invalid-value error asking for a rebuild
with `--features owl`.

A base fact answers with its transaction and source. A `reasoner:<rule-id>`
fact answers with the rule and the premise facts it currently re-matches; an
`owl:materialize` fact answers with every axiom family that currently
re-derives it — premises recursed, so the tree bottoms out in base facts.
Support is **re-matched, not stored**: a premise retracted since derivation
shows as absent support, which is itself diagnostic.

```bash
curl -s localhost:3030/explain -X POST \
  -H "Content-Type: application/json" \
  -d '{"s": "http://example.org/a", "p": "http://example.org/dependsOn",
       "o": "http://example.org/c"}'
# {"fact":{...},"found":true,"tx":42,"source":"owl:materialize",
#  "derivation":{"kind":"owl","families":[{"family":"transitive",...}]}}
```

### `POST /search`

On a scoped relay this route accepts only explicit keyword searches over
subscribed graphs; see
[Scoped keyword search on a relay](#scoped-keyword-search-on-a-relay). The
rest of this section describes a primary, replica or standalone server.

The experimental `neighborhood` and `ontology` objects are reserved as a pair
for strict ROOT hybrid search. Either key selects strict validation in REST and
native MCP. The `[quipu.search]` setting `neighborhood` defaults to false.
Planning requires owner access under scoped authorization, explicit
`graph: "urn:quipu:graph:root"`, `mode: "hybrid"`, the OWL build feature,
anchored and hybrid search, a complete keyword index and local SQLite vectors.
Planning resolves only the requested registry names on the same read snapshot,
using the version valid at `valid_at` when supplied. Each source is parsed and
hashed separately with SHA-256. Missing or malformed versions and expansions
above 4096 distinct class and directed predicate states fail the request.
Strict requests return walk diagnostics under `neighborhood`. The walk starts
from distinct title matches in ROOT, follows asserted predicates in the selected
directions and treats `owl:sameAs` as bidirectional identity even at the last hop.
Type filters apply after traversal. Excluding seeds also excludes their aliases.
The response reports `no_seeds`, `no_eligible_entities`, `ok` or `partial`.
Check `reasons` and `first_incomplete_hop` for lexical guards, skipped non-seed
hubs above 150 edges, the 5,000-node cap or the 50,000-edge scan budget.

Both BM25 and SQLite cosine rank only eligible ROOT entities at the requested
time. Each branch keeps the best version per entity before taking up to four
times the requested limit, capped by the server limit and 1,000. BM25 uses
assertion documents and corpus-wide statistics. Check
`neighborhood.keyword_bound.seed` and `neighborhood.keyword_bound.ranking`
for independent document guards. A vector must match the ROOT document at
that instant. Mixed or marked named owners and unverifiable text are withheld.
Unavailable vector history fails the request.

Fusion uses reciprocal ranks by default or `fusion="weighted"` for normalized
scores. Full IRIs break ties. With `explain=true`, inspect `keyword_source`
and `semantic_source` inside each result's explanation for separate texts,
versions and source keys. See the [strict schema](neighborhood-search.md)
for evidence references and context admission. Empty neighborhoods never
fall back to global ranking. Omit both keys for legacy search.

#### Usable context versus ranked candidates

Check the response contract before interpreting `results`. Plain text searches
with no explicit mode can return `retrieval.contract = "quipu-lexical-results/v1"`,
for example when there is no embedding provider. This degraded response can
contain indexed keyword hits or literal matches. Native MCP validates and
returns these rows separately. Lexical rows have `evidence_mode: "lexical"`
and omit `similarity`. In mixed responses, semantic rows must pass admission
under `semantic_context`. Consumers that only understand semantic context
must treat this contract as **UNKNOWN**.

For `quipu-context/v1`, a refusal to admit ranked candidates looks like this:

```json
{
  "insufficient_context": true,
  "context_results": [],
  "context": {
    "contract": "quipu-context/v1",
    "outcome": "NO CONTEXT",
    "reason": "subject_not_covered",
    "similarity_floor": 0.52,
    "minimum_term_coverage": 0.5,
    "subject_term": "unrecordedsubject",
    "required_identifiers": [],
    "top_term_coverage": 0.6667,
    "candidate_count": 3,
    "admitted_count": 0
  }
}
```

Consumer validation requires a finite declared floor in `[0.52, 1]` before
accepting either CONTEXT or NO CONTEXT. A lower, missing or malformed floor
is UNKNOWN in these consumers, even when the server reports no context.

Within a single ranking, hybrid results use the explicit `context.admission: "hybrid-ranked-terms/v1"`
rule. An admitted row must have `ranking_reason: "hybrid"`, a finite fused
`score` in `(0, 1]`, and `fusion_rank` from 1 through 20. It must also cover the
query subject, every required identifier and the existing distinct-term
threshold (half the query terms, rounded up, capped at three). An
uncorroborated top result still refuses the entire context. A fused score is
never compared with the cosine floor; raw `similarity` remains nullable and
diagnostic. `query_terms` and `fusion_rank_limit` accompany this rule so native
MCP projection and outcome accounting validate the same evidence. Unknown
admission rules remain UNKNOWN. Pure semantic admission keeps its cosine floor.

A parallel graph search that merges multiple shards with RRF uses
`context.admission: "parallel-ranked-evidence/v1"`. The merged RRF `score`
measures rank, not cosine similarity. Admission checks each row's
`shard_rank` (1 through 20) and its shard evidence by `ranking_reason`:

- `keyword` and `hybrid` apply their respective rules to `evidence_score`.
- `literal_substring` requires `evidence_mode: "lexical"` and an absent
  `similarity` field.
- All other rows, including semantic hits, require a finite raw `similarity`
  between the configured floor and 1, inclusive.

For example, if the top hit is semantic and has `shard_rank: 1` but lacks
`similarity`, the response is **NO CONTEXT** with reason
`invalid_parallel_rank_or_evidence`. No merged score can supply the missing
cosine. The subject, identifier and term-coverage checks still apply.

For `quipu-context/v1` without a shard merge, keyword results
(`ranking: "keyword"`) use `context.admission: "keyword-ranked-terms/v1"` instead of reporting
`similarity_unavailable`. An admitted row must have `ranking_reason:
"keyword"`, a finite non-negative BM25-derived `score`, and `keyword_rank`
from 1 through 20 (every keyword result now carries its 1-based
`keyword_rank`). The subject, required-identifier and distinct-term rules are
the same as for hybrid, and an uncorroborated top result still refuses the
whole context. A BM25 score is never compared with the cosine floor. A keyword
NO CONTEXT is still not evidence of absence: literal matching may miss a
paraphrase.

`ranking: "content"` is supported with hybrid fusion: content demotion applies
to the semantic leg before fusion, and the keyword leg retains its BM25 scale.
In automatic mode, content requests use hybrid only when hybrid is enabled,
the keyword index is complete and a vector input/provider is available.
Select ROOT explicitly for content ranking on stores whose default includes
named graphs. A keyword-only request rejects `ranking: "content"`.

`results`, `count`, ranking scores, ordering, scope and temporal provenance remain
unchanged diagnostic search output. They are **not** evidence that an answer
exists. Context consumers must render **NO CONTEXT** when
`insufficient_context` is true and must not inject diagnostic candidate text.
When it is false, consume only `context_results`. A missing or unknown contract,
transport error or malformed response is **UNKNOWN**, never an empty successful
search. This contract does not change storage, ranking or graph isolation. For this contract, native MCP
limits `results` and `count` to admitted rows. Unsupported context responses are
MCP errors marked UNKNOWN. REST retains the diagnostic candidate view.

Pure semantic admission requires the top candidate's raw `similarity` to
reach the floor. All admission rules require the first non-stopword query
term to occur as a complete word and every explicit identifier to occur
exactly. The minimum term count is half the distinct non-stopword query
terms, rounded up and capped at three. Matching is case-insensitive.
Identifier boundaries preserve hostnames, unit names, item IDs, IRIs/paths
and hexadecimal identifiers of seven or more characters. An uncorroborated top candidate produces NO CONTEXT even
if a lower candidate appears usable. Admitted rows preserve source and valid-time
metadata. An admitted historical incident is not a verified cause or current state.

The default raw-cosine floor is **0.52**, provisionally measured on a small set
with only a 0.023 separation margin. `context_similarity_floor` may explicitly
select a finite floor in `[0,1]` over REST; it does not change ranking. A floor
below 0.52 is a REST diagnostic only: consumers report its context as UNKNOWN,
so native MCP `quipu_search` refuses it as an invalid argument before dispatch
and advertises `[0.52, 1]`. Coverage and subject
checks are conservative heuristics, not a calibrated answerability probability.
The first-subject rule is order-sensitive; an entity-first query is clearest.
A high score alone is insufficient: a nonsense subject with domain vocabulary
can exceed the floor. Re-evaluate thresholds against positive and truly absent
controls before changing policy.

Without query terms, context admission refuses with an explicit reason. On the
semantic rule, a row without a finite raw cosine also refuses
(`similarity_unavailable`), and BM25, normalized fusion, content and graph
scores never substitute for cosine there. Rows on a ranked rule fail with
`invalid_fused_rank_or_score`, `invalid_keyword_rank_or_score` or
`invalid_parallel_rank_or_evidence` when their rank or score evidence is
malformed or out of range. With usable query terms, empty results
produce `no_candidates`. Under semantic admission, if every candidate falls
below the floor the reason is `no_result_above_floor`. If the top hit falls below
the floor but a later hit reaches it, the reason is
`top_result_below_floor`. Other reasons include
`similarity_unavailable`, `query_terms_unavailable`, `query_too_long`,
`subject_not_covered`, `identifier_not_covered`, and `insufficient_term_coverage`.
Queries over 4096 UTF-8 bytes cannot supply usable context under this contract.

#### Search inputs and defaults

Send `query` text or a complete `embedding` vector. Optional fields include
`limit`, `valid_at`, `ranking`, `group_ids` and `entity_type`. To use the server's
automatic selection, omit `mode`. The request accepts only `semantic`,
`keyword` or `hybrid`. The value `auto` belongs in server configuration.
Plain `mode: "keyword"` also accepts `fields`, a nonempty list chosen from
`title` (alias `label`) and `description`. Title includes `rdfs:label`,
`skos:prefLabel`, `schema:name` and Dublin Core title. Description includes
`rdfs:comment`, `skos:definition`, `schema:description` and Dublin Core description
(both HTTP/HTTPS Schema.org and DC elements/terms vocabularies).
Selection matches original assertion
text, never the synthetic entity summary. Terms and phrases must match within
one assertion; the selected fields are alternatives. Omit `fields` to retain
existing all-field entity-document matching. Graph selection still applies
before the result limit.

Keyword responses include `truncated` (the limit omitted matching entities)
and `complete` (no omitted matches and all selected graph searches completed).
`count` is the returned entity count, not a total-match estimate. Set
`require_complete: true` to refuse an incomplete response; increase `limit`
(up to the configured server maximum) or narrow the query/graph scope to retry.
A successful complete empty result establishes no keyword matches in that
selected scope and snapshot.

FTS5 scores every matching document before it returns the best, so a broad
term costs time in proportion to how many documents contain it.
`search.keyword_rank_max_documents` (default `100000`, `0` disables) bounds that
work. When an expression matches more indexed documents than the ceiling,
ranking uses only labels and type names; if that tier also exceeds the ceiling,
the keyword leg returns no candidates. Either way the response is
`truncated: true` and `complete: false`, and names the bound. This can happen
even when fewer entities were returned than `limit`. Hybrid responses
carry the same object when their lexical leg was bounded:

```json
{"keyword_bound": {"max_ranked_documents": 100000, "ranked_fields": "title", "ranked_documents": 81932}}
```

`ranked_fields` is `"title"` or `"none"`. A query below the ceiling ranks
exactly as before, and its response has no `keyword_bound`. Native MCP still projects admitted context only;
its `complete` also requires that admission omitted no matching rows. A strict
request fails if projection omits matches; use REST for complete diagnostic
keyword results. These options require explicit plain keyword mode
and cannot be combined with anchored or structured search.

```json
{"mode":"keyword","query":"incident","graph":"urn:notes","fields":["title","description"],"limit":100,"require_complete":true}
```

Optional `mode: "keyword"` selects the derived SQLite FTS5 index described below;
omitted mode follows `[quipu.search] mode`, which defaults to `"auto"`: hybrid
for text queries when an embedding provider or query embedding is present and the
enabled keyword index is complete. No `ranking` override is needed. If hybrid is
disabled or the keyword index is unavailable, auto selects semantic when embeddings
are available. Embedding-only requests select semantic under auto.
Explicit `mode: "semantic"` always requires embeddings; it never falls back.
Ordinary searches use `[quipu.search] default_limit` (10) when `limit` is absent
and clamp unsigned limits to 1 through `max_limit` (1000 by default). The
default vector `oversample_factor` is 10.
Without embeddings, when auto selects the ready keyword index, responses include `search_mode: "keyword"` and
`mode_reason: "no_embedding_provider"`. If neither a provider nor a
ready index is available, a plain text search can fall back to literal
matching. Explicit `mode: "keyword"` requires a ready index.

Select one registered graph with `graph: "<IRI>"`, several with
`graphs: ["<IRI>", "<IRI>"]`, or ROOT plus all named graphs with
`all_graphs: true` (also `graph: "all"`). New stores default to ROOT plus all
registered named graphs, minus exact and prefix exclusions under `[quipu.search]`. Legacy stores
retain their persisted ROOT default with either value of `parallel`. Parallel
search changes execution only; broadening retrieval requires an explicit
`default_graph_scope = "all"` or `default_graphs` configuration. Coverage reports
the resolved `default` and its `default_source`. An explicit configuration
overrides the stored choice. Set `default_graph_scope = "root"`, or pass
`graph: "urn:quipu:graph:root"` for one ROOT search. Selectors
are mutually exclusive and unknown IRIs are refused. Explicit results carry
`graph` and selected entity memberships in `graphs`. Keyword results always
carry `graph`, the graph of the matching assertion, with `graphs` holding only
that graph, even without an explicit selector. For semantic mode `graph` is the
first selected membership. The graph
metadata plane is excluded from all-graphs scope. Named-graph semantic text
uses one vector per entity; entities with ROOT text keep it, otherwise text
combines their named-graph facts. Scopes containing named graphs refuse ROOT
content and anchor reranking; an explicit ROOT selection supports both.

Named-graph retrieval for semantic and hybrid search, and automatic
named-only embedding text, are controlled by `[quipu.search] named_graphs`,
which defaults to `true`. The flag is separate from the store's persisted
default graph scope and from whether named-graph vectors have been prepared:
a legacy store keeps its ROOT default, and a named graph without vectors
contributes nothing semantic until it is backfilled. Keyword mode (`mode: "keyword"`) accepts an explicit
scope without the flag, because the lexical index records each assertion's
graph; it still refuses until that index is complete. Prepare existing named-only
vectors through bounded `POST /embed_backfill_graph` calls, then enable the
flag. On a store that existed before named vectors, set `named_graphs = false`
until that backfill finishes. This avoids turning the next producer snapshot
into an unpaced initial embedding drain. Graph backfill leaves entities with any ROOT history alone,
including ROOT entities without vectors. Roll back exposure by setting `default_graph_scope = "root"` and disabling
`named_graphs`; retain this binary's ROOT exclusion while named vectors exist.
Reverting to a pre-scope binary after backfill can expose those vectors in
unscoped search.

#### Parallel graph search

Ordinary file-backed SQLite searches run one independent read-only search per
selected graph. Registered attachments are searched in their own database files.
REST `/search` and native MCP `quipu_search` share this path; REST retains
the ranked candidates and coverage. MCP projects the applicable response
contract described [above](#usable-context-versus-ranked-candidates).

```toml
[quipu.search]
parallel = true             # default; false restores serial union search
shard_timeout_ms = 0         # automatic: 80% of remaining request budget
max_search_shards = 16       # 1..64; per search handle
exclude_graphs = []          # applies even to explicit graph selectors
exclude_graph_prefixes = []  # e.g. ["urn:quipu:import:staging:"]
```

Exclusions are retrieval policy, not access control. Exact IRIs and literal
prefixes apply before reader allocation, even for explicit selectors. An
empty selection refuses. `search_scope.excluded_graph_prefixes` reports the
configured prefixes. `search_scope.prefix_excluded` counts selected registered
graphs matching any prefix once, without enumerating the matches. These
graphs count toward neither `searched` nor `skipped`.

The reader limit bounds concurrency. As each reader finishes, another selected
graph can run under the same deadline. A graph still waiting when time runs out
gets `timeout`. If earlier requests still occupy all slots and this request has
no worker left to wait for, remaining graphs get `capacity` or, for a reader
already working on that graph, `busy`.

`search_scope.searched` counts completed shards, including zero-hit searches.
`search_scope.skipped` counts all other selected shards. Their sum equals the
length of `search_scope.shards` after scope resolution and exclusions.
`partial` is true whenever `skipped` is positive. An explicit ROOT search
that completes reports one searched and zero skipped.

Coverage adds `search_scope.execution = "parallel-graphs/v1"`, `partial`, and
`shards`: each entry names its `graph`, `store` alias, and `status` (`complete`,
`timeout`, `busy`, `capacity`, `unavailable`, or `error`). A slow or unavailable
shard produces an HTTP 200 partial answer when at least one shard completes.
If none completes, search returns an explicit timeout error (HTTP 408).
A partial keyword answer reports `complete: false`, so a request with
`require_complete: true` refuses it rather than returning HTTP 200.
Single-shard scopes ignore the shard deadline and use the overall request budget.
The automatic multi-shard deadline uses 80% of remaining request time, or
30 seconds without a request deadline. Missing results under partial coverage do not establish
absence. Admission and embedding work before shard execution still obey the
server request budget. A subsequent request never queues behind an unfinished
worker on the same shard reader; it reports `busy` instead.
Invalid request values still return a validation error, rather than a successful
partial response containing only failed shards. Automatic keyword fallback
retains `search_mode` and `mode_reason = "no_embedding_provider"` when shared by
all responding shards. Lexical-only responses retain their lexical retrieval
contract and degraded status; unindexed literal fallback uses `ranking = "lexical"`.
When a graph is skipped, `retrieval.status` is `partial` instead. Native MCP
returns the healthy lexical rows with that status and the same shard coverage.
Per-shard retrieval details remain in coverage and hit provenance.

With `explain: true`, each coverage entry also includes `phase_ms`: completed
semantic, lexical and fusion work, graph-membership preparation, and SQLite
scan/decode/scoring, sort and survivor metadata durations. For parallel workers,
`reader_acquisition` measures locking, opening or reusing the reader, configuring
it and pinning its snapshot. It excludes time before dispatch while all slots
are occupied. The single-graph path leaves this field null. These observations
belong to that shard's thread, including completed phases from a failed or
timed-out shard. A phase that did not finish before the coverage snapshot, or
was not executed, is `null`; zero means it completed in less than one millisecond.
Semantic time includes graph membership and the SQLite phases, so these values
must not be added together. A selection of named graphs reads their current
subjects up front and scores only those subjects' vectors. A selection that
includes ROOT checks graph membership per ranked candidate while the vector walk
advances, and only a walk that keeps missing materializes every current subject
of the selected graphs; its duration sums both kinds of work, rounded down to
whole milliseconds. The shared query embedding happens before fan-out
and is not included in shard timings. Requests without `explain` omit this field.

Within each shard, existing keyword, semantic and hybrid ranking applies.
Automatic text search uses hybrid fusion when that shard has a ready keyword
index and a query embedding. A graph without vectors can therefore contribute
keyword hits. The query is embedded once and shared across shards.
Across shards, reciprocal rank fusion deduplicates graph plus full entity IRI.
The same IRI in different graphs remains separate evidence; one graph cannot
lend its admission or score to another graph's text. Hits carry a `provenance`
array with graph/store, original score, local rank and normalized score.
Normalization is diagnostic only. The merged `score` is an RRF score, while
raw `similarity` remains cosine evidence.
Context admission uses the underlying evidence after merging, and reports
`context.coverage_partial`. Shard coverage retains backend readiness metadata.

`ranking: "content"` is refused on a parallel search whose scope is anything
other than ROOT alone (`content ranking currently supports ROOT only`).

In-memory stores, external vector backends, anchored search and structured
search retain their existing execution contracts. Fan-out does not migrate
facts or write to attached databases. Moving directives into their own graph
uses the existing governed storage and mini-store merge paths.

A local `named_search_entities` origin cache is created when named vectors are
prepared. It retains their exclusion from ROOT even if the named facts are
physically cleaned up. The cache is regenerated with embeddings when a store
is reconstructed; it is not exported as factual content.

#### Hybrid fusion

Hybrid is enabled by default: `[quipu.search] hybrid = true`, `mode = "auto"`,
`alpha = 0.5`, `fusion = "rrf"` and `rrf_k = 60`. Intermediate weights need a ready
keyword index and a query vector or provider. Request `mode: "hybrid"`, `alpha` in `[0,1]`,
`fusion: "weighted" | "rrf"`, and positive `rrf_k`, or let `auto` choose it.
Alpha is the semantic contribution: `alpha: 1` returns the semantic
response exactly, without accessing the lexical index; `alpha: 0` returns the
keyword response exactly, without embedding. Omitted mode and parameters use
the server search configuration; the default mode is `auto`.

Weighted fusion min-max normalizes each candidate list independently. A
nonempty equal-score list normalizes to one; missing candidates contribute zero.
RRF uses `alpha/(rrf_k + semantic_rank) + (1-alpha)/(rrf_k + keyword_rank)`,
with one-based ranks and zero for a missing branch. Equal fused scores are
ordered by entity identifier. Candidate lists use the configured oversampling,
capped at the server result limit and 1000 (the response reports `candidate_limit`);
normalization is over this bounded pool, not the entire corpus. Intermediate
hybrid requests whose effective result limit exceeds 1000 are refused; the pure
semantic and keyword endpoints retain their configured result limits.

Both branches retain temporal, graph and provenance scopes. Intermediate hybrid
weights use semantic type inference for both branches (`infer_types: true`);
asserted-only hybrid type scopes are refused until both branches support them.
Content reranking (`ranking: "content"`) is composed with intermediate fusion:
it demotes the semantic leg before fusion, and the keyword leg keeps its BM25
scale. With `anchored = true`, the [anchor step](#anchored-search) can rerank
semantic, keyword or fused results after text scoring.
Intermediate weights require query text; an optional embedding supplies the
semantic branch. Endpoints retain their pure modes' input requirements and
restrictions (keyword rejects embeddings; semantic permits an embedding without
query text).
Empty/punctuation-only lexical expressions are refused as in keyword mode.

`explain: true` adds raw BM25, cosine, fused score, branch ranks, actual matched
FTS columns and applied filters. A missing branch component is null, not zero.
Lexical snippets use the winning FTS assertion and tokenizer; semantic-only
snippets use the vector text. Both are bounded, HTML-escaped text with `<mark>`
highlights. The CLI accepts `--mode hybrid --alpha 0.5 --fusion rrf --rrf-k 60
--explain`; native MCP exposes the same fields. Fleet proxy rollout is a separate
surface gate. Disable `search.hybrid` for rollback. Callers omitting mode then
get semantic search if the configured mode is `hybrid`. Under the default
`auto` they get semantic search when an embedding provider or query embedding
is available, and keyword search otherwise. Explicit hybrid requests are
refused while disabled. Fusion creates no additional persisted index.

When several graphs respond, the merge pools only the rows already returned
by each shard. It orders semantic matches by decreasing cosine from the shared
model. Graphs in one SQLite file share the same FTS5 corpus and BM25 statistics,
so keyword matches sort by increasing `bm25` (more negative is better).
Attached files can have different document frequencies and average lengths.
Across files, or with literal fallback, the merge instead ranks returned text
by the number of distinct query tokens matched, then favors shorter text for
equal nonzero counts. Tokens are lowercase alphanumeric runs. This approximation
cannot recover matches in fields missing from the returned text.

Equal values share a global rank (1, 1, 3). A pure leg scores
`1 / (rrf_k + rank)`. Hybrid search combines global ranks with weight `alpha`
for semantic and `1 - alpha` for keyword. A missing leg contributes zero.
This outer RRF applies even when local candidate selection uses weighted fusion.
Ties favor the better semantic rank, then keyword rank, then entity IRI and graph.
One responding graph retains its local order. The shard's original score stays
in `evidence_score` and `provenance`.

#### Exact names

A query that is the exact name of a node returns that node first. Ranking alone
does not ensure this: BM25 and cosine favor text that repeats the word, so a
long document about a host can outrank the host.

A query names a node when one of these is equal to the node's `rdfs:label` or
`skos:prefLabel`, or to the last part of its IRI (after the last `/`, `#` or `:`):

- the whole query;
- the query without one type word at its start or end. The type words are
  `host`, `service`, `server` and `repository`, so `alpha host` finds `alpha`.

Upper and lower case and extra spaces do not matter. The type word is not
compared with the node's type. Nodes named by the whole query come before nodes
named without the type word. Several nodes with the same name keep their usual
order among themselves, and all other rows keep theirs.

A row placed by this rule has `exact_name`: `"query"` or
`"query_without_type_word"`. If ranking did not return the node, its row is
added and the last row can fall outside `limit`. Its `similarity` is the real
cosine, or `null` when the node has no vector. A pure semantic response does not
add a node that has no vector. Its `score` is raised to at least
the best score below it, so rows stay in score order. A response to a query that
names no node is the same as without the rule.

The rule applies to `semantic`, `keyword`, `hybrid` and automatic text searches
in every selected graph. It reads only names in the selected graphs, after
exclusions, and obeys `valid_at`, `entity_type` and `group_ids`. It does not
apply to anchored, structured or neighborhood search, or to requests with
`fields` or `require_complete: true`.

Names are found through the fact and keyword indexes, never by a scan. The fact
index answers a plain label as typed and in lower, upper and capitalized form.
The keyword index answers any other case, language-tagged labels and IRIs
outside the base namespace. Semantic requests do not read the keyword index, so
those forms are not found there. Each probe reads at most 1024 index entries.
If more names than that start with the query, a match that only the keyword
index can answer can be missed.

Context admission still judges each row by its own evidence. A named row that
is not sufficient does not withdraw context that the ranked rows earned.

#### Keyword index

Keyword search is enabled automatically for new stores. Existing unindexed stores
require explicit opt-in (`[quipu.search] keyword = true`); opening them with an
omitted setting installs no keyword tables or triggers. Explicit `false` also
disables automatic activation for new stores. Already initialized indexes remain
enabled when the setting is omitted.
Startup installs an empty FTS5 index and same-transaction fact triggers; it
never backfills during startup or a read. Writes, source replacement, closure,
rollback and physical deletion are reflected atomically. Index documents are
assertion rows with graph IDs. An omitted scope reads the store's default
search scope (see graph selection above): ROOT on a legacy store, ROOT plus
registered named graphs on a new one. `valid_at`
checks their original valid-time intervals, with an exclusive `valid_to`
boundary. Attached packs are not part of this index.

An existing ROOT-only index is upgraded without dropping its documents.
The upgrade replaces its derived view/triggers and invalidates completeness;
bounded backfill must revisit fact ranges before keyword reads resume. A
named-graph query against the older index is refused rather than reported
as an empty graph.

Backfill is explicit and resumable:

```bash
quipu search-index backfill --batch-size 500 --db /path/to/store.db
quipu search-index status --db /path/to/store.db
quipu search '"complete episode phrase"' --mode keyword --db /path/to/store.db
quipu search 'Memory Beads' --mode keyword --graph urn:example:knowledge --db /path/to/store.db
quipu search 'Memory Beads' --mode keyword --all-graphs --db /path/to/store.db
```

One command commits one batch (1–10000 scanned fact rows), then releases the
writer. A durable cursor/highwater bounds historical work, while insertion
triggers index newer writes. The CLI refuses backfill during UTC minutes
10–20, inclusive. Repeat calls outside ingestion lanes until `complete` is
true; an incomplete index returns an error instead of a partial answer.

`mode: "keyword"` requires query text and needs no embedding provider. It
accepts literal terms and double-quoted phrases; it does not interpret
field/boolean syntax yet. With `fields` set, all terms must match within one
assertion. Without `fields`, matching can also use an entity's current entity
document (once entity documents are activated), so terms can match across
different assertions of the same entity. All literal
codecs are decoded, full comments/body text is retained, and type/entity local
names include CamelCase tokens. Scores are positive BM25 relevance (`score`,
higher first); `bm25` exposes SQLite's negative raw rank. Entity duplicates
are collapsed and group/type scope is filtered before applying the limit.
Embedding arrays and content reranking are refused in this mode. Anchors
compose with keyword ranking through [anchored search](#anchored-search) when
`anchored = true`.

Rollback: disable the flag, then `quipu search-index drop --db <path>` to remove
the derived index and its triggers/progress only. Existing facts/vectors are
preserved. A previously activated index continues following writes until it
is dropped, even when keyword queries are disabled; no query silently serves
stale documents after a flag toggle. Index size/RSS depend on the corpus and
must be measured on an isolated restored store before production backfill.

#### Semantic ranking

Opt-in `ranking: "content"` reranks the oversampled candidates before the
result limit. A `Section`, `Chunk`, or `CodeSymbol` with no explanatory comment
or content beyond its label/name is demoted: positive cosine similarity is
halved, and negative similarity is reduced by half its magnitude. Metadata such
as paths, line numbers and revisions does not count as content. Exact label/name
queries are exempt after collapsing whitespace and lowercasing. Artifacts with explanatory text and other entity types keep
their similarity score. This is a relevance heuristic, not a trust classification.

For unanchored semantic search within one graph, the default
`ranking: "semantic"` preserves the original cosine order.
Choose `content` when retrieving explanatory operational knowledge; keep
`semantic` for general search or locating code and documentation. An identifier
can be the correct answer without any body text, so content ranking must not
be applied indiscriminately. Each result exposes
`similarity` (raw cosine), `score` (ranking score), and `ranking_reason`
(`semantic` or `contentless_artifact`). No vectors are deleted or re-embedded.
Only the existing bounded candidate pool is reranked: this cannot recover an
entity outside that pool or guarantee semantic equivalence detection. Historical
searches classify candidates using facts valid at the requested `valid_at`.

```bash
curl -s localhost:3030/search -X POST \
  -H "Content-Type: application/json" \
  -d '{"query": "single writer", "mode": "semantic", "limit": 10}'
```

To search with a precomputed vector, replace `query` with a complete
`embedding` array whose length equals the configured model dimension (384 for
the default model). A literal `...` inside the array is not valid JSON.

`group_ids` is a best-effort **provenance** filter, not an isolation boundary.
It selects entities, not facts:
a nonempty list requires a path from the entity via `prov:wasGeneratedBy`
to an episode with a matching `groupId`. An entity with only ungrouped
`/knot` facts has no such path. For a matching entity, the returned text
can still include facts from outside that group. `entity_type` restricts to an rdf:type IRI. See
[group-isolation](https://github.com/intigraph/quipu/blob/main/docs/design/group-isolation.md).

> ⚠️ **The `type: A, B` in a result's `text` is NOT valid as `/episode` input.** A
> multi-typed entity renders as `... type: Feature, Tool, Concept`, and that string
> looks exactly like a `type` value you could paste back. It is not one — `/episode`
> takes `type` as a SINGLE class and refuses a comma-separated value (400).
> Repeating the same node name with a different `type` in one episode does not work
> either: `/episode` refuses a duplicate node name, even when the descriptions match.
> To give an entity several types, assert them as Turtle through
> [`POST /knot`](#post-knot):
>
> ```json
> {"turtle": "@prefix ex: <http://example.org/> . ex:governor a ex:Feature , ex:Concept ."}
> ```
>
> This bites careful readers specifically: searching first to reuse existing
> conventions is what hands you the string, so following the "search before you mint"
> rule is what leads into it.
>
> **Why the rendering is not simply changed:** that `text` is the EMBEDDING SOURCE
> (`src/embedding.rs`, `format!("type: {}", types.join(", "))`), not a display string.
> Altering the separator changes the text every stored vector was computed from, so it
> would need a full re-embed backfill to stay coherent — a much larger change than it
> looks. Documented here rather than "fixed" cheaply and inconsistently.

#### Structured candidate filters

Off unless the server sets `[quipu.search] structured = true` (SQLite vectors
only). `structured_query` is a boolean field, phrase or prefix expression;
`filters` is the same filter as a strict JSON tree of `{"term": …}`,
`{"not": …}`, `{"and": [a, b]}` and `{"or": [a, b]}`. Send one, not both. They
select candidates before ranking.

#### Anchored search

Off unless the server sets `[quipu.search] anchored = true`. An `anchor` sent to
a server with it off is refused rather than answered unanchored. A request
without `anchor` is unchanged.

| Field | Default | Meaning |
|---|---|---|
| `anchor` | | One entity, as an IRI, a CURIE or an exact `rdfs:label`. Ambiguity or absence is refused, with the candidates named. |
| `max_hops` | 3 (cap 4) | Neighbourhood radius |
| `anchor_mode` | `decay` | `decay`: score × `decay`^hops, unreachable × `decay`^(max_hops+1). `sort`: hops first, then score. `filter`: reachable only. |
| `decay` | 0.5 | Per-hop multiplier, in (0, 1] |
| `via` | | Traverse only these predicates (replaces the default exclusions) |
| `direction` | `both` | `out`, `in` or `both` |
| `explain` | false | Adds one shortest `path` per result |

The neighbourhood is walked with bound single-pattern lookups over current ROOT
facts (`valid_at` applies). `owl:sameAs` costs no hop. `rdf:type`,
`rdfs:subClassOf`, five PROV links (`prov:wasGeneratedBy`, `wasDerivedFrom`,
`used`, `wasAssociatedWith` and `wasAttributedTo`; other PROV predicates are
traversed), `distinctFrom`, `mentions` and `inDocument` are not traversed.
Passing `via` replaces this exclusion list. Without that, everything is two hops from everything through a
class, an activity or a document. A node with more than 150 edges is reached
but not expanded along ordinary edges; zero-cost aliases remain traversable.
The anchor itself is always expanded, however many edges it has.
Non-anchor reads fetch at most 151 object edges per direction before applying
the hub rule. At the outer hop ring, only alias edges are queried. The anchor
read is bounded by the node budget, and a possibly incomplete ring is reported
as truncated. The walk stops at 5,000
nodes. The response's `anchor` block reports `reached`, `hubs_not_expanded`,
`truncated` and `truncated_at_hop`. A truncated ring is never presented as
complete.

Each result gains `hops` (null when unreachable) and `text_score` (the
blended text score before hop ranking). The candidate pool is the oversampled
request limit, raised to at least 200 and capped at the server limit and
1,000, so a request for one result still draws a real pool. Global text
candidates and candidates restricted to the bounded neighbourhood are unioned
before fusion. Each source gets half the configured candidate pool; each text
branch is capped at 1,000. When the pool is a single row, the neighbourhood
candidate is preferred.
This admits a near text match that falls below the global pool. Normalization
and ranks use that bounded union. Anchored searches refuse an effective limit above 1,000 after clamping.
Explicit named-graph anchors remain unsupported; traversal is ROOT-only.
Malformed anchors and traversal options are refused.

The CLI exposes the same controls:

```bash
quipu search "backup failure" --mode hybrid --alpha 0.5 --fusion rrf \
  --graph urn:quipu:graph:root --anchor https://example.org/host --max-hops 3 --anchor-mode sort \
  --direction both --decay 0.5 --explain
```

### `POST /hybrid_search`

This read filters vector candidates with optional SPARQL. For keyword and
vector fusion use [hybrid mode on /search](#hybrid-fusion). Put the candidate
IRI in the first projected variable and keep the SPARQL result within 1,000
rows. The search `limit` controls how many ranked matches are returned.

```bash
curl -s localhost:3030/hybrid_search -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "sparql": "SELECT ?s WHERE { ?s a <http://example.org/Service> }",
    "query": "single writer",
    "limit": 5
  }'
```

`query` is embedded by the configured provider. Pass a complete `embedding`
array of the model's dimension instead to skip that step; a literal `...` in
the array is not valid JSON. `sparql` is optional: without it, ranking covers
all candidates. `limit` defaults to `[quipu.search] default_limit` (10), and
optional `valid_at` applies to both the SPARQL filter and the ranking. With
[read authentication](#require-credentials-for-reads) enabled, include an
accepted read bearer.

### `POST /project`

The server applies write authorization to every algorithm because
`louvain` can persist community assignments. Even `in_degree` requires a
writable server. With a configured write bearer, set `QUIPU_AUTH_TOKEN`
and include the authorization header shown here.

```bash
curl -s localhost:3030/project -X POST \
  -H "Authorization: Bearer $QUIPU_AUTH_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"algorithm": "in_degree", "limit": 10}'
```

| Field | Default | Meaning |
|---|---|---|
| `algorithm` | `stats` | `stats`, `in_degree`, `pagerank` (or `ppr`), `components`, `louvain` (or `community`), `shortest_path` |
| `type`, `predicate`, `graph` | | Keep nodes of one type, edges of one predicate, or one named graph instead of ROOT |
| `limit` | 20 | Results from `in_degree` and `pagerank` |
| `seeds` | | Seed IRIs; a nonempty list makes PageRank personalized |
| `damping`, `max_iters`, `tolerance` | 0.85, 100, 1e-6 | PageRank settings |
| `from`, `to` | | Required by `shortest_path` |
| `persist`, `timestamp` | `false`, now | `louvain` only: store `quipu:memberOfCommunity` |

### `POST /render`

Prepare a deterministic markdown file plan from a stored specification or an
ad-hoc specification. This protected read works on read-only servers.
Unsigned requests require an accepted bearer even when ordinary reads and
writes are open. Signed reads use `X-Quipu-Attestation`. A failed verification
never falls back to bearer authentication. With [read authentication](#require-credentials-for-reads) set to
`bearer`, signed reads also need the store's bearer.
The server neither writes files nor accepts a destination. The CLI declares `cli-render` in
`X-Quipu-Client` and publishes the verified plan locally.

```json
{
  "adhoc": {
    "query": "SELECT ?title WHERE { VALUES ?title { 'Example' } }",
    "template": "# {{ rows[0].title }}",
    "layout": "single",
    "path": "report.md"
  }
}
```

Pass `spec` as an absolute specification IRI instead of `adhoc`. Optional
`graph` selects the same default dataset as `/query`; optional `valid_at` is an
ISO timestamp. Unknown fields, including `dest` and `dry_run`, refuse rather
than being ignored. A store with attachments, and query forms whose output is
not deterministic, are refused. Existing query floors, truncation and time-budget guards
apply. Incomplete data cannot authorize a deletion.

The response contains `schema`, `spec`, `source_tx`, `valid_at` and `files`.
Each file has base64 bytes, a `sha256:` content address and a mode. Output is
bounded to 2,000 files and 16 MiB of decoded bytes. The client verifies the whole
plan and the destination ownership manifest before atomic publication. The
[render reference](render.md) explains includes, temporal snapshots and local
refusal/no-op behavior. Preparing a plan is not a publication or a delivery
receipt.

### `GET|POST /report`

This read projects current ROOT facts. `GET` uses the same defaults as
`POST` with `{}`. To filter the projection, send `type` or `predicate` in the
POST body. The response includes `graph` statistics and three lists.

| POST option | Default maximum | Response field |
|---|---:|---|
| `hubs` | 10 | `hubs`, ordered by PageRank with in-degree shown |
| `surprises` | 10 | `surprising_connections` across communities |
| `questions` | 8 | `suggested_questions` |

See also `quipu_report` in the [MCP tools reference](./mcp-tools.md).

```bash
curl -s localhost:3030/report
curl -s localhost:3030/report -X POST \
  -H "Content-Type: application/json" \
  -d '{"hubs": 5, "surprises": 5, "questions": 6}'
```

### `GET /graphs`

List registered graphs, including ROOT and excluding the metadata graph.
Each row includes `iri`, local graph ID `g`, `class`, `source`, `creation`,
`lifecycle` (`"frozen"` or `null`) and cached `labels`. Filter by `kind`
(a `dataKind` token) or `lifecycle=frozen`. Supply both to require both
matches. Unknown kinds and lifecycle values are errors. A successful empty
list is `{"count":0,"graphs":[]}`. A 404 leaves capability unknown.

The optional `graph=<absolute-IRI>` selects one exact registered identity. It
cannot be combined with `kind` or `lifecycle`. The response retains
`{ "count": 0|1, "graphs": [...] }`, including `creation.timestamp` and
`creation.actor` (null for a legacy/imported source without a declaration).
Point mode never enumerates the registry or computes `materialization`.
Missing, interned-only and removed registry entries return count zero; malformed
selectors, storage failures and ambiguous registered source identities are errors.
No missing IRI is interned by this read.

For attached/frozen graphs, creation metadata comes from the selected source,
not mutable local events. A frozen pack's timestamp describes that pack's
registry identity, not an invented original creation time; existing pack formats
may have no creator declaration. Each source needs creator index v1
`events(type, subject, offset)`. An older immutable source is refused explicitly,
never migrated or scanned by this read. The CLI equivalent is
`quipu graph list --graph <IRI> --json --db <existing-db>`; its metadata reader
opens read-only without schema migration, registration or lexical initialization.
It selects an active frozen source by the requested IRI with a bounded indexed
lookup; an unrelated broken frozen pack does not block that point read.
Existing list mode and its enrichment remain unchanged.

Index migration v1 follows the store's ordered additive migration seam on a
writable open; it is idempotent and changes no facts or events. Its private
fixture build measurements do not establish production build cost or admission.
Operational rollback requires the prior binary and dropping only
`main.idx_events_type_subject_offset` and `main.idx_frozen_packs_graph_thawed`;
no database rewind or event deletion. The latter bounds the lookup of a frozen
graph's recorded active source alias. Retained local frozen IDs resolve through
that alias; unrelated duplicate registered identities are errors.
Do not drop the index while a point consumer depends on it. Live migration,
resource admission and rollout remain separate operational decisions.

A graph whose latest RML materialization is on record additionally serves a
`materialization` object (quipu-212): the mapping IRI, mapping-closure hash,
external-truth subject, **verified source hash**, transaction, and timestamp
of the last executor commit — the comparands a freshness verdict needs
(camayoc's `rml_executor.py freshness`/`remap` read them from here). Parsed
from transaction provenance, so it cannot drift from what actually
committed; omitted rather than faked on graphs with no RML history.

```bash
curl -s 'localhost:3030/graphs?kind=operational&lifecycle=frozen'
```

### `POST /graph/create`

Register a committed graph before graph-scoped knot writes or labeling.
Only the `graph` IRI is required. Supply an optional nonblank `actor` string
and an RFC 3339 `timestamp` (normalized to UTC, default now). On a writable
server, use the same graph for both requests below. Add the configured
bearer header to both commands if authentication is enabled.

```bash
curl -sS localhost:3030/graph/create -H "Content-Type: application/json" \
  -d '{"graph":"urn:app:runs/2026-08","actor":"urn:example:agent",
       "timestamp":"2026-08-23T12:00:00Z"}'
```

The response includes `graph`, numeric graph ID `g`, boolean `created` and
a `creation` object with `timestamp` and `actor`.
A repeat is idempotent and preserves the original creator/time; an interned
term alone is not registration. Actor is caller-declared provenance, never
permission. Older graphs retain a null actor instead of fabricated attribution.
An overlay cannot be reclassified as committed. This is a protected write,
sharing the server's normal bearer/read-only guards and MCP handler.

### `POST /graph/label`

Send the registered `graph` IRI, a `timestamp` string and at least one axis.
Each write records a version and returns its `tx_id`. Optional strings are
`actor` and `valid_to` (use UTC like `2026-09-01T00:00:00Z`, later than
`timestamp`).

| Axis | Accepted input |
| --- | --- |
| `freshness` | `fresh`, `recomputing`, `stale` |
| `durability` | `soleRecord`, `reproducible`, `backed` |
| `kind` | Any token matching `[a-z][a-z0-9-]*` |
| `trust` | Object with string `iri` and `chain` and integer `rank` |
| `policy` | Array of free-form string obligations |

Invalid string tokens, malformed trust objects and non-string policy entries
fail. The handler ignores non-string freshness, durability, kind, actor and
expiry values and non-array policies. A request can therefore succeed with
only the remaining valid axes. An unregistered graph or no declared axes
causes an error.

```bash
curl -sS localhost:3030/graph/label -H "Content-Type: application/json" \
  -d '{"graph": "urn:app:runs/2026-08", "kind": "operational",
       "freshness": "fresh", "timestamp": "2026-08-24T00:00:00Z"}'
```

`GET /graphs` returns each row's `creation` together with class/lifecycle/labels.
The [MCP-only recipe](../recipes/named-graph-mcp.md) exercises the same handlers
without a REST client.

### `POST /graph/freeze` and `POST /graph/thaw`

The deep-freeze surface — same inputs and outputs as the `quipu_graph_freeze`
/ `quipu_graph_thaw` MCP tools. Freeze relocates a graph's full history into
a read-only archive pack (kept addressable and composable at query time);
thaw restores it. Both are write endpoints and honor bearer auth.

Freeze takes `graph` and `timestamp`, with optional `actor` and `out_dir`. The
pack is written to `out_dir`, which defaults to the store file's directory and
is required for a store without a file path. The response includes `graph`, the `pack`
path, its attachment `alias`, the `content_hash`, and the counts of `facts`,
`transactions`, `vectors` and `vectors_omitted`.

Thaw takes `graph`, `timestamp` and optional `actor`. It reopens the graph for
writes and returns `graph`, `facts_restored` and `vectors_restored`.

Runtime freeze and thaw drain active pooled reads, then update the writer and
every pooled connection before releasing readers. The reserved point reader
participates in the same transition. Queries therefore retain their graph rows
across relocation without a server restart. If a reader cannot synchronize its
archive attachments, that request falls back to the composed writer connection
instead of returning a successful empty result from an incomplete view.

```bash
curl -s localhost:3030/graph/freeze -X POST -H "Content-Type: application/json" \
  -d '{"graph": "urn:app:shuttle/runs/2026-07", "timestamp": "2026-08-24T00:00:00Z"}'
```

### `POST /graph`

Build a node-link view from current ROOT facts. The optional `type` field
filters nodes by type IRI. Set `include_episodes` to `true` to include
`prov:Activity` nodes. Predicates in the RDF, RDFS and PROV namespaces
are always excluded from edges.

```bash
curl -s localhost:3030/graph -X POST \
  -H "Content-Type: application/json" \
  -d '{"limit": 2, "edge_budget": 1}'
```

The server ranks nodes by degree, breaking ties by IRI, then applies
`limit` (default 250, capped at 2000). Among edges joining the selected
nodes, it keeps up to `edge_budget` (default 4000, capped at 50000),
favoring edges between higher-ranked nodes. Each edge gives the zero-based
source and target indexes in `nodes`, followed by the predicate's short name.

For example, two services with reciprocal links have degree two each.
With the above budget, `edges_of` counts both links and `edges_shown` counts
the one returned. The node counts `of` and `shown` compare eligible nodes
with those selected.

```json
{
  "nodes": [
    {"iri": "https://example.org/a", "label": "A", "type": "https://example.org/Service", "deg": 2},
    {"iri": "https://example.org/b", "label": "B", "type": "https://example.org/Service", "deg": 2}
  ],
  "edges": [[0, 1, "calls"]],
  "types": [{"iri": "https://example.org/Service", "label": "Service", "count": 2}],
  "truncated": {"shown": 2, "of": 2, "edges_shown": 1, "edges_of": 2},
  "stats": {"nodes": 2, "edges": 1}
}
```

### `POST /context`

Supply a string `query` to search IRIs and literal values by text. The
response contains `query`, `entities` and `summary`. The defaults are
`max_entities: 20` and `expand_links: true` (one hop), with up to 20 facts
per entity. This endpoint ignores `ppr_rerank`.

```bash
curl -s localhost:3030/context -X POST \
  -H "Content-Type: application/json" \
  -d '{"query": "traefik", "max_entities": 10}'
```

The `summary.embeddings` object reports provider configuration and vector
inventory, even for this text search.

```json
{ "configured": true, "embedded_entities": 2579 }
```

`configured: false` means no embedding provider is attached.
`embedded_entities` is the current vector inventory only. `0` with
`configured: true` usually means nothing is embedded yet (`quipu knot` does
not embed — run a backfill). It cannot prove the store was never embedded,
and a failed count is also reported as `0`. A positive count does not
guarantee that retrieval will find a given entity.

### `POST /unified_search`

Supply a string `query` and optionally an `embedding` array. Without an
explicit vector the server embeds the query if a provider is available.
It combines text and vector search when it has a vector and otherwise
uses text search. The response includes `results`, `count` and `summary`.
Results carry `source: "knowledge"`, a normalized score and `facts_capped`.

The configured `limit` defaults to 10 and is clamped to at least 1 and at
most the configured maximum (normally 1000). Other defaults are
`expand_links: true`, `max_facts_per_entity: 10` and `ppr_rerank: false`.
Enable `ppr_rerank` to rank text and linked candidates by Personalized
PageRank seeded at direct hits before truncation. Vector hits fill any
remaining slots, then the server sorts the combined results by score. See
[Embeddings and Semantic Search](../concepts/embeddings.md).

### `POST /ask`

Omit `name` or send `{"name":"list"}` to discover the catalog. The response
contains `queries`, `usage` and `truncated: false`. See also `quipu_ask` in the
[MCP tools reference](./mcp-tools.md).

To run a query, supply its `name` and optional `params` map. The server
validates and escapes parameters by type. Omitting `graph` or sending
`graph: null` keeps the stored dataset default, or ROOT when there is none.
To replace that default, supply one registered graph IRI, dataset IRI or
`urn:quipu:graph:root` in `graph`. An invalid or unknown graph or a non-null
`graphs`, `fork` or `include_kinds` selector returns HTTP 400 without fallback.

On a [split server](central-composed-reads.md#named-queries-on-a-split-server),
ROOT and local queries remain available. Queries that select routed graphs
require central reads and a full reader credential. An unbounded `GRAPH ?g`
returns HTTP 400 naming the affected query.

The result includes `query`, resolved `sparql`, `columns`, `rows`, `count` and
`truncated: false`. The response includes all evaluated rows, even when
the count exceeds `max_sparql_rows`. A template's `LIMIT` still constrains
selection. Consumers must enforce their own byte and row budgets.

```bash
curl -s localhost:3030/ask -X POST -H "Content-Type: application/json" \
  -d '{"name":"service_deps","params":{"entity":"http://example.org/traefik"}}'
```

### `POST /projections`

Read a current-state projection declared in `[[quipu.projections]]` (a key
predicate plus column predicates, kept current by the writer). A read
endpoint. Body `action`:

- `"list"`: the declared projections, what is installed, and `actions` (the
  actions this server supports).
- `"aggregate"` (default): `name`, optional `graph` (IRI; default graph if
  omitted) or `graphs` (1 to 4 IRIs answered from one snapshot), `key_in`
  (key values to keep), `where` (`{"<column or key>": [values]}`: columns are
  ANDed, one column's values are ORed, `null` matches a row with no value for
  that column, an empty list matches nothing), `group_by`, `since` and
  `until` (each `{"column": "<time column>", "at": "<RFC 3339>"}`; the window
  is `[since, until)`, inclusive at the start and exclusive at the end; each
  bound must be a whole second, and a non-zero fractional second is refused,
  although stored values with fractions are compared and bucketed correctly),
  `max_groups` (default 1000) and `certificate`. `group_by` is one dimension or a list of at most two; a
  dimension is `"key"`, a column, or `{"column": "<time column>", "bucket":
  "day"}`, the UTC calendar day computed from the instant (so offsets and
  fractional seconds land on the right day). Values are strings, integers or
  `{"iri": "..."}`; a column that is not declared refuses.
  Response: `total`, `groups` (`value`, `n`, `plain`, and `graph` when
  `graphs` was given), `truncated`, `multi_valued_rows`, `tx`. With two
  dimensions each group carries `values` and `plain` as lists in dimension
  order instead. `plain` is true only when the value is a plain string
  literal; a typed or language-tagged literal is shown by its lexical form
  with `plain: false`. A day is shown as `"YYYY-MM-DD"`. When the filters can
  match nothing (for example an empty `key_in`), the answer is returned
  without reading rows and omits `multi_valued_rows`.
  `certificate` is `{"class": "<IRI>", "unique": ["<column>", ...]}`. It adds
  counts over the whole `graph` from the same snapshot: `rows`, class
  `members`, `members_without_key`, `rows_without_class`, `key_not_plain`, `tx`
  and, per unique column, `missing`, `not_plain` and `duplicated`. It reports
  counts, not a verdict.
- `"rows"`: the entities the same scoping selects. Takes `name`, `graph` or
  `graphs`, `key_in`, `where`, `since`, `until`, `columns` (declared columns
  to return; all by default), `limit` (1 to 1000; the default is 1000) and
  `after`. Response: `rows` (`entity`, `graph`, `key`, `key_plain`, `columns`,
  `plain` per column, `multi`), `truncated`, `next_after` (only when
  truncated), `multi_valued_rows`, `tx`, from one read snapshot in a stable
  store order (not lexical IRI order). To page, send a truncated answer's
  `next_after` back as `after`; the next page starts strictly after that row.
  The cursor is `{"entity": "<IRI>", "graph": "<IRI>"}`. The server checks
  its shape, that the entity is a known term, and that the graph is in this
  listing's scope. It does not prove the cursor came from an earlier page, so
  treat a hand-made `after` as resuming from that position.
  Each page is its own snapshot: when a page's `tx` differs from the first
  page's, the store changed in between, and the client restarts rather than
  splicing. The exception is a projection declared with `validity = true`
  (off by default). Its pages also carry `validity`, an opaque token for the
  selected graphs, and pages with equal tokens read identical rows, so they
  splice even when their `tx` differs. A malformed explicit field (a `graph` that is not an IRI, a
  non-array `key_in`, a `since` or `until` without `column` and `at`, a
  non-integer number in `key_in` or `where`, a `limit` outside 1 to 1000, an
  `after` without string `entity` and `graph` fields, or one naming an
  unknown entity or an out-of-scope graph) is refused; it never falls back to the
  default for an omitted field.
  With the flag enabled, `aggregate` also returns `validity` from the same
  snapshot as its counts and `tx`, including for empty results. Compare tokens
  only for the same store, projection and ordered graph list. Equal tokens
  let a client combine aggregates and pages across transactions. If any token
  is missing or differs, repeat the full read. The proof excludes optional
  certificate counts, which also depend on facts outside the projection.
- `"validity"`: the cheap check before reusing held pages. Takes `name` and
  `graph` or `graphs`. Response: `validity` (the token a `rows` page from
  this projection would carry now, or `null` when the declaration does not
  set `validity = true` or the counter table, epoch or a populated graph’s
  counter is missing) and `tx`, from one read snapshot. An unchanged token
  means no write has touched a projected predicate in those graphs, and no
  rebuild has run. The token covers whole graphs, whatever filters a page
  used, so a change it reports may not have touched a held row. An equal
  token is never issued for different rows. Each matching fact
  write adds one counter upsert per enabled projection in the same transaction.
  A set-based freeze adds just one upsert per enabled projection for the
  deleted graph, independent of the number of facts.
  Nothing is retained between requests. Design:
  `docs/design/projection-page-validity.md`.
- `"summary"`: a maintained project summary, for a board client that needs
  counts by several dimensions at once (status, type, priority, assignee)
  plus named counts such as "ready". Takes `name`, `graph`, `where` (base
  filters applied to everything), `dimensions` (up to 8 column names or
  `"key"`, each grouped separately), `counts` (up to 8 entries of
  `{"<name>": {"<column>": [values]}}`, each ANDed with the base `where`; a
  column the base `where` already filters is refused), `max_groups` (per
  dimension; default 1000) and the optional `certificate` that `aggregate`
  takes. `graphs`, `key_in`, `since`, `until`, `group_by` and `after` are
  refused, as are a dimension listed twice, a count with an empty filter
  (the unfiltered count is `total`), a repeated count name, and a count name
  that is not 1 to 48 characters of `[a-z0-9_]`. At least one dimension or
  count is required.
  Response: `total`, `dimensions` (`{"<dim>": {"groups", "truncated"}}`,
  groups shaped as in `aggregate`), `counts` (`{"<name>": n}`),
  `multi_valued_rows`, `certificate` when asked, `tx`, and `freshness`:
  `{"maintained": "in-write-transaction", "snapshot": "single", "as_of_tx",
  "as_of", "cached": false}`. Every part comes from one read snapshot, so an
  untruncated dimension's group counts sum to `total` and the certificate
  names the same `tx`. Every count is an index read over the projection
  table, which the writing transaction keeps current, so the answer is as
  fresh as `as_of_tx` and nothing is cached between calls. A named count can
  only use declared columns: "ready" is whatever the projection can express
  (for example `{"key": ["open"], "blocked_by": [null]}` over a
  `blocked_by` column); a relation the projection does not carry cannot be
  counted.
  Read cost: the summary runs a fixed number of counting statements. The
  total and each named count take two, and each dimension takes three. A
  certificate adds five, plus three per `unique` column. Each statement reads only the
  projection rows of the selected `graph`. The cost is therefore linear in
  that graph's projected rows (and, with a certificate, its class members). It
  is not constant, and it does not depend on other graphs or on facts the
  projection does not carry. The statement counts above are the usual case;
  a filter that can match nothing, or a certificate class with no members,
  short-circuits some of them. As an illustration, a test fixture measured a
  summary with four dimensions and one count at about 90 SQLite VM
  instructions per row, or 180 per row with a certificate. Treat those figures
  as fixture measurements, not constants for your data. Adding 2,000 rows to another graph and 800 unprojected facts to
  the same graph left the cost exactly unchanged.
  `src/store/projections_summary_cost_tests.rs` pins these bounds.

A projection that is not installed at its declared definition refuses rather
than answer stale.

A declared column with `equals = "<string>"` is a presence column: it holds
`1` when the entity currently has exactly that plain string for the column's
predicate, among however many values, and no value otherwise. An ordinary
column holds only the latest value, so it cannot answer "has this keyword";
filter a presence column with `[1]` or `[null]`. Equality is exact (no case
folding), and a presence column cannot also be a time column.

```bash
curl -s localhost:3030/projections -X POST -H "Content-Type: application/json" \
  -d '{"name":"board","graph":"http://example.org/board","key_in":["open"],"group_by":"priority"}'

# Items assigned to one person at priority 1 or 2, grouped by status
curl -s localhost:3030/projections -X POST -H "Content-Type: application/json" \
  -d '{"name":"board","where":{"assignee":["alice"],"priority":[1,2]},"group_by":"key"}'

# Items closed per UTC day in October, by priority
curl -s localhost:3030/projections -X POST -H "Content-Type: application/json" \
  -d '{"name":"board","since":{"column":"closed","at":"2026-10-01T00:00:00Z"},"until":{"column":"closed","at":"2026-11-01T00:00:00Z"},"group_by":[{"column":"closed","bucket":"day"},"priority"]}'

# One snapshot's board summary: by status, type, priority and assignee, plus
# a ready count, certified against the item class
curl -s localhost:3030/projections -X POST -H "Content-Type: application/json" \
  -d '{"action":"summary","name":"board","graph":"http://example.org/board","dimensions":["key","type","priority","assignee"],"counts":{"ready":{"key":["open"],"blocked_by":[null]}},"certificate":{"class":"http://example.org/Item","unique":["identifier"]}}'

# The open items themselves, in two graphs at once
curl -s localhost:3030/projections -X POST -H "Content-Type: application/json" \
  -d '{"action":"rows","name":"board","graphs":["http://example.org/a","http://example.org/b"],"key_in":["open"],"columns":["priority"]}'
```

### `POST /search_nodes`

Search entities by natural-language query (text matching). Body: `query`,
optional `group_ids`, `max_results`, `entity_type_filter`, `verbose`. IRIs are
compacted to prefixed names by default; `verbose: true` returns full IRIs.

### `POST /search_facts`

Search relationships/edges by natural-language query. Body: `query`, optional
`group_ids`, `max_results`, `verbose` (as for `/search_nodes`).

### `POST /search/nodes`

Graphiti-compatible node search (mirrors Graphiti's `search_nodes` shape).

The optional `group_ids` filter matches direct group labels or episode provenance
in ROOT. It recognizes the configured vocabulary, the legacy vocabulary, and
`https://scbrown.github.io/quechua/ns#groupId`; unrelated predicates with the same
local name do not match. This is a provenance filter, not an access boundary.
Results include distinct `group_ids` and retain scalar `group_id` when exactly
one group is known. Property keys use the local name for both slash and hash IRIs.

### `POST /episodes/complete`

Graphiti-compatible flat episode ingestion. Body: `name`, optional
`episode_body`, `group_id`, `source_description`. The server stamps the
episode with the current time. A `timestamp` field from the Graphiti shape is
ignored, so a client cannot backdate the activity.

### `POST /impact`

Impact analysis: walk downstream from an entity, optionally counterfactual.
Body: `entity`, optional `remove` (default `false`), `hops` (default 5),
`predicates`, `timestamp`,
`rank_by_ppr` (default `false`; orders the reached set by Personalized
PageRank seeded at the entity and adds a `ppr` score per entry).

### `POST /path/cone`

Golden paths: the provenance cone of a trajectory — which steps did its
falsifier-gated verified result depend on? Read-only. Body: `trajectory` (the
Trajectory IRI, required), optional `via` (array of derivation predicate IRIs
walked in addition to `verifiedBy`, which is always followed), `hops` (walk
depth, default 8), `base_ns` (vocabulary namespace override; defaults to the
store's configured `base_ns`).

```bash
curl -s localhost:3030/path/cone -X POST \
  -H 'Content-Type: application/json' \
  -d '{"trajectory": "http://example.org/traj/42", "hops": 6}'
```

Returns the cone report: the trajectory, the hop bound, the verifications it
was checked against, and one entry per step carrying `iri`, `order`, `verdict`
(`InCone` / `OutOfCone` / `CannotEvaluate`) and the human-readable `reason`.
Refuses a trajectory with no steps or no falsifier-gated verification.

### `POST /path/backtest`

Golden paths: replay a pruned candidate (the exemplar trajectory minus omitted
steps) over recorded history — which past trajectories sharing a work-item
topic would have conformed under `gp-grammar/1`, and how did their work items
close? Read-only. Body: `exemplar` (the exemplar Trajectory IRI, required),
optional `omit` (array of step IRIs the candidate omits), `base_ns`.

```bash
curl -s localhost:3030/path/backtest -X POST \
  -H 'Content-Type: application/json' \
  -d '{"exemplar": "http://example.org/traj/42",
       "omit": ["http://example.org/step/3"]}'
```

Returns the backtest report: the exemplar, the grammar, the matched topics, one
row per replayed trajectory, and the conformer/deviator completion counts with
an explicit `cannot_evaluate` tally — 0 matches and "nothing measurable" are
never reported as the same thing. It refuses an exemplar with no steps, a
kept step with no recorded signature (no action kind), a candidate that is
empty after omissions, and an exemplar whose work item records no topic to
bound the replayed population.

### `POST /propose`

Submit a schema-evolution proposal. Body: `kind`, `target`, `diff`, `proposer`,
optional `rationale`, `trigger_ref`, `migration`, `timestamp`. `migration`
is a data-migration program run when the proposal is accepted; see
[Schema Evolution](../concepts/schema-evolution.md#data-migrations).

### `POST /proposals`

List schema-evolution proposals. Body: optional `status`
(`pending`/`accepted`/`rejected`). Returns `proposals` and `count`. Set
`plan: true` to preview the effect of each pending proposal. Otherwise
`plan` is null, as it is for decided proposals. Both listing and acceptance
accept `risk_threshold` (integer 0–100, default 40 unless configured by
`QUIPU_PROPOSAL_RISK_THRESHOLD`).

### `POST /proposal/accept`

Preview with `{"id":1,"dry_run":true}` to receive a dry-run report without
accepting the proposal. The optional `limit` defaults to 50 and caps at
1000. A preview requires no `decided_by`.

To accept a pending proposal, supply `id` and `decided_by`, with optional
`note` and `timestamp`. A score above `risk_threshold` or an undetermined
plan leaves the proposal pending unless you send `accept_risk: true` with
a nonblank `risk_reason`. The decision note records the override. A proposal
carrying a migration runs it in the same transaction and the response adds
`migration_source` and `migration_tx`.

If another loaded shape set has byte-identical Turtle, acceptance and dry
run return its name in `reused_set`. Acceptance records the name in the
decision note and skips the shape load. Any migration still runs. If the
target already holds different Turtle, reuse is refused and the proposal
stays pending.

### `POST /proposal/reject`

Reject a pending proposal. Body: `id`, `decided_by` and `note` (all required;
`note` is the rejection reason), optional `timestamp`.

### `POST /entity_history`

Without an explicit graph, return retained **ROOT-only** fact history for an entity.
An empty ROOT result says nothing about that entity's named-graph history.
Send only `iri` as a string. Sending `entity` instead yields an error
containing `missing 'iri' parameter`. An unknown term yields
`entity not found: <iri>`. Adding `source_store_id` without
`graph` is an error. Any `graph` key selects qualified history, where a null
graph or missing source identity is an error.

```bash
curl -s localhost:3030/entity_history -X POST -H "Content-Type: application/json" \
  -d '{"iri": "http://example.org/svc"}'
```

The response includes `iri`, `count` and a `history` array. Each entry carries
`op` (`assert` or `retract`), `predicate`, `value`, `valid_from`, `valid_to`
and `tx`. Use `tx` with `/transactions` in the same file. Transaction IDs
are local to each store.

#### Qualified retained MAIN history

First require `quipu-entity-history/main-v1` in `/version.read_contracts`.
Supply an absolute subject `iri` (up to 8192 bytes) known to MAIN, a
committed named `graph` IRI and the expected `source_store_id` from trusted
MAIN metadata. Replace the placeholder below with that persistent
store identity. Unknown fields, wrong identities, missing registration,
ROOT, datasets, overlays, frozen graphs and ambiguous composed term aliases
cause the request to fail without falling back to another source.

```json
{
  "iri": "https://example.org/item/one",
  "graph": "https://example.org/project/board",
  "source_store_id": "<expected-main-store-id>"
}
```

The response contains `schema`, exact `iri` and `graph`, `history`, `count`,
and `source_receipt`. Each history entry carries a `qualified_tx` with provider
`main`, persistent source lineage, current generation and file-local transaction
ID (`local_tx`). The `transaction` object holds `timestamp`, `actor` and
`source`. Entries also include `authenticated`, `declared` and `provenance`. Values carry explicit types: integer lexical strings,
IEEE float64 bits, hex bytes, full IRI references, strings, booleans, and
language/datatype literals preserve their original representation.

`source_receipt.complete` means every retained MAIN physical row in this exact
subject/graph/range was returned. It does **not** mean continuous historical
coverage. The receipt says `continuous_history: false` and
`historical_policy_proof: false`, names excluded attachment aliases, and binds
the current connection incarnation, graph/policy generation, source head and
retained transaction-log floor. It never reads attached fact tables or claims
their history. Current graph label floors still apply. The scope remains
owner-only when scoped read authorization is enabled.

Optional `since_tx` (exclusive) and `until_tx` (inclusive) require the previously
observed `expected_generation`. Reopen/remount, policy, graph metadata or retained
log-floor changes invalidate that generation. Use committed local transaction
IDs within the retained range. For `since_tx` you can also use one less than
`retained_log_min_tx` to include the first retained transaction.
For a subject too large for one response, bootstrap with `observation_only: true`.
That metadata-only response has the distinct schema
`quipu-entity-history/observation-v1` and returns `generation`,
`observed_head_tx` and `retained_log_min_tx` without rows, count or a
completeness claim. Omit transaction bounds from the observation request.
Copy `generation` into `expected_generation` for subsequent range requests.
The observation grants no history access.
A range is read through whichever index the planner's bounded probes (each
capped at 65,536 rows) show to hold fewer candidate rows. That choice is a
heuristic, not a guarantee of the smallest path. A narrow
transaction window over a subject with hundreds of thousands of rows reads only
the facts in that window, so such a subject can be paged inside the read budget.
The window sizes that fit depend on how many facts each transaction writes.

Defaults are 1000 entries and 1 MiB; `max_entries` and `max_bytes` may select
positive caps up to 10000 entries and 4 MiB. Overflow, an expired request or the
one-second SQLite read budget refuses the whole response, never partial success.
History reads reject signed-write attestations before acquiring a non-settling
canonical handle, so reading does not spend a write nonce. Neither retained
declarations nor this receipt authenticate a physical host. This contract does
not include comment-child entities automatically or certify that a reconstructed
seed version is complete across archived providers.

### Owner-qualified history on routed stores

With central composed reads enabled, `GET /transactions?qualified=true` opts
into listing the legacy owner and every routed owner. Entries carry `store_id`,
`log_epoch` and `local_tx` instead of scalar `id`, plus the usual timestamp, actor, source and provenance.
Owner logs merge by their next timestamp (ties use store identity), preserving
each owner's commit order. Pages default to 1000; `limit` clamps to 1–10000.

The response includes `next_cursor`: a vector of
`{store_id, log_epoch, local_tx}` objects, one per physical owner. Send its JSON
as the URL-encoded `cursor` parameter to resume after each coordinate; `cursor`
alone also selects qualified mode. Use `qualified=true` without a cursor for the
first page. In qualified mode, scalar `since`, unknown owners, stale epochs,
duplicate, negative or future coordinates and incomplete vectors return an
explicit 400.

The native MCP tool `quipu_transactions` exposes the same `qualified` boolean
and `cursor` string; pass the JSON-encoded `next_cursor` vector as that string.

For a single-owner historical `POST /query`, use an explicit dataset and a
qualified `tx` object:

```json
{
  "query": "SELECT ?s FROM <urn:project> WHERE { ?s ?p ?o }",
  "tx": {"store_id": "owner-id", "log_epoch": "epoch-id", "local_tx": 4}
}
```

Every graph read must belong to that owner. Cross-owner pins, unknown owners,
stale epochs and future transactions return an explicit 400. Only that owner's
file is captured and queried. The same current bearer authority as central
queries is required and rechecked before publication. Unavailable owners return
503, never an empty log. Non-composed feeds and scalar historical queries retain
their existing response bytes and semantics.

### `GET /transactions`

List transactions in the legacy store, oldest first. The parameters and response
below remain unchanged even with central composed reads enabled: no parameters,
`since`, `limit`, or `qualified=false` keep the legacy log and response bytes.
Only an explicit `cursor` or `qualified=true` selects the owner-qualified API
above on routed stores. A cursor selects qualified mode even with
`qualified=false`; combining qualified mode with `since` is refused. On a
server without the central composed-read service, the qualified fields select
nothing: the request falls through to the scalar listing below.

| Param | Effect |
|---|---|
| *(none)* | the whole log |
| `since=<tx>` | only transactions **newer** than `<tx>` — the poller's cursor, so a watermarked poll is O(new) rather than O(log). Without `limit`, at most **1000** are returned |
| `limit=<n>` | clamped to `1..=10_000` (default 1000 whenever `since` or `limit` is given); **applies from the start of the log**, not the end |

There is no `offset`. Passing `limit` alone therefore returns the *oldest* N — on a
38k-transaction store, `?limit=40000` hands back transactions 1–10000 and nothing
recent. To look up a specific transaction, use `?since=<tx-1>&limit=1`, and check
the returned `id`: transaction IDs can have gaps. The response is
`{"transactions": [...], "count": n}`.

Each entry is `{id, timestamp, actor, source, authenticated, declared, provenance}`.
`authenticated` is null when local credential evidence is absent; otherwise it
contains `principal`, `credential_id` (null for a shared bearer), and
`auth_class`: `named_bearer`, `legacy_shared_bearer`, `scoped_named_bearer` (a
scoped writer credential) or `attested_session` (a signed write). It is separate
from declared fields. `source` identifies the write path:
`episode:<name>` (`/episode`), `retract-episode:<name>` (`/episode/retract`), and
for `/knot`, `/set` and `/retract` the caller-supplied `source`, or without one
`<endpoint>:<actor>` (`knot:…`, `set:…`, `retract:…`; `<endpoint>:anonymous` with
no actor). A `/knot` snapshot write is `snapshot:<key>`. Supply `actor` and
`source` for source provenance; authenticated
credential evidence does not reconstruct a missing source or historical actor.

`declared` is the committed request's caller-declared `agent`, `harness`, `host`,
`session` and `model` headers. A newly written value is stored only when it is
printable ASCII of at most 128 characters with a non-space character; missing,
blank, non-ASCII or oversized values are omitted. (Rows written before that cap
may hold values up to 1024 bytes and still read back.) `host` and `session` read
as `"redacted"` for an anonymous or legacy shared-bearer reader; a named bearer
or attested session sees them. It is null for a transaction without
retained declarations, including older stores. An empty object means the
request context existed but supplied no accepted values. These declarations
commit or roll back with the fact transaction; they are never authenticated
host or session evidence. Verified agent/session credit does not invent missing
header values. A scalar transaction ID remains local to its store. Named-graph
entity history is a separate API; the composed cursor above qualifies each
owner's local position without inventing a cross-owner historical snapshot.

`provenance` is computed on read from the same rules as the write metric:
`effective` and `superseded` maps of `{value, basis}` entries (`basis` is
`attested` or `declared`), `completeness`, and `state` (`observed`,
`unknown-no-row` or `unknown-no-table`). For an `attested_session` write, the
verified principal and binding session are the effective `agent` and `session`;
a declared `agent` or `session` on the same transaction appears only under
`superseded`. The same `host` / `session` redaction applies.

### `POST /embed_backfill`

Re-embed **every** entity with current ROOT facts, replacing vectors that
already exist. It takes no body and is not bounded per call; for a bounded pass use
`/embed_backfill_graph` or `/embed_refresh`. Success returns
`{"status": "ok", "entities_embedded", "stale_retries"}`. Without an embedding
provider it returns HTTP 200 with `{"status": "error", "error"}`; the
`--embed-backfill` startup flag instead exits non-zero rather than serving
without the capability it was asked for.

### `POST /embed_backfill_graph`

Embed up to `max_entities` (default 256, clamped to 1-2000) entities of one
registered named graph that have no current vector. Body:
`{"graph": "<IRI>", "max_entities": N}`. Returns `entities_embedded`,
`remaining` (still un-vectored in that graph) and `stale_skipped` (entities
edited during the call, left for the next one). An unknown graph is refused.

Each call is deliberately bounded: pace repeated calls and watch server memory
between them rather than draining a large graph in one pass. Entities that
exist only in named graphs are embedded from their named-graph facts, and they
are searchable with `graph: "<IRI>"` on [`/search`](#post-search). Unscoped
search follows the store's default search scope.

### `POST /embed_refresh`

For each selected entity with an existing vector, refresh also rebuilds its
current entity keyword documents when the keyword index is initialized.
`would_change` / `changed` count entities needing either vector text or keyword
document repair. A dry run performs neither inference nor index writes.

Re-embed EXISTING vectors whose stored text no longer matches what the current
entity text builder produces, for example after a builder change such as
keeping every comment of the newest comment transaction. Entities whose vector
text and keyword documents already match are left alone; entities with no current vector are
skipped (the backfill routes fill those). Body, one selection form:

- `{"entities": ["<IRI>", ...]}` examines exactly these (at most 256; a longer
  list is refused, not truncated). Unknown IRIs come back in
  `unknown_entities`.
- `{"after": N}` (default `0`) walks entities holding a current vector with an
  id greater than `N`, in id order.

`max_entities` (default and maximum 256) bounds the entities examined per
call. `dry_run` **defaults to `true`**: the call reports `would_change`
without embedding or writing anything. Pass `"dry_run": false` to re-embed;
the response then reports `changed`. Both forms also return `examined`,
`unchanged`, `missing_skipped`, `empty_skipped`, `stale_skipped` (text or
vector changed during the call, left for a later call) and `next_cursor`
(pass it as `after` to resume; `null` when the walk is done).

A refresh supersedes rather than overwrites: the old vector row is closed and
the new one is written, both stamped with the same ISO-8601 instant, so
temporal search at an earlier time still sees the old text. Entity snapshots
are taken under the writer lock in batches of 32, embedded outside it, and
rechecked before apply, like `/embed_backfill_graph`. Pace repeated calls.

### `GET /preview/{iri}`

Return a preview rendering of an entity by IRI.

## Service Metadata

### `GET /version`

What build is actually running: `{"version", "git_sha", "git_dirty",
"features", "read_contracts", "write_contracts", "routed_update_completion"}`. The git SHA is the field that matters for "is the fix
deployed?" — a semantic version does not move when a fix lands. `features`
maps every declared Cargo feature to whether this binary compiled it in.
`read_contracts` and `write_contracts` list the versioned contracts this build
recognizes. `routed_update_completion` describes
[durable write IDs on routed updates](#durable-write-ids-on-routed-updates).

### `GET /metrics`

Prometheus scrape endpoint (`text/plain; version=0.0.4`). Request counters
come from the middleware. Graph-size gauges use a per-store snapshot: a single
background task scans the live root graph at startup and again five minutes
after each refresh completes. Scrapes neither acquire database connections nor
trigger scans. WAL size still comes from a current filesystem metadata read.

Legacy search phase costs are exported as `quipu_search_phase_seconds{phase}` with
exactly six labels: `embedding`, `vector`, `keyword`, `ranking`, `hydration`,
and `serialization`. Each legacy HTTP `/search` accumulates one observation per phase
that ran, including early errors. Repeated work and parallel shard work are
summed within the request; these are work durations, not an additive wall-clock
breakdown. Samples appear when all owned work finishes, including shard workers
that outlive a timeout. Skipped phases have no sample; zero-count series are
exported from startup. Library/CLI calls and other HTTP endpoints are excluded.

The boundaries are provider embedding; vector lookup with candidate filtering
and vector metadata; full-text lookup with lexical filtering; deduplication,
content ranking and fusion; surviving-hit graph reads and result construction;
and final HTTP JSON encoding. Scope preparation, reader acquisition, admission
wait and network transmission are outside these six phases. Retrieval backends
may hydrate their own candidate metadata inside lookup; the `hydration` phase
covers the subsequent result-building graph reads. No query, entity, graph,
client or request identifier becomes a label.

Keyword retrieval streams FTS5's weighted rank order. It evaluates candidate
text and snippets as rows are consumed, and retains only the requested number
of distinct entities. Equal-score cutoff rows are still inspected to preserve
entity-id and fact-rowid tie ordering. Graph, valid-time and provenance filters
apply before the cutoff; a narrow scope is never limited by an unfiltered
top-N pool.

Use a one-hour window at low traffic. Compare total phase work first to identify
the dominant cost, then inspect its per-request p95:

```promql
sum by (phase) (increase(quipu_search_phase_seconds_sum[1h]))

histogram_quantile(0.95,
  sum by (phase, le) (rate(quipu_search_phase_seconds_bucket[1h])))
```

The existing endpoint histogram remains the end-to-end latency measure:

```promql
histogram_quantile(0.95,
  sum by (le) (rate(quipu_http_request_duration_seconds_bucket{endpoint="/search"}[1h])))
```

`quipu_search_request_duration_seconds{shards}` splits that same end-to-end
duration by the number of graph shards the request planned. It has exactly
four labels: `1`, `2`, `3+` and `unknown`. Each legacy HTTP `/search` is observed once,
at the same point and with the same duration as the endpoint histogram, so the
four `_count` series plus the [strict neighborhood](neighborhood-search.md#timing)
request count sum to
`quipu_http_request_duration_seconds_count{endpoint="/search"}`. The count is
the plan, recorded before any shard runs. Partial results, shard timeouts and
whole-request timeouts keep it. `unknown` covers requests refused before
planning (validation, admission or authentication) and execution paths that do
not plan shards (in-memory stores, anchor, structured or filtered searches, or
parallel search disabled). With read processes enabled, the primary counts
the worker's plan using the full proxy duration. A cancellation or transport
failure before the worker returns its plan counts as `unknown`.
Single-shard requests use the request budget rather
than the shard budget, so compare `1` with `2` and `3+` rather than pooling
them. No graph, caller or query identifier becomes a label.

```promql
histogram_quantile(0.95,
  sum by (shards, le) (rate(quipu_search_request_duration_seconds_bucket[1h])))

histogram_quantile(0.99,
  sum by (shards, le) (rate(quipu_search_request_duration_seconds_bucket[1h])))

sum by (shards) (increase(quipu_search_request_duration_seconds_count[1h]))
```

Three process-wide counters show whether a multi-graph search was complete and
whether its graphs shared one lexical ranking scan. A search can return HTTP
200 with graphs missing.

- `quipu_search_graph_outcomes_total{outcome}`: each planned graph's final
  status, `complete`, `timeout`, `capacity`, `busy`, `unavailable` or `error`.
  Searches planned for one graph, or refused for invalid input, are not counted.
- `quipu_search_rank_attachments_total{result}`: graph workers that `attached`
  to the request's shared scan or were `refused`. A refused worker ranks
  independently. A worker can be refused if a commit lands between its
  version check and snapshot attachment, or if it cannot verify its snapshot.
  Later workers can share a new scan for the new version.
- `quipu_search_rank_scans_total{kind}`: `shared` and `independent` ranking
  scans started by those workers. One shared scan serves many graphs, while
  each independent scan serves one.

The last two count only searches that can share a scan: current keyword
ranking, alone or in a hybrid search, over several graphs of one database.
Historical searches (`valid_at`) and searches filtered by `entity_type`,
`group_ids` or `fields` rank
each graph separately, so they are not counted. Searches without keyword
ranking, such as semantic searches or a hybrid search with `alpha` 1, are not
counted either.

Independent scans alone do not show that a commit interrupted sharing. An
attached worker also ranks independently when the shared scan fails. Use
`refused` for workers that could not share, and remember that it includes
workers that could not verify the database version. With read processes
enabled, these counters stay in the worker process that ran the search. No
graph, caller or query text becomes a label.

```promql
sum by (outcome) (increase(quipu_search_graph_outcomes_total[1h]))

sum by (kind) (increase(quipu_search_rank_scans_total[1h]))
```

Resolution label-cache counters distinguish full scans from snapshot reuse:

- `quipu_resolution_label_index_total{outcome}`: `hit`, `catch_up`,
  `scan_cold`, `scan_uncertified`, `scan_disabled`, `scan_in_transaction`,
  or `scan_key_error`.
- `quipu_resolution_label_warm_total{outcome}`: `current`, `published`,
  or `discarded` (the store changed during the scan).
- `quipu_resolution_label_cache_cleared_total{reason}`: `unknown_effects`,
  `not_cacheable`, `not_predecessor`, `same_as`, or `error`.

These process-wide counters reset on restart. Lookups include internal label-index
users, not only HTTP `/resolve` calls; clears count invalidation paths, not all
commits or cache misses. Correlate their increases with request latency and
traffic volume before attributing slow requests to cache invalidation.

`quipu_prefix_warm_total{outcome}` counts how the startup replay of the shape
history ended: `ready`, `late` (the server started before it finished) or
`failed`. Each server start adds one. See
[Prefix bindings before serving](read-concurrency.md#prefix-bindings-before-serving).

`quipu_root_live_assertion_rows` counts physical assertion rows in ROOT with
`op=1 AND valid_to IS NULL`. It includes repeated assertions, excludes closed
or retracted rows and all named graphs, and does not deduplicate equivalent
term encodings. `quipu_graph_facts` remains an equal-valued compatibility alias
with explicit HELP text. Neither is the distinct-triple count returned by
`GET /stats` as `root_live_triples` (legacy `facts`). Existing dashboards can
keep the alias while migrating to the metric that names its unit.

`quipu_http_requests_started_total` counts HTTP arrivals before handler dispatch,
including pending requests, cancelled requests and metrics scrapes. It has no
labels and resets when the process restarts. Use it to measure arrival rate:
`quipu_http_requests_total` and `quipu_http_client_requests_total` count terminal
request observations, including dropped request futures with synthetic status
499. Endpoint histograms and client-duration counters include elapsed time until
that drop. `quipu_http_requests_cancelled_total{client,endpoint}` separately
counts dropped futures; its client budget is 31 named callers plus `other`, and
endpoint labels use route templates. Low terminal rates alone do not establish
low traffic.

`quipu_http_auth_refusals_total{client,endpoint,method,expected_probe}` counts
completed HTTP 401 responses, including protected GET requests. Observed
successful requests initialize the corresponding counter at zero. Methods
are bounded to GET, POST, HEAD and OTHER; routes use templates and caller
overflow folds into `other`. `expected_probe` is operational attribution,
not an authenticated identity: it is true for the designated link-check GET
caller and the designated negative-auth POST caller on `/episode` or `/shapes`.
Exclude these controls when measuring unexpected authentication failures,
and retain a separate check that the metric is being scraped. A newly seen
counter can start above zero, so an increase-only alert may miss its first
refusal.

Before the first successful refresh, graph-size gauges are omitted and
`quipu_graph_counts_ready` is zero. A failed refresh retains the last successful
snapshot and increments `quipu_graph_counts_refresh_failures_total`; it never
substitutes zero counts. `quipu_graph_counts_age_seconds` and
`quipu_graph_counts_last_success_timestamp_seconds` expose stale data, while
`quipu_graph_counts_refresh_duration_seconds` includes the last attempt's
connection wait and scan time. On pooled stores, graph counts and registry
digest scans share one additional read-only SQLite connection. Signed requests
use another for local session verification so graph scans cannot block it.
If either connection fails to open, the server logs the failure and uses the
ordinary read path for that work. These freshness signals must be considered when consuming
the graph-size gauges: a successful HTTP scrape alone does not prove fresh counts.

Caller attribution uses the normalized `X-Quipu-Client` header (falling back
to `User-Agent`, then `unattributed`) and is capped at 32 identities; overflow
folds into `other` rather than creating unbounded Prometheus cardinality:

- `quipu_http_client_requests_total{client,task,endpoint,outcome}` — terminal request count;
- `quipu_http_client_request_seconds_total{client,task,endpoint}` — wall time;
- `quipu_store_wait_seconds_total{client,endpoint}` — time waiting to acquire a
  store connection;
- `quipu_store_held_seconds_total{client,endpoint}` — store capacity consumed.

HTTP request counters, summed request durations, and caller duration histograms
reserve 31 named callers plus `other`. When a new caller arrives at capacity,
the least recently observed holder idle for at least 30 minutes yields its slot.
Its accumulated observations move to `other`, preserving totals while removing
the retired series. Transfers appear as increases in `other`; use
`quipu_http_requests_total` for traffic rates across eviction boundaries rather
than summing increases of retired and overflow series. A returning caller starts
a new named counter baseline.
This is a bound on currently exported identities; historical names can remain
in the scraping server's retention. Store-lock and other attribution registries
retain their independent budgets and do not use this idle eviction policy.

When a terminal HTTP request folds into `other`, stderr emits a structured
`http_client_overflow` event with `client` (the normalized declared name),
`bucket`, and `timestamp`. Diagnostics retain at most 64 names, emit each name
at most once per minute, and emit at most 64 events in any rolling minute.
Names beyond that diagnostic budget are suppressed until capacity returns.
The existing `request_complete` logs also retain the normalized caller for each
request, independently of the metric bucket. Caller headers are cooperative
attribution, never authenticated identities.

The request counter's `outcome` has six fixed classes: `ok` (1xx–3xx,
including protocol upgrades and redirects), `timeout` (408), `client_closed`
(499, including dropped request futures), `client_error` (other 4xx),
`unavailable` (503), and `server_error` (other 5xx or invalid status values).
Each completion counts once. Every observed client/task/route identity exports
all six outcomes, including zeros, so a later first failure has a counter baseline.
This adds at most six series per existing client/task/route identity. Duration
metrics keep their existing labels. Sum without `outcome` to retain aggregate
counts; use, for example,
`sum by (client, outcome) (increase(quipu_http_client_requests_total{outcome=~"timeout|client_closed|unavailable"}[15m]))`
to attribute failed requests. Raw statuses remain on `quipu_http_requests_total`.

For reads the store is a read-pool connection. For writes (`/update` and the
generic write tools such as `/set`, labelled by route template) it is the single
writer mutex, so a write's `wait` is time spent behind other writers. Writes do
not enter the per-client `quipu_store_held_seconds` histogram, which describes
read-pool holds only. `/knot`, `/import/promote` and `/episode` record no writer
time yet. Each instrumented write (the paths above, not every write route)
also logs one `write_observation` or `update_observation` line with its wait,
held, and SHACL write-gate phase timings. Separately, explicit writer-lock
holds are counted by `quipu_writer_lock_held_seconds_total` and
`quipu_writer_lock_acquisitions_total{endpoint,client}`, which exclude
acquisition wait, pooled reads and post-unlock work.

Servers with the reactive reasoner time their post-commit observers on every
write route, `/episode` included:

- `quipu_reactive_reasoner_seconds` is a histogram of Datalog reasoner time;
- `quipu_reactive_owl_seconds` is the same for reactive OWL materialization;
- `quipu_reactive_rule_wakes_total{rule}` counts how often a write selected a
  rule for re-evaluation;
- `quipu_reactive_rule_skips_total{rule}` counts wakes that could derive
  nothing: the head names an IRI the store has never seen, the rule has an
  unsupported shape, or an earlier rule failed first;
- `quipu_reactive_rule_failures_total{rule}` counts wakes that returned an error.

Each observation covers one committed transaction, and a request can commit
several. An observer's own writes notify the observers again; that time counts
for the nested observer only, so the two histograms can be added. The histograms
have no labels. The counters have `rule` only, with at most 64 values: a rule id
that is not 1 to 64 letters, digits, `.`, `_` or `-` (for example an IRI, which
is the default when `rule:id` is absent), and every id past the limit, count as
`other`. Loaded rules export zeros before their first wake.

This query is the number of writes in ten minutes whose reasoner time was above
100 ms, and alerts when compared with `> 0`:

```promql
sum(increase(quipu_reactive_reasoner_seconds_count[10m]))
  - sum(increase(quipu_reactive_reasoner_seconds_bucket{le="0.1"}[10m]))
```

The `write_observation_end`, `write_observation` and `update_observation` log
lines carry the same split for their request in an `observers` object, keyed by
`datalog` and `owl`: `elapsed_ms`, `asserted`, `retracted`, `rules_woken`,
`rules_skipped` and `rules_failed`. A graph-routed update has no observers and
no such field. `scripts/reactive-observer-log.py` reads a server log on stdin
and prints percentiles for the `hooks` stage and for each observer.

For write-side traffic, `quipu_http_agent_write_requests_total{client,agent,endpoint}`
counts each completed or cancelled request to `/episode`, `/knot` or `/update`
once, including failed requests. It counts requests, not committed mutations.
To split the last hour of update requests by declared agent, use

```promql
sum by (agent) (increase(quipu_http_agent_write_requests_total{client="seeds",endpoint="/update"}[1h]))
```

The `agent` label follows the same rules as the `/query` agent metrics below:
`X-Quipu-Agent-Class` when usable, otherwise `X-Quipu-Agent`, normalised like
the client label. A missing or unusable value is `undeclared`. These
declarations are unauthenticated. The counter keeps its own budget of 32
clients and 32 agents, each folding into `other` past its cap. Every observed
client and agent pair exports all three routes, including zeros, so the upper
bound is 32 × 32 × 3 = 3,072 series per process. Neither task nor outcome
multiplies this counter.

`/query` load is also counted by the caller's DECLARED `X-Quipu-Agent`, so a
read-heavy client such as `seeds` can be split by the crew member it acts for.
The value is caller-declared and unauthenticated. It is normalised like the
client label and capped at 32 agents; a missing or unusable value is
`undeclared` and overflow folds into `other`. A caller that mints a fresh
agent name per run can declare a stable bucket in `X-Quipu-Agent-Class`: when
that header survives the same normalisation, the metrics count it instead of
the agent, so `X-Quipu-Agent: worker-review-x7` with
`X-Quipu-Agent-Class: worker-review` appears as `agent="worker-review"`.
Quipu applies no naming convention of its own; without the header the agent
is the label. The class is equally unauthenticated, and request logs keep the
declared agent. There is no task or endpoint
dimension, so the series count stays at most clients x 32:

- `quipu_http_agent_query_requests_total{client,agent}` — completed `/query`
  requests (including dropped futures, like the client counter);
- `quipu_http_agent_query_seconds_total{client,agent}` — their wall time.
- `quipu_http_agent_query_outcomes_total{client,agent,outcome}` — the same
  completions partitioned into the six terminal outcome classes above;
- `quipu_query_agent_deadline_interrupts_total{client,agent}` — actual query
  worker deadline interrupts, including after the HTTP future was dropped.

All four families share one process-local budget of 32 clients and 32 agents
(31 named values plus `other` on each axis), at most 1,024 identity pairs.
The six outcome buckets and interrupt counter add at most 7,168 series.
Each known pair emits all six outcome buckets and the interrupt counter,
including zeros. Counters reset on process restart; new declarations after
budget exhaustion fold into `other`. These labels remain caller declarations,
not authenticated identities.

The separate, unlabelled `quipu_query_cancellations_total` counter counts
query workers stopped after HTTP disconnects. Dropping a `/query` request
signals only its own worker. Local SPARQL reads check the signal during
SQLite execution and at evaluator checkpoints, even with timeouts disabled.
A 499 alone does not imply a worker stopped. Time spent in an uninterruptible
call or waiting for a reader can delay the next checkpoint.

For example, `sum by (agent) (increase(quipu_query_agent_deadline_interrupts_total{client="seeds"}[15m]))`
attributes worker interrupts to declared agents. Use
`sum by (agent, outcome) (increase(quipu_http_agent_query_outcomes_total{client="seeds"}[15m]))`
for HTTP completions. An abandoned request can complete as synthetic `499`
(`client_closed`) and later interrupt its worker; those are separate events.
A worker interrupt alone does not manufacture a completed HTTP request.

`/query` load is also counted by the caller's DECLARED `X-Quipu-Operation`, so
a reader can say why it read: for example a read that follows a pushed change
versus a scheduled poll. The label is a server-owned allowlist of generic
values; Quipu names no consumer. Read causes are `change-follow`, `poll`,
`reconcile`, `canary`, `backfill`, `startup` and `interactive`; generic read
verbs are `query`, `show`, `list`, `ready`, `search`, `count`, `stats` and
`health`. Exactly one header value that matches an allowlisted operation exactly
counts as itself. A request without the header is `unlabelled`. A repeated,
malformed or unlisted value is `other`; it is never a free-form label. The value
is caller-declared and unauthenticated, and is never authorization. There is no
task or endpoint dimension, so the series count stays at most clients x 17:

- `quipu_http_operation_query_requests_total{client,operation}` — completed
  `/query` requests (including dropped futures, like the client counter);
- `quipu_http_operation_query_seconds_total{client,operation}` — their wall
  time.

The completion log keeps recording the raw declaration as `declared_operation`
(below); the counter changes no log field.

Writers declare structured provenance in five headers: `X-Quipu-Agent`,
`X-Quipu-Harness`, `X-Quipu-Model`, `X-Quipu-Session` and `X-Quipu-Host`. Their
values are not metric labels, except `X-Quipu-Agent` on `/query` above. On write routes the server classifies how
completely they were declared, and counts each COMMITTED write transaction once,
at commit. A refused or rolled-back request counts nothing, and commits the
engine makes on a request's behalf (verdicts, reasoner materialization,
migration) are not counted as that client's writes:

- `quipu_write_provenance_total{client,endpoint,provenance}` — `provenance` is
  `complete` (agent, harness and host, plus session and model when the harness
  is `claude` or `codex`), `partial`, or `absent` (none of the five headers);
- `quipu_write_provenance_missing_total{client,field}` — commits missing a
  required field (`agent`, `harness`, `host`, `session`, `model`).

A header value must be printable ASCII of at most 128 characters. A value that
is blank, longer, or contains any other byte counts as missing and is not
stored with the transaction; declarations stored before this limit (up to 1024
bytes) still read back. A write signed with a
verified `x-quipu-attestation` takes its agent and session from the key
binding, so a signed client that omits those two headers can still be
`complete`. The transaction also records the binding's session as local
credential evidence, which is never replicated or shared; bearer writes, and
transactions committed before the server recorded it, have none. Harness, host and model still come from the headers, and a
refused signature counts nothing. Coverage per client is, schematically,
`rate(...{provenance="complete"}[1h]) / rate(...[1h])`. In PromQL, aggregate
numerator and denominator to the same label set before dividing, for example
`sum by (client) (rate(...{provenance="complete"}[1h])) / sum by (client) (rate(...[1h]))`,
or the label sets will not match. The counters reset when the process
restarts, so use rates rather than raw values.

The server also writes one-line JSON request events to stderr for journald/Loki.
`request_start` makes a request that never completes visible. `request_complete`
adds `status`, `duration_ms`, and the actual `auth_outcome`; `/query` responses
also add `query_shape` and `result_size`. Logs contain normalized attribution
and bounded metadata, never the Authorization header or response body. Slow or
failed query text retains its existing separate diagnostic line.

Declared `x-quipu-agent` and `x-quipu-host` headers appear as `agent` and
`client_host` with `attribution_source: "declared_headers"`. They are
declarations, not identity. On an endpoint that requires no credential (for
example `/ask`, `/query`, `/search` and `/context` under the default read
policy), a request may still send `Authorization: Bearer …`. The server
verifies the bearer and records the result. It does not change whether the
request is served:

| Presented credential | `auth_outcome` | Attribution |
|---|---|---|
| none | `not_required` | declared headers, if any |
| current shared bearer | `authenticated_current` | `principal: "legacy-shared-bearer"` |
| previous bearer inside its grace window | `authenticated_previous` | `principal: "legacy-shared-bearer"` |
| named crew credential | `authenticated_named` | registry `principal` and `credential_id` |
| any other `Authorization` value | `invalid` | declared headers, if any |

When a bearer authenticates, `request_complete` sets
`attribution_source: "authenticated_bearer"` and adds `principal` and
`credential_id`. The declared `agent` stays as sent. `declared_agent_mismatch`
is `true` when that agent names neither the principal IRI nor its last `/`, `:`
or `#` segment. `request_start` precedes authentication and keeps declared
attribution only.

An invalid bearer on such an endpoint is **served** anonymously and logged as
`invalid`, not silently as `not_required`. A refusal would add no protection
because the same request without the header is allowed. It would also break
clients that carry a stale optional credential. A deployment that needs reads
refused without a valid credential sets `read_auth = "bearer"`. Every
non-exempt read then returns 401 `unauthorized` for a missing or wrong bearer.

For every route, join size fields by `server_process_id` and `request_id` within
the same server run. On `request_start`, `content_length` is the declared
Content-Length in bytes. A missing, repeated, invalid, or overflowing value
gives `null`. This field does not measure bytes actually read.
`content_length_class` buckets the same value as `<1K`, `1-8K`, `8-64K`, or
`>64K` (KiB, lower bound inclusive), and is `null` when `content_length` is.
Query observation records carry the exact `query_bytes` and the same buckets as
`query_bytes_class`.

`request_start` and query observation records also carry
`client_header_present`: `true` only when the caller sent a non-blank
`X-Quipu-Client` header. The `client` label cannot show this, because a missing
header falls back to the User-Agent or to `unattributed`. Count records with
`client_header_present: false` to find untagged callers.

On `request_complete`, `response_bytes` is the exact application body length
available when the response is created. An empty body gives zero. Cancellation
before a response and a stream of unknown length give `null`. For such streams,
a separate `response_body_end` event reports `response_bytes` as the sum of
data frames yielded and `body_outcome` as `complete`, `error`, or `dropped`.
Treat the latter two counts as partial. An open stream has no final count yet.
These sizes exclude headers, trailers, and framing and do not prove delivery.
The server does not buffer or log payloads to compute them.

### Request memory attribution

Each request's store work runs on its own worker thread, and the server reads
that thread's allocator counters (jemalloc `thread.allocated` and
`thread.peak`) when the work starts and ends. `request_complete` adds
`request_alloc_bytes`, the bytes the request's worker work allocated (freed or
not), and `request_peak_alloc_bytes`, the highest live allocation above the
work's starting point. Query observation end records carry the same two
figures for the query worker as `alloc_bytes_total` and `peak_alloc_bytes`.
A field is `null` when no worker work ran, such as a request refused before
dispatch, or when the build has no allocator counters. A cancelled request's
`request_alloc_bytes` counts only what its worker had allocated when the HTTP
future was dropped. Allocation on other threads, such as parallel search
helpers or response serialization on the async runtime, is not attributed.

When process resident memory reaches `server.inflight_snapshot_rss_bytes`
(default 6 GiB; `0` disables), the server writes one
`request_inflight_snapshot` record per in-flight request, at most once every
10 seconds. Each record names `request_id`, `client`, `task`, `endpoint` and
`elapsed_ms`, and reports `alloc_bytes_so_far`, `live_net_alloc_bytes` (bytes
allocated and not yet freed by running worker work), `live_workers`, and
`http_open` (false once the HTTP future is gone while its worker still runs).
`rss_bytes`, `threshold_bytes` and `inflight_requests` describe the trigger.
With nothing in flight, one record with a null `request_id` is written. The
watcher samples resident memory once per second on its own thread, so it
still records while the async runtime is saturated.

Requests may declare a finite command source with `X-Quipu-Source` and an
underlying SDK operation with `X-Quipu-Operation`. Start and terminal logs retain
these separately as `declared_source` and `declared_operation`. Quipu checks
syntax only and gives no particular value a meaning: any single label matching
`[a-z][a-z0-9._-]{0,63}` is accepted, and a missing, malformed or duplicated
header is `null` (UNKNOWN). Each client chooses its own labels. For example, a client
might send `X-Quipu-Source: example-client` and `X-Quipu-Operation: query`.
Cardinality is bounded per field by `server.declared_label_limit` (default
256 distinct labels per process): after that, a new label is logged as
`_overflow` while labels already seen keep logging as themselves. These
declarations contain no arguments, paths, message text, or credentials. They do not authenticate a caller. A source never becomes
a metric label; an operation does so only through the allowlisted `/query`
counter above.
An attributed census additionally requires a reader that retains these fields
and proves log coverage; an endpoint alone does not identify a command.

Dropping a polled request future also emits one `request_complete` with
`completion_outcome: "cancelled"`, synthetic `status: 499` and elapsed time.
No HTTP 499 response is delivered. Authorization remains `pending` and result
metadata is absent because no response established those values. Normal responses
use `completion_outcome: "response"`. This records abandonment of the HTTP
future, including cancellation during shutdown; it does not prove that a blocking
worker stopped or that a write did not commit. Response-body streaming after the
handler returns is outside this measurement.

For `POST /episode`, the terminal event includes `episode_spans_us`, a map of
non-overlapping microsecond durations. Skipped stages are absent. A repeated
stage accumulates time across visits, including deferred embedding.

- `request` covers middleware, extraction and work before handler admission.
- `read_gate` waits for the episode semaphore, then `read_permit` waits for
  ordinary read admission. `read_dispatch` covers handoff to a blocking worker,
  `pool_wait` obtains a reader and `prepare` covers reader sync and preparation.
- `write_permit` waits for write admission and `write_dispatch` covers worker
  handoff. `lock_wait` measures writer acquisition. `write` includes settlement
  and work under the writer. `deferred` includes unlocked embedding work.
- `response` covers handler return and middleware completion. A cancelled
  request includes the partial final span and names it in `episode_cancelled_in`.
  The clock stops at cancellation even if the blocking worker continues.

To check one batch, select its client and time window on one server process.
Pair starts and completions by `server_process_id` and `request_id`. Include
cancellations once and check the count against the HTTP request counter.
Reject incomplete pairs or a process restart. Compare the sum of all span
values with summed `episode_wall_us`, the HTTP elapsed time before rounding
to `duration_ms`. For a batch with positive wall time, the absolute difference
should be at most 5% of that total. Cross-check the client HTTP duration
counter over the same isolated batch. Inspect stage coverage separately.
The existing phase histograms overlap these durations. Exclude them from the sum.

Signed `GET /health` and `POST /identity` requests also add fixed-size numeric
phase observations to that same terminal event. Header presence selects this
observation; it does not authenticate the request. `auth_phase_us` contains eight
microsecond durations in this order: verification, pre-handler blocking dispatch,
pre-handler writer-lock wait, pre-handler lock hold, handler, post-handler blocking
dispatch, post-handler writer-lock wait, and post-handler lock hold. Verification
includes body decoding, read admission and signature checks; these inner costs
are not separated. Signed reads commit the nonce before dispatch and return
without reacquiring the writer. Their three post-handler entries are `null`.
Signed writes retain post-handler settlement to cover rollback.

A file-backed server with a read pool keeps signed-read nonces in their own
SQLite file, `<database>.read-nonces`, beside the database. The binding is
re-read on a dedicated read connection. A signed read therefore never waits for
the graph writer or an open write transaction such as an episode commit. For
these reads the pre-handler "writer-lock" entries time the verification
connection instead. The signature binds the method and path, so a read can
never be replayed as a write or a write as a read; each class keeps its own
nonce uniqueness. The file is pruned with the database's nonces. Without a read
pool, or when the file cannot be opened (logged at startup), signed reads settle
under the writer as before. A file backup that omits this file can re-admit a
signed read only while that read is still within the signature's freshness
window.

`auth_phase_started` and `auth_phase_complete` are bit masks with bit zero naming
the first array entry. An unstarted phase is `null`. An unfinished phase reports
elapsed time at the snapshot with its completion bit unset; a completed zero is
a measured sub-microsecond duration. Cancellation can leave a detached blocking
worker running beyond that snapshot. These values are diagnostic timings, not
proof of worker termination or a complete decomposition of request duration.
The three fields add fewer than 256 JSON bytes per selected terminal event,
with no extra events or metric labels. No signature, nonce, key, session, body
or header value is added by the phase observer.

Completed `/search`, `/hybrid_search`, and `/search_query` pipelines exceeding 500 ms also emit
`search_phase_slow`. This anonymous record reports `pipeline_ms`, combined
`admission_dispatch_ms`, and `phase_ms` for embedding, reader acquisition,
tool execution, SQLite scan/decode/scoring, sorting, and survivor metadata.
The phase vocabulary also includes semantic, lexical, fusion and graph membership.
Tool time contains the SQLite phases; these overlapping values must not be
summed. Admission includes the asynchronous permit wait and blocking-pool
dispatch, which this record cannot separate. The pipeline excludes HTTP body
parsing and response serialization and therefore differs from request duration.
Missing phases are `null`, including embedding for supplied-vector requests.

On Linux, `thread_logical_read_bytes` and `thread_physical_read_bytes` are
counter deltas from the same blocking thread, including embedding and retrieval.
They are `null` with `thread_io_known=false` if unavailable or inconsistent;
physical reads of zero can mean cached reads. They are not process totals and
do not count work performed on other threads. Records contain no query text,
entity names, caller labels, embeddings, or headers. Errors retain the phases
that ran and set `ok=false`. Cancellation before blocking work starts emits
no phase record; panics are not completion records. Library and CLI vector
calls outside these HTTP handlers do not emit records. This is diagnostic
evidence for individual slow requests, not proof of a historical cause.

### UI assets (not documented individually)

`GET /` and `GET /ui` serve the built-in web UI; `GET /quipu-components.js`,
`GET /graph-canvas.js`, `GET /datalinks.js`, `GET /vendor/three.module.min.js`,
`GET /vendor/codemirror.js`, `GET /vendor/codemirror.css`,
`GET /vendor/theme/0.16.0-0f96e5647cad/tokens.css` and
`GET /vendor/theme/0.16.0-0f96e5647cad/theme.css` serve its static assets,
vendored so the graph views, the SPARQL Workbench editor and the shared
control-page theme render on an air-gapped deploy. The theme folder is the
release pinned by `ui/theme.pin.json`, copied unchanged; a new pin is a new
folder name. The page makes no request to another host. These routes are part
of the UI, not the API surface.

## Export

### `GET|HEAD|PUT|POST|DELETE /rdf-graph-store`

SPARQL 1.1 Graph Store HTTP Protocol using indirect graph identification.
Select exactly one target with `?graph=<absolute-IRI>` or `?default` (ROOT).
For valid, authorized RDF requests, the status depends on the method and
whether the named graph exists.

| Method | Existing graph | Missing named graph |
|---|---|---|
| `GET` / `HEAD` | 200, same headers, body only on `GET` | 404 |
| `PUT` | 204, replace contents | 201, create |
| `POST` | 204, merge contents | 201, create |
| `DELETE` | 204, clear contents and unregister a named graph | 404 |

Send RDF with `Content-Type: text/turtle` or `application/n-triples` for
`PUT` and `POST` (415 for missing or unsupported types). For `GET` and `HEAD`,
request either type with `Accept` (406 for unsupported types). Turtle wins
if the header is absent or includes `*/*` or `text/turtle`.

On a disposable local store, set `QUIPU_TOKEN` to an authorized bearer.
This example **replaces** the example graph, then reads it as N-Triples.
Writes follow the server's read-only policy.

```bash
url='http://localhost:3030/rdf-graph-store?graph=http%3A%2F%2Fexample.org%2Fg'
curl -i -X PUT "$url" -H "Authorization: Bearer $QUIPU_TOKEN" \
  -H 'Content-Type: text/turtle' --data-binary '<urn:s> <urn:p> "hello" .'
curl -i "$url" -H "Authorization: Bearer $QUIPU_TOKEN" \
  -H 'Accept: application/n-triples'
```

For compact transport, append `&transport=compact-v1` to a named graph
`GET` or `HEAD`. Any other transport value or compact transport with
`?default` returns 400.

A graph that [moved to its own file](central-composed-reads.md#other-reads-of-a-moved-graph)
is refused on `GET` and `HEAD` with 400 and `"code": "graph_moved"`, in both
transports. Writes to it are refused as well.

### `POST /export`

Choose at most one of `graph`, `group_id` and `construct`. Omit all three
to export ROOT. Send a JSON object. Unknown fields (including `graph_iri`)
and multiple scope selectors return 400. The handler uses the read pool.

This exports the graph from the preceding example as Turtle.

```bash
curl -fsS localhost:3030/export -H "Authorization: Bearer $QUIPU_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"graph":"http://example.org/g","format":"turtle"}'
```

| Field | Required | Description |
|---|---|---|
| `graph` | No | Named-graph IRI (unknown IRI → 400) |
| `group_id` | No | ROOT entities attributed through `prov:wasGeneratedBy` to episodes in this group, plus those episode resources |
| `construct` | No | SPARQL CONSTRUCT or DESCRIBE query to export |
| `format` | No | `turtle` (default, alias `ttl`) or `ntriples` (alias `nt`) |

Returns the RDF document itself with the matching content-type, not JSON.
N-Triples output is lexically sorted and duplicate-free. Blank-node dataset
canonicalization belongs to the share-bundle layer; raw export preserves blank
node labels.

## Owner ingest pilot (opt-in)

`POST /owner/knot`, `/owner/knot/status` and `/owner/knot/seal` exist only when a
Unix `ownership-witness-s3` server admits an owner from `[quipu.ingest_pilot]`,
and `POST /owner/query` only with its `reads` table. See the
[pilot configuration](../getting-started/configuration.md#reading-the-pilot-owners-graph).

- The three `/owner/knot` routes need a stable named credential and exactly one
  each of `X-Quipu-Completion-Contract: quipu.knot-completion/v2`,
  `X-Quipu-Catalog-Revision`, `X-Quipu-Owner-Generation` and
  `X-Quipu-Owner-Policy`. The `/owner/knot` body is a `/knot` body whose `graph`
  is the admitted graph, sent with one `X-Quipu-Write-Id`. Status and seal take
  `{"write_id", "request"}`. A request outside the admitted contract returns 403.
- `/owner/query` takes `{"query", "graphs"}` with one or two distinct graph IRIs,
  at most 65,536 bytes of SPARQL and a 131,072-byte body. It returns 403 for a
  denied or malformed request and 503 with `outcome: "UNKNOWN"` when the owner
  cannot answer.

## Routed graph-set reads (opt-in)

`POST /graph-sets/query` is mounted only in a Unix
`ownership-witness-s3` server with enabled `[quipu.graph_sets]` and an explicit
`[quipu.graph_sets.reads]` table. Absent read configuration mounts no endpoint.
It does not change legacy `/query` or authorize a production cutover.

The read table uses the same required fields as the owner read pilot:
`policy_file`, `owner`, `registry_file`, `timeout_secs` (1–30), `concurrency`
(nonzero), `runtime_mib`, `view_mib`, `query_mib`, and `max_response_mib`.
The existing policy file must be separate from every owner and legacy data
file. The registry must admit the request's single named bearer, and an active
query grant must cover every requested graph. Admission shares the owners'
memory allocation and is held through the blocking queue. Identity, file
separation and grants are rechecked after evaluation and before returning
cut or selection refusals.

For a first read, omit `cut` and use a named bearer with a grant on the
selected graph. Save the `Quipu-Composition-Cut` response header.

```bash
curl -i localhost:3030/graph-sets/query -H "Authorization: Bearer $QUIPU_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"graphs":["urn:example:project"],"query":"ASK { GRAPH <urn:example:project> { ?s ?p ?o } }"}'
```

The JSON body limit is 131,072 bytes (413 if exceeded). Within that limit,
the handler returns 403 before parsing the cut for a URL query string,
anything outside 1–64 distinct graph IRIs (including duplicates), a `query`
over 65,536 bytes or a `cut` over 16,384 bytes. An authorized selection
spanning owner files returns 409.

To require the same published head, send the saved token or a routed
`/update` receipt's `owner.cut` as the JSON string field `cut`. Success
returns the SPARQL result and the cut header. Once the head advances,
the old token returns HTTP 409 with `kind: behind-head`, `requested`, and
`head`. Historical vector reads are unavailable. Malformed cuts return 400; foreign lineage or catalog
mismatches return 409 with the admission refusal kind. Unauthorized requests
return 403 without cut details, and unavailable reads return 503 with
`outcome: UNKNOWN`. Answers and JSON refusals use `Cache-Control: private,
no-store`. No refusal falls back to legacy storage. Cut tokens are never
accepted on legacy `/query` by this feature.

For [owner-qualified history](./central-composed-reads.md#owner-qualified-history),
use central `POST /query` with an explicit dataset and a `tx` object
(`store_id`, `log_epoch`, `local_tx`). The pin covers one owner only.
The same 65,536-byte SPARQL limit applies, with 400 for an oversized
owner-pinned query and 403 for an oversized current composed query.

## Mini stores: `POST /mini/list`, `/mini/recover`, `/mini/hold`, `/mini/promote`

These routes exist on Unix servers. The first three find and recover mini
registrations and need an authenticated principal (401 otherwise). `/mini/list`
is a read and takes `owner` and `log_epoch`. `/mini/recover` adds `name` and
optional `seconds` (default 300) and takes a lease; `/mini/hold` adds `name` and
the lease `token`. See
[mini recovery](../sharing/mini.md#discover-and-recover-registrations).

`/mini/promote` accepts exactly `action` (`lookup` or `apply`) and `proposal`
(a signed mini changeset). Both operations require a named or attested
identity, a configured archive and a current scoped grant. The response
contains `outcome` and, on acceptance, the durable `receipt` and exact
`inserted` and `deleted` N-Quads. See [archive promotion](../sharing/mini.md#promote-a-frozen-head)
for conflict handling and retry rules.

## Share Import and Composition

### `POST /share`

This read returns the canonical Git-share manifest and
exact file contents in one JSON response, allowing a proxy on another host to
forward Quipu's own canonicalization, hashes, and share ID instead of reproducing
them. The body accepts `scope`, `shapes`, `no_shapes`, `queries`,
`alignments_turtle`, `competency_toml`, `required_profile`, `parent_share`,
`turtle_view`, and an optional `max_bytes` that can lower (but not raise) the 8
MiB server cap (`SharePayloadRequest` in `src/share.rs` is the full schema).

### Source acquisition: `POST /acquire`, `/acquire/composed`, `/acquire/eligibility`

For a coherent, pinned source receipt, use `POST /acquire` for a single file,
or `POST /acquire/composed` for qualified MAIN scope with fenced immutable
providers. The latter uses a separate version-gated contract and refuses
unsupported required attached or derived scope;
see [atomic acquisition](acquisition.md) for its versioned contract.
`POST /acquire/eligibility` answers only whether each named graph would pass
that admission and the configured label floor at the current head, from graph
metadata alone; it is an observation, not a receipt (see
[eligibility observation](acquisition.md#eligibility-observation)).

### `POST /import`

Verify a v1 share manifest and its exact `export.nt` and `shapes.ttl` payloads,
then stage the resolved triples in a per-share named graph. Exact
canonical-name matches are reported as proposals in `resolution.exact_merges`
and the foreign IRIs are kept. Only a request with `accept_exact: true`
rewrites them to the local IRIs. Fuzzy matches are returned as review
candidates and never merged automatically. Local loaded shapes remain the
authority: bundled shapes are evidence only. Off-vocabulary or non-conforming
data is retained in a quarantine graph and is not eligible for promotion.

The required request fields are `manifest`, `export_ntriples`,
`shapes_turtle` and `source`. Optional fields are `actor` (a declared label,
not the authenticated principal), `accept_exact` (default false),
`queries_turtle`, `query_namespace`, `replace_queries`, `alignments_turtle`,
`competency_toml`, `commands_turtle` and `attestation`. The
response reports `staged`, `quarantined`, or
`unchanged`, the stable import and graph IRIs, accepted/quarantined counts,
resolution candidates, the SHACL report, and promotion blockers. This is an
authenticated write endpoint.

For a [share bundle](../sharing/index.md) containing only the graph and
shapes payloads, run this from the bundle directory. `jq --rawfile`
preserves trailing newlines for verification. Review `resolution` and
`promotion` before proceeding.

```bash
jq -n --slurpfile manifest manifest.json --rawfile graph export.nt \
  --rawfile shapes shapes.ttl \
  '{manifest:$manifest[0], export_ntriples:$graph, shapes_turtle:$shapes,
    source:"local-example", accept_exact:false}' |
  curl -fsS localhost:3030/import -H "Authorization: Bearer $QUIPU_TOKEN" \
    -H 'Content-Type: application/json' --data-binary @- > import-result.json &&
  jq '{share_id, outcome, resolution, promotion}' import-result.json
```

### `POST /import/promote`

Import never promotes implicitly. Use the returned `share_id` only after
checking `promotion.eligible`. Quarantined shares cannot be promoted.
Send `share_id` alone to copy the staged facts into ROOT. An optional
`actor` declares a label.

After import, preview a named graph promotion without writing.

```bash
jq -e 'select(.promotion.eligible) |
  {share_id, target_graph:"urn:example:project", dry_run:true}' \
  import-result.json > preview.json &&
  curl -fsS localhost:3030/import/promote -H "Authorization: Bearer $QUIPU_TOKEN" \
    -H 'Content-Type: application/json' --data-binary @preview.json
```

Review `triples` (assertions) and `replaced` (target facts retracted).
The preview includes a `warning` only when `replaced` is positive. Omit
`dry_run` to apply the move. Only staged subjects have their facts replaced
in `target_graph`. Optional `retire_from` names a different source graph
from which to retract those subjects' facts atomically with the move.
Only this option adds the `retired` count. Both `dry_run: true` and
`retire_from` require `target_graph`.

For ROOT, promotion preserves exact-fact retractions. Replaying a snapshot cannot
restore a locally removed fact. `suppressed_retractions` reports withheld facts;
`triples` counts eligible snapshot facts, including already-present duplicates.
An explicit local reassertion can restore a fact. Source-graph membership remains
available as provenance even when a ROOT fact was removed. Foreign transaction
anchors are never compared with local transaction IDs.

### Merge decisions: `POST /merge/decisions`, `/merge/resolve`, `/merge/apply`

Finish a share merge or fork promotion that stopped on conflicts. The fields are
those of the `quipu_merge_decisions`, `quipu_merge_resolve` and
`quipu_merge_apply` [tools](mcp-tool-index.md#quipu_merge_apply), and
[Reconciling a failed merge](../sharing/reconcile.md) describes the procedure.

| Route | Body | Effect |
|---|---|---|
| `POST /merge/decisions` | `incoming` and `base` shares inline, or `fork`; optional `propose`, `present`, `slot_scoped`, `profile`, `choices`, `ledger`, `resume` | Read. Returns the rows to decide. |
| `POST /merge/resolve` | `decisions`, `row` with `choose` (`continue`, `ours`, `theirs`, `base`, `both`, `value`, `defer`), and `by`, or `slot` with `decision`; optional `values` | Read. Touches no store. Returns the updated decisions. |
| `POST /merge/apply` | `decisions`, `reviewer` (both required), the same `incoming` and `base` or `fork`; optional `ledger`, `actor`, `dry_run` | **Write.** Applies every row or nothing. Repeating the same decisions writes nothing. |

## Registries

These mirror their MCP tools (see the [MCP reference](./mcp-tools.md)) —
action-style managers where an unknown `action` errors rather than falling
through to `list`.

### `POST /ontology`

Manage OWL ontologies: `{"action": "load"|"materialize"|"retract_materialization"|"list"|"remove",
"name", "turtle", "timestamp", "materialize"}` (mirrors
[`quipu_load_ontology`](mcp-tools.md#quipu_load_ontology), which documents
`retract_materialization` and its transaction window). `action` defaults to
`list`. Registered
even without the `owl` feature — a build without it answers with an explicit
error naming the missing feature rather than a 404, so "not compiled in"
and "no such route" stay distinguishable.

**`materialize` re-derives entailments from the ontologies already loaded**,
without loading anything. It is the endpoint a scheduler calls, and it exists
because on a deployment with `[quipu.owl] reactive_materialize = false` there
is otherwise nothing that ever runs the reasoner: `ReactiveOwl` is not
registered, so the write path never materialises, and OWL entailment is dark
for every family rather than merely delayed (aegis-v3gf6u).

```bash
curl -s localhost:3030/ontology -X POST \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer $QUIPU_AUTH_TOKEN" \
  -d '{"action": "materialize"}'
# {"action":"materialize","ontologies":7,
#  "materialized":{"same_as_inferences":42, ..., "total":118}}
```

It materialises the **combined** ontology, matching what the write gate
reasons over: an axiom in one document over a class declared in another is
invisible to either alone. A store with nothing loaded answers `"ontologies":
0` with a null `materialized`, rather than reporting a successful
run of zero — a scheduler has to be able to tell "ran, derived nothing" from
"there was nothing to derive from".

The REST materialisation action copies current ROOT and companion premises through
one consistent read-pool snapshot. File-backed servers retain private job state
in a mode-0700 `.owl-job-<store-id-digest>` directory next to the database, with a
mode-0600 `snapshot.sqlite` file. Provide writable disk space on that filesystem;
a RAM-backed filesystem defeats the memory saving. In-memory library stores use
anonymous scratch. The private cache is 8 MiB with at most 32,768 cached terms.

Each logical pass freezes its premises and streams unique novel keys to a disk
queue. All rule families must finish before promotion starts. Promotion commits
at most 200,000 assertions and its cursor atomically; the next pass starts only
after every page is promoted. Cumulative output from **all** passes is retained.
An empty completed pass proves fixpoint. Bounds remain 3,000,000 premises,
64 logical passes, 200,000 keys per proposal page, and 64 assertions per live
writer batch. The scratch SQLite main file is capped at 8 GiB; journals and temporary
files need additional filesystem space. A persisted 20-minute job deadline applies;
resuming never renews that deadline or pass count. These finite limits can refuse
a job; refusal is incomplete, never successful truncation.

Capture, enumeration and private promotion hold no live writer admission.
Publication starts only after fixpoint, with normal admission and validation on
each 64-key batch, yielding to other writes between batches. A generation and
semantic batch digest receipt in the local `owl_batch_receipts` table commits
atomically with the assertions. Lost acknowledgements reconcile that receipt
before advancing the scratch cursor. Final freshness has its own atomic receipt.
These local receipts and scratch tables are excluded from graph sharing.

Each publication page is resolved and digested in the private store before
writer admission. The live store mutex covers revalidation, term remapping and
the normal atomic transaction; private cursor acknowledgement follows after
that mutex is released. Write admission remains owned through acknowledgement
and deferred work. Final publication checks the exact contiguous receipt names
and digests for cumulative output from every pass before publishing freshness.

Payload-free `write_stage_start`, `write_stage_end` and summary log records
correlate `/knot` and OWL publication stages with the server request ID when
available. Durations include admission, blocking dispatch, store wait and held
time, private preparation and acknowledgement, and transaction stages. Store
wait includes any signed-request attestation settlement, which has its own
stage. Totals overlap and must not be added together. An interrupted stage or
missing summary is incomplete evidence. These records neither enable scheduled
materialisation nor establish a production latency bound.

The next scheduled invocation resumes a compatible unfinished job, including an
unfinished pass whose private transaction rolled back. Identity, ontology or
engine mismatch, retractions, unreadable state, conflicting receipts or exceeded
limits refuse publication and retain the private job for operator disposition;
they do not silently recapture or reset cost limits. A completed job is replaced
on the next invocation. Do not remove an unfinished job to claim completion.
A row-count bound does not establish production wall-clock writer latency;
per-batch timing and full workload qualification remain separate measurements.
A server without a read pool refuses instead of falling back to a writer scan.
Concurrent materialisation requests are rejected, and a disconnected client
cannot release single-flight admission while blocking work is still running.

Successful responses include `complete: true`, `snapshot_tx`, `elapsed_ms`,
`applied_proposals` and `max_writer_batch_micros`. Completion means the captured snapshot was closed, **not**
that facts arriving afterward have been processed. Concurrent additions are
allowed; a retraction of a premise or a change to the loaded ontologies aborts
publication. Earlier committed batches can remain as partial historical
entailments after an error or interruption, but no new freshness marker is
published. Compatible jobs resume on the next scheduled run; invalidated jobs
require operator disposition. Consumers must inspect freshness;
the companion graph does not automatically hide historical entailments.

**`load` with `"materialize": "deferred"`** persists the ontology under the
writer lock, then runs this same off-lock materialisation in the same request.
The default, `"inline"`, is unchanged: it derives while holding the writer, and
every ordinary write waits for the whole derivation. A deferred load takes
materialisation admission first, so a server without a read pool, or with a
materialisation already running, refuses it **before** anything is persisted.
An unknown mode is refused before the Turtle is parsed. If derivation fails
after the ontology was persisted, the response is still the successful load,
with `"materialization": {"complete": false, "error": ..., "retry":
{"action": "materialize"}}`: the load committed and is not undone, and the
retry is an ordinary `materialize`. On success, `materialized` carries the
counts and `materialization` carries `complete`, `snapshot_tx`, `elapsed_ms` and
`applied_proposals`. Like `materialize`, a deferred load derives over the
**combined** ontology, not only the document just loaded.

A client loading an ontology into a store that is taking writes should send
`"materialize": "deferred"` and treat `materialization.complete == false` as
unfinished work. The trade-off is measured in the repository probe
`docs/probes/ontology-write-latency`. On a 120,000-fact scratch store, an inline load
held one write for 48.5 s. A deferred load kept the maximum write latency to
about 4 s, but took about eight times longer to finish.

```bash
curl -s localhost:3030/ontology -X POST \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer $QUIPU_AUTH_TOKEN" \
  -d '{"action": "load", "name": "bridge", "turtle": "...", "materialize": "deferred"}'
# {"action":"load","name":"bridge","materialize":"deferred",
#  "materialized":{"equivalent_property_inferences":42, ...},
#  "materialization":{"complete":true,"snapshot_tx":1234,...}}
```

Input snapshots are limited to three million current facts, and derivation is
limited to 64 passes. The 200,000 figure is a per-page bound, not a total:
each promotion page commits at most 200,000 new assertions with its cursor, and
a pass with more novel keys is promoted over several pages (a test retains
200,001 keys across the page boundary). Exhausting a budget is an error,
not successful partial materialisation. These are work-size limits, not a hard
wall-clock or memory guarantee: choose the cadence and service resource limits
from a rehearsal of the actual ontology and workload. The retraction fence uses
an index created at store startup; allow for its initial build on existing stores.
Entailments remain in the companion inferred graph, never ROOT. The synchronous
library/CLI materialiser is unchanged; this lock discipline belongs to the REST
scheduling path.

### `POST /subscriptions`

Event-push subscription registry: `{"action": "create"|"list"|"delete", ...}`
— register an HTTP endpoint to receive graph-change events pushed by the
server's delivery worker (mirrors `quipu_subscriptions`). `action` defaults to
`list`; an unknown action is an error, never a fall-through. `create` takes
`consumer_id`, `webhook_url` and optional `types`, `sparql_ask`, `mode`
(default `realtime`), `batch_size` (default 50) and `batch_window_s`
(default 30); `delete` takes `consumer_id`. Whether a deployment runs the
delivery worker is outside this reference.

Delivery is at least once and never blocks writes. The worker cuts a batch of
up to 500 matching events into a durable outbox while it holds the store
lock, releases the lock, and only then sends the `POST`. A `2xx` answer
advances the subscription's cursor. The advance happens only if the
subscription was not deleted or recreated and its cursor did not move while
the request was in flight.

Each request body is
`{"subscription", "delivery_id", "events": [...]}` and carries these headers:

| Header | Value |
| --- | --- |
| `X-Quipu-Delivery-Id` | Stable for the batch: every retry resends the identical body under the same id. Deduplicate on it, and on each event's `offset`. |
| `X-Quipu-Timestamp` | Unix seconds of this attempt |
| `X-Quipu-Signature` | `sha256=<hex>`, present when `events.push_signing_key_file` is set |

The signature is HMAC-SHA256 under the shared key over
`<delivery id>\n<timestamp>\n<body>`, using the exact body bytes. A receiver
recomputes it, compares in constant time and rejects timestamps outside its
replay window.

A failed attempt (transport error, timeout or non-`2xx`) is retried with
capped exponential backoff and jitter. The default timeout is 10 s per attempt
(`events.push_timeout_s`). After `events.push_max_attempts` attempts (default
8) the batch is recorded `undelivered` in the `push_deliveries` table. The
cursor then moves past the batch,
`quipu_push_undelivered_total` increments, and the server logs an `ALERT`
line. Alert on any increase of that counter. To replay an undelivered batch,
commit the subscription's cursor (`sub:<consumer_id>`) back to the batch's
`from_offset`. The same delivery id is then retried from attempt one.

### `POST /datasets`

Named dataset registry: `{"action": "create"|"show"|"list"|"remove", "name",
"members", ...}` — declare a named set of graphs queryable as one unit via
`FROM <dataset>` or the `graph` query param (mirrors `quipu_datasets`).
`action` defaults to `list`; an unknown action is an error. `create` also takes
`actor` and `timestamp`. A `create` member is
a graph IRI string or a ranked object with `graph` and `ord`; `show` returns
each member's `graph` and `ord`.

### `POST /queries`

Stored named-query registry: `{"action": "load"|"list"|"get"|"remove",
"name", "template", "params", ...}` — competency questions callable through
`/ask` alongside the compiled-in catalog; definitions are validated at load
and versioned (mirrors `quipu_queries`). `action` defaults to `list`. `load` also
takes `description`, `dataset` (the default dataset IRI) and `timestamp`.

## Governance

The REST half of the governance gate; each mirrors its MCP tool, where the
semantics are documented in full.

### `POST /policy/check`

Committed-tier evaluation of a governance Policy against a target: returns a
Verdict — `outcome` ∈ `satisfied | unsatisfied | unknown` bound to a
reproducible `evidence_hash` — signed when the store has a signing identity.

```bash
curl -s localhost:3030/policy/check -X POST \
  -H "Content-Type: application/json" \
  -d '{"policy": "http://example.org/policy/has-owner", "target": "http://example.org/svc"}'
```

| Field | Required | Description |
|---|---|---|
| `policy` | One of policy/claim | Policy IRI whose `aegis:claim` to evaluate |
| `claim` | One of policy/claim | Inline SPARQL ASK. When both `claim` and `policy` are sent, the inline `claim` is used |
| `target` | Yes | Target IRI bound to `$target` |
| `predicate_id` | No | Recorded predicate id for inline claims (default `inline`) |
| `evidence_probe` | No | ASK for "does the evidence exist?" → `unknown` |
| `valid_at` | No | ISO-8601 point-in-time |
| `tx` | No | Evaluate as of this transaction |

### `POST /verifier/authorized`

`{"verifier", "predicate", "signed_at"?, "tx"?}` →
`{"authorized": bool, "reason"}`: may this verifier attest this predicate, now or
at the given instant? Only a registration that chains to the human
trust root (a governed `aegis:trustTier`) authorizes.

### `POST /verdict/verify`

Verify a signed Verdict against the trust root:
`{"predicate_id", "target_ref", "outcome", "evidence_hash", "tier"?,
"verifier", "signature", "verdict"?, "signed_at"?, "tx"?}` →
`{"signature_valid", "verifier_registered", "verifier_authorized", "trusted",
"trust", "untrusted_reason", "unchained_registration",
"would_verify_as_of_supplied_instant", "as_of"}` — `trusted` is the field to
gate on, and it is stricter than the three booleans before it. It is true only
when the signature verifies under a key held by the **same** governed
registration that authorizes the predicate, **and** the instant is one Quipu
chose: `as_of.basis` is `recorded` (pass `verdict`, the stored verdict IRI) or
`now` (the default). An instant you supply with `signed_at` or `tx` has basis
`caller-supplied`: it is a what-if, so `trusted` is false,
`untrusted_reason` is `caller-supplied-instant`, and
`would_verify_as_of_supplied_instant` reports whether it would have verified
then (it is `null` for a recorded or current instant). Only a registration
governed by the human trust root counts; `trust` names it and its chain,
`untrusted_reason` says why not. Optional `scheme` selects the signature scheme
(default `ed25519`); the WebAuthn schemes also need `authenticator_data` and
`client_data_json`
(see [`quipu_verdict_verify`](mcp-tools.md#quipu_verdict_verify)).

## Overlays

Scratch layers over the committed graph (bind-once to a parent branch):
hypotheses go in the overlay, the committed layer stays untouched. Mirror
the `quipu_overlay_*` MCP tools.

### `POST /overlay/create`

`{"overlay": "<iri>", "parent_branch": "<iri>"?}` → `{"g", "parent_branch"}`.
Omitted `parent_branch` binds to ROOT.

### `POST /overlay/write`

`{"overlay", "op": "assert"|"retract"|"tombstone", "subject", "predicate",
"object", "timestamp"?}` → `{"tx_id"}`. `tombstone` masks the parent's fact
in the composed view.

### `POST /overlay/compose`

`{"overlay": "<iri>", "precedence"?}` → `{"triples": [{subject, predicate,
object}], "count", "precedence"}`: the resolved view over
`[overlay > parent-branch-root]`, asserted and not tombstoned. `precedence` is
`nearest` (default) or `governed`.

## Provenance Analytics

### `POST /cooccurrence`

`{"work_item": "<iri>", "valid_at"?, "tx"?}` → the other work-items sharing
at least one touched code entity, via `Bead ←implements− GitCommit
−modifies→ entity`, ordered by overlap strength (mirrors
`quipu_cooccurrence`).

## Events

The durable graph-change event log (at-least-once delivery; consumers dedup
by offset).

### `GET /events`

Feed reads (`/events`, `/changes`, `/transactions`) use the WAL read pool when
available, so a writer holding the store mutex does not block them. An empty
read pool falls back to the writer. `POST /events/commit` remains a write.
A `/transactions` request with `qualified=true` or a JSON `cursor` is answered
by the composed history when one is configured, not by this pool. The
`quipu_store_wait_seconds_total` and `quipu_store_held_seconds_total` metrics
attribute each pooled feed read to its normalized `X-Quipu-Client` and
endpoint once it has acquired a reader, including a read that then returns an
error. A request refused before it reads (for example `graph` on `/events`) is
not attributed. An event page and its lag gauge are
separate reads: a concurrent commit may increase the reported lag without
changing the page's `next_offset` cursor.

Pull a batch of events in offset order.

| Param | Effect |
|---|---|
| `since=<offset>` | start after this offset |
| `consumer=<id>` | omit `since` to resume from this consumer's committed offset |
| `limit=<n>` | batch size, clamped to `1..=10_000` (default 100) |
| `types=<a,b>` | filter by event type |
| `group=<g>` | filter by provenance group |

Returns `{events, next_offset, lag, pruned_through, history_lost,
committed_offset?}`; pass `next_offset` back as `since` (or commit it) to page
forward — polling is a fixpoint, not a rewind.

`history_lost` is `true` when retention deleted an event this request could
have returned: one after `since` whose type is in `types` (any type when
`types` is absent). `pruned_through` is the offset that decides it:
`history_lost` is `since < pruned_through`. A gap that `types` skipped never
sets it, so a filtered reader can tell a lost event from an unrelated one even
when nothing after `since` is retained. `group` is not considered, so a pruned
event of a matching type in another group also sets it. Deletions made before
this server version are unknown: a log with any offset missing at upgrade
reports every cursor below its highest offset as lost, whatever the filter.
The watermark is durable, survives restarts and is read after the page, so a
prune that commits during the read can only report loss, never hide it.
Only ROOT pages carry these two fields.

Jumping directly to `pruned_through` waives **every** event after the
checkpoint through that offset, including retained matches. Retention uses
timestamps, so offset 3 can expire while offset 2 remains available.

To recover retained matches after a strict stream stops:

1. Record the reported `pruned_through` as the recovery target. Start
   `GET /events` at the original checkpoint with the same filters.
2. Even when `history_lost` is true, process each entire page in order.
   Save `next_offset` only after success and use it as the next `since`.
   Stop when the checkpoint reaches or passes the target or a page is empty.
3. Restore missing history if required. If you accept the loss, resume
   `GET /events/stream?require_history=true` with the same filters and
   `since` set to the greater of the saved checkpoint and the target.
   If the watermark advances, handle the new loss separately.

`/events` serves ROOT's events, as it always has, and refuses a `graph`
parameter (HTTP 400).

### `GET /events/graph`

`graph=<iri>` (required) plus the `/events` parameters: one registered
committed named graph's events. A commit to such a graph emits
`episode.ingested` and `entity.added` / `entity.updated` (one per entity per
transaction, "added" judged within that graph), each carrying a `graph` key.
Overlays and unregistered graphs emit nothing, and an unregistered or overlay
`graph` returns HTTP 400. The graph's events are a separate log with its own
offsets: `since`, `next_offset`, `consumer` resume and `lag` are all in that
log, and ROOT's offsets and cursors are untouched by board writes.

Named graphs have their own routes, not a `graph` parameter on `/events`,
so that an older server cannot misread them. A server that predates
named-graph events ignores an unknown query parameter and would serve ROOT's
events; it answers an unknown route 404. So against an older server a graph
consumer gets a 404, never ROOT's events and never a ROOT cursor write.

### `GET /events/stream` and `GET /changes/stream`

Read-only Server-Sent Events replay of the corresponding durable feed. Supply a
nonnegative `since` or `Last-Event-ID`; if both appear they must agree. With
neither, the stream starts at cursor 0, the beginning of the feed. Event
frames have event type `quipu.events`, a delivered event-offset ID, and the
ordinary `/events` page as JSON data. Change frames use `quipu.changes`, a
transaction-ID cursor and the ordinary `/changes` page as JSON data, always
read with `capture=old_and_new_values`.

Event streams accept `types`, `group` and `graph` (one registered committed
named graph, read from its own log as on `/events/graph`; a server that
predates named-graph events refuses `graph` on an event stream with HTTP
400). A ROOT event stream also accepts `require_history=true`: every page,
empty pages included, is checked as `history_lost` on `/events`, and when
history is lost the stream sends a `quipu.error` frame that names the cursor
and `pruned_through`, delivers nothing more and ends. Without it, frames carry
`history_lost` in their page data and the stream continues, as before.
`require_history` on a change stream or with `graph` returns HTTP 400. Change
streams accept `graph`, including a
registered named graph, plus `predicate` and `subject`: each a
comma-separated list of 1 to 64 IRIs. A change frame then carries only the
records whose predicate (`attribute`) and subject (`entity`) are in the lists,
renumbered from 0; a transaction with no such record sends no frame. Lists are
OR within a parameter and AND across parameters and with `graph`. An IRI the
store has never seen matches nothing. The same `predicate` and `subject`
parameters narrow `GET /changes`.

A change stream also accepts one `member` condition, `<predicate> <term>`:
the predicate an IRI in angle brackets and the term one RDF term in N-Triples
syntax, an IRI (`<urn:Class>`) or a quoted literal (`"alice"`, `"x"@en`,
`"5"^^<http://www.w3.org/2001/XMLSchema#integer>`). A record is kept when its subject has that predicate and
term in the record's own graph (so with `graph=X`, in X only) in the state
just before the record's transaction OR just after it. The transaction that
moves a subject out of the condition therefore still arrives, carrying the
retract and its `old_value`; later ones on that subject do not. The term is
matched exactly: `"alice"` matches neither `"alice"^^<urn:example:other>` nor
`"alice"@en`, with no case folding or numeric equivalence (`"alice"` and
`"alice"^^<http://www.w3.org/2001/XMLSchema#string>` are the same term). Blank nodes, quoted triples and
Turtle shorthand (`5`, `true`, prefixed names) are refused. `member`
combines with the other filters by AND, and also narrows `GET /changes`.
A predicate or IRI term the store has never seen matches nothing. The server
evaluates at most 64 distinct `member` conditions at once, each once per
commit for all its subscribers; a stream with a 65th is refused with HTTP
503 until one ends. Unrelated filter kinds, a malformed `member` and invalid
resume cursors return HTTP 400. Exhausted stream capacity returns HTTP 503.

A change stream with one named `graph`, exactly one `predicate` and no `subject`
or `member` may add `progress=true` to receive `quipu.changes.progress` frames,
which prove that a range held no matching change
([format](../architecture/event-stream.md)). Any other scope returns HTTP 400.

Delivery does not acknowledge a consumer. Commit applied data and its cursor
atomically, then reconnect from that cursor after a disconnect, as
`Last-Event-ID` or `since`. The resumed stream starts after that cursor: it
delivers every event or transaction committed meanwhile, in order, and does
not repeat the one the cursor names. A transaction
ID is not an event offset and must never be sent to `/events/commit`.

Ordinary read authentication retains access to every graph. A bearer from
`[quipu.server.scoped_replication]` must supply exactly one `graph` with a
live `replicate` grant. Missing scope, ROOT and ungranted graphs return HTTP
403. Legacy replication and scoped tenant read credentials remain excluded.
The server rechecks the grant before every frame. Revocation ends the stream
with `quipu.error` in place of the withheld frame. After re-grant, resume from
the last applied ID.

Fifteen-second heartbeat comments do not read the store; commit hints are
checked against the durable feed after crossing the writer barrier. An hourly
backstop covers writes from other connections. A `quipu.error` event has no ID
and terminates a failed page; keep the prior applied cursor.

A change transaction too large for one frame arrives as a sequence:

1. `quipu.changes.begin`: `{source_tx, parts, records, bytes, digest, since,
   source}`.
2. `parts` frames of type `quipu.changes.part`: `{source_tx, index,
   digest_before, records}`, in index order.
3. `quipu.changes.commit`: `{source_tx, parts, records, digest, since,
   next_tx, watermark_tx, watermark_timestamp, capture, source}`. This is the only frame of the
   sequence with an ID, the transaction ID.

`digest` is SHA-256 (hex) over the concatenated `data` of every part, exactly
as received; `digest_before` is the same hash over the parts before that one.
Stage the parts and apply the transaction only after the commit frame's digest
verifies. Because only the commit frame carries an ID, a reconnect after a
partial sequence resumes from the previous transaction and receives this one
again from its first part. A single record larger than a frame cannot be split:
the stream sends `quipu.changes.tx_too_large` with no ID and ends, and the
cursor is unchanged.

The process admits up to 64 streams, reads one transaction/event per page and
limits output frames to 1 MiB. A large transaction is still read whole before
it is split into parts, so this is not a total heap bound. See the
[committed-feed protocol](../architecture/event-stream.md).

### `GET /feed/ws`

The same two feeds, and one fluent's value changes, over one WebSocket (`docs/design/event-push.md` §3), so many
filters share one connection. The upgrade accepts the same credentials as
SSE. For a scoped replication bearer, each event, change or fluent subscription
must name one non-ROOT `graph` with a live `replicate` grant. Refusal or
revocation sends `quipu.error` for that subscription and leaves the connection
open. The server rechecks the grant before each frame. After re-grant, resume
with `since` set to the last applied cursor.

A connection takes one of the 64 stream slots that the
SSE streams share, whatever number of subscriptions it carries. A connection
holds at most 32 subscriptions, and the process at most 1,024. Exhausted stream
capacity answers the upgrade with HTTP 503.

Every message is one JSON text frame. From the client:

```json
{"op": "subscribe", "sub": "board", "feed": "changes", "since": 713600, "graph": "<iri>"}
{"op": "subscribe", "sub": "items", "feed": "events", "since": 4100, "types": ["entity.updated"], "group": "<group>"}
{"op": "subscribe", "sub": "count", "feed": "fluent", "fluent": "<iri>", "graph": "<iri>", "since": 713600}
{"op": "unsubscribe", "sub": "board"}
```

From the server:

```json
{"sub": "board", "event": "quipu.changes", "id": "713601", "data": "<the SSE data string>"}
{"event": "quipu.heartbeat", "ts": 1792886133}
{"sub": "count", "event": "quipu.fluent", "id": "713612", "data": "{\"fluent\":\"<iri>\",\"value\":[{\"Integer\":5}],\"tx\":713612}"}
{"sub": "items", "event": "quipu.error", "data": "<reason>", "last": 4120}
```

- `event`, `id` and `data` are the SSE frame's fields, byte for byte. `data` is
  the SSE data as a string, not parsed, because the part digests of a chunked
  transaction (`quipu.changes.begin`/`.part`/`.commit`) hash those exact bytes.
- A subscription takes the same scope as its SSE stream: change subscriptions
  take `graph`, `predicate` and `subject` (lists of IRIs without commas) and
  `member` (one `"<predicate> <term>"` string); event subscriptions take
  `types` (a list), `group` and `graph`. A fluent subscription takes `fluent`
  and its `graph`, both required, and no other filter.
  `sub` is 1 to 128 bytes. An invalid scope, an unknown `feed`, a duplicate `sub`, a subscription
  over a limit and an unknown `op` are each answered with a `quipu.error` for
  that message, with no `last`. Such a refusal opens nothing and ends nothing:
  an existing subscription with the same `sub` keeps running, and the
  connection stays open.
- A `quipu.error` frame that carries `last` ends its subscription. `last` is
  the last cursor the subscription delivered.
- Resume is per subscription: subscribe again with `since` set to the last
  applied cursor. The server keeps no session state.
- Per-graph authorization is the same as on the SSE streams. A refused
  subscription receives `quipu.error` with `subscription denied`, and the
  connection stays open.
- A fluent subscription sends `quipu.fluent` with data `{fluent, value, tx}`
  only at a transaction that changed the fluent's projected value; `value` is
  the value set that `GET /fluent/current` reports as `current.values`, or
  `null` before the projection has an input. Its `id` is that transaction.
  Without `since` it replays every change; pass the `snapshot_tx` of
  `GET /fluent/current` to start from now. A commit to another graph costs it
  no store read. An unknown graph ends it with `quipu.error`; a fluent with
  no observation yet sends nothing until its first value. Design:
  `docs/design/stream-filters.md` §6.
- The heartbeat comes every 15 s from a timer. It proves the connection, never
  freshness. Consumers must ignore an `event` they do not handle.

### `POST /share/asof`

The replica bootstrap: the live facts of 1 to 64 registered committed graphs
(or `"ROOT"`, when named) at one transaction `T`, as `/changes` assert records. A follower applies the cut,
then tails `/changes?since=<watermark_tx>` (design: `docs/design/as-of-share.md`).

```json
{"graphs": ["https://example.org/graph/hosts"], "context_graphs": [],
 "tx": 742611, "expected_store_id": "urn:uuid:..."}
```

- `tx` is optional; without it the cut is taken at the head read inside the
  cut. `context_graphs` names further graphs the follower needs; their records
  are carried too. Unknown fields are refused.
- `destination` is optional and defaults to `"outward"`. It governs the
  declared write provenance each record carries (see below): only
  `"internal"`, asked for by name, keeps the operational `host` and `session`
  keys. Any other destination removes them structurally before the record is
  serialized, and the manifest says `"declarations_scrubbed": ["host",
  "session"]`. An internal cut's manifest says `"destination": "internal"`.
- **Authorization:** read-only mode refuses this route. The source accepts
  [replication-only identities](#replication-only-identities) alongside its
  existing writer policy. Scoped credentials require a current replication
  grant for every requested scope and context graph. Grants are checked before
  the selection is validated, so a scoped credential naming an invalid graph
  can receive 403 where an unscoped one receives 400.
- **Response:** Server-Sent Events. A cut that fits one frame is a single
  `quipu.asof` event, `{manifest, records, manifest_signature}`, whose SSE id
  is the manifest's `watermark_tx`. A larger cut has the layout of an
  oversized change transaction:
  - `quipu.asof.begin`: `source_tx` (= `watermark_tx`), `parts`, `records`,
    `bytes`, `digest`, `source`, the `manifest`, `manifest_sha256` and
    `manifest_signature`;
  - numbered `quipu.asof.part` frames, each `{source_tx, index, digest_before,
    records}`;
  - a `quipu.asof.commit` barrier repeating the totals, digest, source and
    manifest hash. Only the barrier carries an SSE id.
- `manifest_signature`, in the `quipu.asof` or `quipu.asof.begin` frame, is
  the source's stream-key signature over the manifest (domain
  `quipu-asof-manifest/v1`), or `null` when the source has no signing
  identity. A follower with an admitted, signed bootstrap descriptor refuses
  an unsigned or mismatched manifest. The manifest's `policy_digest` is
  SHA-256 over the fixed identifier
  `quipu-asof-policy/write-class-principal/v1`; it names the policy version,
  not the caller.
- `digest` is SHA-256 over every part's data in order; each part's
  `digest_before` is the same hash over the parts before it. Stage every part
  and apply nothing until the barrier's digest matches. A disconnect discards
  the stage; request a new cut.
- Each record is `{op: "assert", tx, timestamp, actor, source, graph,
  entity, attribute, value, valid_from, valid_to}`, with values encoded as in
  `/changes` (bytes as base64), plus `declared` when its origin transaction
  has stored declarations (`agent`, `harness`, `model`, and `host` /
  `session` only on an internal cut). An absent `declared` is unknown, not
  "declared nothing"; a frozen graph's records carry none. A follower refuses,
  with nothing written, any cut whose manifest is not internal but whose
  records carry `host` or `session`. Declarations are data about the origin;
  they never become the follower's authenticated identity.
- The manifest's per-graph `digest` is SHA-256 over the graph's records as
  compact JSON with sorted keys, the lines sorted and joined by `\n`; its
  `scope_digest` is SHA-256 over `{"context_graphs": [...], "scope": [...]}`. A fact retracted after `T` reports `valid_to: null`, as its `/changes`
  assert record does; the retract arrives in the tail.
- **Refusals** are ordinary responses, sent before any frame:
  - `400`: an invalid selection, an unregistered graph, an overlay, fork or
    dataset IRI, the graph-metadata
    graph, a graph contributed by an attached pack, a frozen graph whose pack
    is not mounted or fails its hash check, or a store identity mismatch. A
    frozen graph whose pack verifies is cut from the pack at the freeze
    transaction without declarations; its manifest entry
    names `pack_content_hash` and `frozen_at`. `POST /replicate/stream` still
    refuses frozen graphs;
  - `403`: a scoped caller without a current grant for every graph;
  - `503` with `Retry-After`: `cut_in_progress` (one read phase at a time),
    `stream_capacity_exhausted`, or
    `{"error":"cut_aborted","reason":"time_ceiling|wal_ceiling|spool_quota|disk_full"}`.
    An aborted cut sends nothing; retry later.
- The read transaction is open only while the cut is spooled to disk
  (`QUIPU_ASOF_SPOOL_DIR`, default `<tmp>/quipu-asof-spool`). The spool is
  deleted once the stream ends. The read phase aborts after 300 s or 1 GiB of
  WAL growth, checked inside SQLite as well as between records. A cut may use
  at most the 8 GiB quota less what the spool directory already holds, and
  never the last 1 GiB of free disk. These ceilings are fixed; no
  configuration key changes them.

#### First copy from a graph-set owner

With graph sets and central reads enabled, the same endpoint can cut one
routed owner instead of the server's own store. Both features are off by
default, and without them the request answers 503.

```json
{"graphs":["https://example.org/graph/hosts"],"context_graphs":[],
 "owner_cut":true}
```

The response has the frames described above. All its facts come from one
published cut of that owner. A change that the owner has applied but not
published is not in the copy. The manifest names the cut, and the source always
signs it. Build the `owner_cursor` for
[`POST /replicate/stream`](#resuming-from-a-graph-set-owner) from it:

| `owner_cursor` | Manifest field |
|---|---|
| `store_id` | `source.store_id` |
| `log_epoch` | `source.log_epoch` |
| `local_tx` | `watermark_tx` |

Resume with the same `graphs` and `context_graphs`. The stream then starts at
the first transaction after the copy.

- `destination` works as above. `tx` and `expected_store_id` are refused with
  422: the published head is the only cut, and the owner follows from the
  graphs.
- The access rules are those of the owner stream. Every scope and context graph
  must belong to one routed owner and be authorized. A grant for one graph does
  not open a sibling graph in the same file. Mixed owners, ROOT and frozen
  graphs are refused with 400, relays with 403.
- The source checks the grant, route, generation and log epoch again after the
  read phase, before it sends anything. It checks the grant before each frame,
  and all four again before the frame that completes the copy (`quipu.asof` or
  `quipu.asof.commit`). After a restore, a changed assignment or a lost grant
  the response is refused, or it ends without its commit frame. Discard an
  incomplete copy and request a new one.
- The ceilings, the spool quota and the single read phase are those of the
  store cut. The time and WAL ceilings count from the moment the source pins
  the owner's snapshot. The read phase also holds one of the configured concurrent central
  reads, because it uses that read's reserved connection. With a concurrency of
  1, other central reads wait or time out until it ends. The owner's own
  readers and its writer stay free. 429 with `Retry-After` means that no
  central read was free.

### `POST /replicate/stream`

The scoped replication stream (design: `docs/design/local-sync-mode.md` §5). It carries, for one stream session, every change in its scope after the follower's cursor. The shared applier (`quipu::applier`) consumes it.

```json
{"graphs": ["https://example.org/graph/hosts"], "context_graphs": [],
 "since": 742611, "expected_store_id": "urn:uuid:...",
 "expected_log_epoch": "urn:uuid:..."}
```

- **Request.** The scope is chosen as for `POST /share/asof`, by the same rules, and has the same `scope_digest`, except that a graph frozen into a pack is refused here (400): the stream serves graphs from the main store only. `since` is the follower's cursor, usually the share's `watermark_tx`; it must lie between 0 and the source's head. Unknown fields are refused.
- **Resume.** Save the signed source's `log_epoch` with the store ID and transaction number. Send it as `expected_log_epoch` on every resume, including through a relay. Send it as well after a signed coverage frame when no transaction has arrived yet, for example because the scope holds no rows. `since` may then still be 0. A relay checks the upstream epoch. A mismatch returns 400 before streaming, even when the transaction number still exists. Take a fresh share and rebuild. Never substitute a newer epoch on an old cursor.
- **Clients that send no epoch.** `expected_log_epoch` is optional, for clients that predate it. A request without it, or with `null`, is served as before the field existed.
  - **Protection such a client does not have:** the source does not compare epochs for it. After a new log epoch, a cursor of the old epoch whose number still exists returns 200 and the rows of the new epoch. The client must compare `log_epoch` in the signed session with the one it saved before it applies any row, and rebuild when they differ. The shared applier does this. A client that does not check mixes two histories without an error.
  - It also gets no signed end from a relay whose source has already ended the epoch: that relay answers 400. A stream that is open at that moment still ends with the signed `epoch_end`.
  - `quipu_replicate_resumes_without_epoch_total` in `GET /metrics` counts admitted requests with a nonzero `since` and no epoch, whatever the answer. It has no labels. A request from `since: 0` is not counted, because a first stream has no epoch to name. An open stream is counted once, when it is opened, so restart the server and let all clients reconnect before you read 0 as "none left". A relay counts its own children.
- **Newer clients, older source.** A source that predates the field refuses it with 422. A relay then logs `HTTP Some(422)` with the advice to upgrade the upstream, keeps its store, retries every 2 seconds and never drops the epoch. Upgrade the source first. See [Breaking changes and corrections](breaking-changes.md).
- **Epoch changes.** An open stream ends with a signed `epoch_end`, including for children requesting shapes. If an HTTP relay misses the end and its resume returns 400, it requests a fresh opening from zero and checks only the signed session for a change of source. It applies no transactions from that probe.
  - A relay records the end once it has verified its source's signature: on an `epoch_end`, or on the opening of a session with a newer epoch of the same store. The record survives a restart of the relay.
  - A child that connects later and sends the ended epoch as `expected_log_epoch` gets 200, a signed session and a signed `epoch_end`. The relay then closes the stream and sends no data. As on every relayed stream, the relay signs with its own key, which is the key the child pins. A child relay then reports `rebuild` from `GET /replica/ready`.
  - Any other request to an ended relay returns 400. So does a request with the ended epoch when the relay stopped for a reason its source did not sign as an epoch end, such as `tx_too_large`. That child relay keeps retrying and, when it requests shapes, reports `shapes_revision_unknown`. Check the relay above it.
- **Graph moves.** A legacy stream refuses a graph or context graph fenced for another owner (400). Existing sessions end on the next boundary check, even if the legacy epoch has not changed. A poll can send a signed `epoch_end` control. A queued proof or heartbeat can instead be dropped and the stream closed. Treat freshness as unknown and never reuse the legacy cursor against the owner. Graph grants do not authorize reading an entire owner store.
- **Authorization.** The same admission rules as `POST /share/asof` apply. A scoped follower receives 403 if any graph lacks a current grant. The source rechecks grants on each poll and before delivering each frame.
- **Response.** Server-Sent Events, one session. Every frame's data carries `session` and `frame_seq`, which starts at 0 and rises by exactly 1. The frames are:
  - `quipu.replicate.session` (signed): `source`, `scope`, `since`;
  - `quipu.replicate.tx`: `source_tx` and the transaction's in-scope `records`, which may span graphs. A transaction too large for one frame is sent as `quipu.replicate.tx.begin`, then parts, then `quipu.replicate.tx.commit`, in the layout of an oversized change transaction. Each part also carries `session` and `frame_seq` inside the text its digest covers;
  - `quipu.replicate.coverage` (signed): `watermark` W. Every in-scope transaction up to W has been sent in this session. It follows each batch, and repeats as a heartbeat every 15 s while idle. A coverage frame proves completeness, never freshness;
  - `quipu.replicate.control` (signed): `kind` (`epoch_end` or `tx_too_large`) and `reason`. The session then ends; the follower rebuilds from a new as-of share.
- **Signatures.** They are hex ed25519 by the server's signing key (the verdict key, `QUIPU_SIGNING_KEY`), over `quipu::replicate_wire::message`. That is the domain tag `quipu-replicate/v1`, then length-prefixed fields. A follower pins the public key out of band.
- **Refusals** are sent before any frame:
  - `400` for a scope the source does not serve, a store identity mismatch, or a `since` that is not a transaction of this source;
  - `400` for an `expected_log_epoch` that is not the source's current epoch (`replication log epoch mismatch, rebuild required`). A relay whose own source ended its log also returns 400, except to a child that names the ended epoch (see **Epoch changes**);
  - `403` when an enrolled store's server holds no valid startup admission. A revoked admission also ends open sessions;
  - `409` with `code: "member_migration_boundary"` when `since` is older than the end of a graph's migration to or from another owner. The body names the graph. Take a new as-of share and follow from its `watermark_tx`;
  - `503` with `Retry-After` for `stream_capacity_exhausted` (the 64 shared stream slots), or `stream_signing_unavailable` (the server has no signing key, so it serves no unsigned stream). `stream_session_unavailable`, `stream_aborted: <reason>` and `stream_closed` are also 503.
- **Limits.** The source polls at most 64 transactions at a time and buffers at most 64 frames per session; a slow follower holds the producer back rather than growing the buffer.

#### Resuming from a graph-set owner

With graph sets and central reads enabled, the same endpoint accepts a
separate request for one routed owner. Both features are off by default.

```json
{"graphs":["https://example.org/graph/hosts"],"context_graphs":[],
 "owner_cursor":{"store_id":"urn:uuid:...","log_epoch":"urn:uuid:...","local_tx":42}}
```

All scope and context graphs must belong to that owner and be authorized.
Only their records are sent. The signed session, transaction and coverage
frames use the owner's identity, epoch and local transaction numbers.
Coverage may advance past a sibling transaction without sending its records.
Applied changes remain invisible until publication. Persist the signed
watermark as `local_tx` only after applying all preceding frames for that
scope. Challenge the session as usual. A restore, changed assignment or lost
grant closes the stream. Treat an unanswered challenge as unknown freshness.

Use a consistent copy of this exact scope and context at one published
owner transaction to start. [`POST /share/asof` with `owner_cut`](#first-copy-from-a-graph-set-owner)
creates it. This endpoint does not: sending `"owner_cursor": null` returns 400
with that explanation. A share of the server's own store and a scalar cursor
cannot establish an owner cut. Do not mix the two request forms. Stale epochs, negative or future transactions, mixed owners,
relays and shape history are refused.

### `POST /replicate/challenge`

`{"session": "<id>", "nonce": "<32 hex>"}` delivers a freshness challenge to an open stream session.

- The session answers with a signed `quipu.replicate.coverage` frame that echoes the nonce. Its W is read after the challenge arrived. The follower's staleness is then at most `now - t_send` on its own clock.
- Answers: `202` when the challenge is accepted into the session's queue; `404` for an unknown or ended session; `409` if the challenge detects a moved graph or changed local log epoch and closes the session; `400` for a nonce that is not 16 bytes; `429` when that queue (8 challenges) is full. A `202` is not proof of delivery: only the signed coverage frame that echoes the nonce is. On a relay, an accepted challenge is answered only after a fresh upstream proof arrives within 5 seconds; if none does, no echo is sent, so a follower must time out and treat the stream as unproven.
- A scoped stream requires the same credential that opened it. A different credential or a revoked grant receives 403 while the session is open.

Legacy file-backed sources use one additional read-only WAL connection reserved for
replication polling. Its single async permit bounds blocking work independently
of query admission; ordinary query readers never borrow it. A challenge can
therefore read the committed head while query admission, ordinary readers, and
the writer are busy. Replication sessions still share this lane and retain
their bounded frame queues and catch-up pages.
Stores without an independent reader retain the ordinary admission and writer
fallback, including in-memory stores and configurations with attachments or
external vector backends.

`quipu_replicate_challenge_seconds{stage="answer"}` measures acceptance to
producer channel enqueue. It does not measure network flush or follower
receipt, so it cannot establish a network delivery latency bound. Deployment
acceptance requires a timestamped challenge/answer measurement at the follower.

### `POST /events/commit`

`{"consumer_id", "offset"}` — durably record a ROOT consumer's cursor, answered
with `{"consumer_id", "committed_offset"}`. Any offset ≥ 0 is accepted, including a **lower** one: that is the explicit replay
knob. A `graph` field is refused (HTTP 400): a server that predates
named-graph events would ignore it and upsert this consumer's ROOT cursor
before answering.

### `POST /events/graph/commit`

`{"consumer_id", "graph", "offset"}` — durably record a consumer's cursor in
one registered committed named graph's event log (the response echoes
`graph`). The same `consumer_id` may also hold a ROOT cursor; the two never
touch. An older server answers this route 404 and writes nothing.

Any nonnegative integer offset is accepted. A **lower** offset rewinds the
cursor, even if the request is a delayed acknowledgement. For example, if
you commit 42 and an older commit of 40 arrives afterward, the saved offset
is 40. The next [`GET /events/graph`](#get-eventsgraph) with the same
`graph` and `consumer` and no `since` resumes strictly after 40. Matching
events at 41 and 42 can arrive again.

Use one checkpoint writer per `(consumer_id, graph)`. Make processing
idempotent, finish and persist the whole page's effects, then commit its
`next_offset`. Wait for confirmation before sending the next commit. A
[stream](#get-eventsstream-and-get-changesstream) frame's SSE ID marks
delivery only. Reconnecting with `Last-Event-ID` never commits progress.

### Refusal events (`write.refused`)

A refused write never enters the graph, so the event log is where the attempt
is recorded (camayoc-0d3 — the incident-rate denominator: how many writes were
attempted and refused, by which gate). Every write-gate refusal — SHACL on the
episode and `/knot` paths, and the policy, authority, OWL and placement gates
in `transact` — appends a `write.refused` event *after* the refused write's
savepoint has rolled back, so the event survives the rollback that the refusal
caused. Recording is best effort: a failure to record never masks the refusal
error itself, so a refusal can go unrecorded.

Payload: `{gate, graph, actor, source, reason, reason_code, shape, client, refused_datums}` where `gate`
is one of `shacl | policy | authority | owl | placement`, `graph` is the
destination graph IRI, `reason` is the gate's own terse text (shape/policy id,
constraint name; truncated at 500 characters), and `refused_datums` counts what
was refused (0 for a refusal recorded without a datum count). The event's `tx`
is the last committed transaction, since the refused write's own was rolled
back.

Deliberately **not** recorded: the refused datum bodies. Refused payloads can
be junk or sensitive — the event stores identifying metadata only.

Refusals inside `speculate` (counterfactual writes) are **not** recorded: the
whole speculation rolls back by design, so a hypothetical write's refusal is
not a real one.

Query via `GET /events?types=write.refused`, or count by gate with the CLI:
`quipu events refusals`. The additive `reason_code`, `shape` and `client` fields
provide bounded classifications and structured attribution. See [write refusal
accounting](write-refusals.md) for counters, `/stats` and reset semantics.

### Expiry events (`entity.lapsed`)

Quipu can tell a consumer when something goes stale, without the consumer
polling. Declare an entity's deadline with one ROOT fact:

```turtle
@prefix quipu: <https://quipu.dev/ontology/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
<https://github.com/example/repo/pull/42>
    quipu:expiresAt "2026-12-19T22:00:00Z"^^xsd:dateTime .
```

Record progress by replacing that fact with a later instant, for example the
last activity plus 48 hours. A writable primary checks once a minute. When the
sweep finds a current `quipu:expiresAt` fact at or past its deadline, it
appends an `entity.lapsed` event with the entity as `subject`. Replacing a
deadline before the sweep finds it cancels that alert. The replacement is a
new fact and can fire separately.

The payload contains `event_id`, `predicate`, `expires_at` and `fact_tx`.
Use `payload.event_id` to deduplicate replays. Quipu generates this UUIDv4
once when it records the event. Several deadlines can share the same
asserting transaction (`fact_tx`) and still have distinct event IDs.

Each fact fires at most once. The `lapse_marks` table records which facts
fired, in the same savepoint as the event, so restarts, repeated checks and
event retention do not repeat an alert. Each check appends at most 500 events,
and the next check continues with the rest. The value must be an RFC 3339
instant with an offset. The check reads the lexical text of a plain string or
of any typed literal, so declare it as an `xsd:dateTime`; the datatype itself
is not checked. A value that does not parse never fires; the server logs the
count of such values when it changes. Only ROOT facts are checked. A check
excludes facts that already fired, but it still reads every current deadline
that has not fired, including future and unparseable ones, so its cost grows
with the number of those. Configured
read-only primaries and replicas never check.

Read a page with `GET /events?types=entity.lapsed` or create a push
subscription on `entity.lapsed`. For continuous delivery from ROOT, open
`GET /events/stream?types=entity.lapsed&since=0&require_history=true`.
On reconnect, replace `0` with the last fully processed page’s `next_offset`.
If the stream reports lost history, follow the
[recovery procedure](#get-events) before advancing the checkpoint.

### Admitted debt events (`shacl.debt_admitted`)

A write can reuse an existing node by name and type when that node was stored
before its shape existed and still lacks a required value. That violation is
pre-existing debt, not something the write introduced, so it does not refuse
the write. The write is admitted, and the issue is returned as a `Warning`
whose message starts with `pre-existing debt (admitted as Warning):`.

The match is exact. The node's pre-state (its stored types and its stored
values on required paths) must report the same focus, constraint component,
path, value and message, plus the source shape when that shape is named. A new
node, a new type on an existing node, a new value, or a violation on another
path is still refused. Admission covers only constraints a node's own data
decides (minimum counts, values, datatypes, classes; never `sh:maxCount`,
whose result does not name a value). The same rule covers stored values judged
by the write-savepoint gate. `sh:node`,
`sh:qualifiedValueShape` and the logical components are never admitted.

On `/update`, with `shacl.validate_on_write` on, a deletion is refused when it
leaves a node violating a `sh:minCount` or `sh:hasValue` that it satisfied
before. **Known gap:** a deletion that breaks a non-local constraint (`sh:or`,
`sh:and`, `sh:xone`, `sh:not`, `sh:node`, qualified counts) is not judged yet.

Each admitted issue appends a `shacl.debt_admitted` event riding the write:
`{shape, message, component, path, graph}`, with the focus node as subject.
`GET /events?types=shacl.debt_admitted` counts admissions, not the debt still
outstanding: an event stays in the log after its node is repaired.

## Fluents

The HTTP adapter over the native fluent writer
([fluent contract](https://github.com/intigraph/quipu/blob/main/docs/design/fluents-v1-contract.md),
[adapter design](https://github.com/intigraph/quipu/blob/main/docs/design/fluent-transport.md)).
These routes are in the source; they do not activate fluents. Valid-time reads
and retention are separate, still-open gates of the contract: neither route
takes a domain time, and no observation is ever rolled up or deleted.

A store must load the fluent shapes and declare the fluent's property binding.
Subscribe to projected value changes over [`GET /feed/ws`](#get-feedws)
with `{"feed": "fluent"}`. No SSE route streams fluent values.

### `POST /fluent/observations`

Append one observation. The body is a closed JSON object of at most 64 KiB
(a larger body is refused with HTTP 413):

```json
{
  "graph": "urn:example:graph",
  "fluent": "urn:example:count",
  "event": "urn:example:event:1",
  "subject": "urn:example:subject",
  "predicate": "urn:example:count-predicate",
  "property_shape": "urn:example:count-shape",
  "as_of": "2026-11-12T01:00:00Z",
  "value": {"Integer": 3}
}
```

`value` is `{"Integer": n}` for max and sum fluents (sum values are increments)
or `{"Term": "<iri>"}` for latest and set. A missing field or an unknown one,
including a caller-supplied writer, transaction or recording time, is rejected
with HTTP 422 before the identity check.

The request needs an authenticated writer IRI: a registered named bearer whose
principal is an IRI. An open-write server, an anonymous request and a legacy
shared token supply no such identity and get HTTP 401
`authenticated writer IRI required`; the identity is never taken from a
header or the body. A scoped writer needs the `fluent_append` operation on a
grant for `graph`, and ROOT is never grantable
([scoped writers](scoped-writers.md)). The graph must already exist.

Success returns `{"tx": 123}`. Repeating the same event with the same content
returns the original transaction and appends nothing; changing an existing
event's content is refused. Validation refusals (an unknown graph, a property
shape that does not select the subject, an invalid IRI) return HTTP 400. A
transport timeout is indeterminate: keep the event ID and bytes and retry them
unchanged.

### `GET /fluent/current`

```bash
curl -s 'http://localhost:3030/fluent/current?graph=urn:example:graph&fluent=urn:example:count'
```

Both `graph` and `fluent` are required, and no other parameter is accepted
(HTTP 400 otherwise; there is no `as_of` or other domain-time parameter).
Returns the fluent's current value under its declared policy, at the store's
latest transaction:

```json
{
  "graph": "urn:example:graph",
  "fluent": "urn:example:count",
  "policy": "sum",
  "current": {"values": [{"Integer": 3}], "produced_by": ["urn:example:event:1"]},
  "producing_txs": [123],
  "snapshot_tx": 130
}
```

An unknown graph, an undeclared fluent or an invalid IRI returns HTTP 400; an
absent declaration is an error, never a zero. The read creates nothing.

It is an ordinary read. It is open unless the server sets
`read_auth = "bearer"` ([Require credentials for reads](#require-credentials-for-reads)),
in which case it needs a store credential. The default-off
[scoped-reads profile](scoped-reads.md) does not offer it and refuses it.

## Linked-Data Surface

Standards-flavoured read endpoints for semantic-web tooling.

### `GET /changes`

Returns fact-level change records after the optional `since` transaction
(default 0, the beginning). `limit` counts whole transactions, default 100,
clamped to `1..=10_000`. `capture` selects `new_values` (the default),
`old_and_new_values`, or `new_row`; `graph` optionally scopes the feed to one
graph IRI, and an IRI the store has never seen is refused (HTTP 400); `predicate`, `subject` and
`member` narrow it as on `GET /changes/stream`. The response includes `next_tx`
and a watermark so consumers can distinguish an idle feed from a stalled one.
With `member`, one page walks at most 256 transactions: a page that reaches
that bound returns what it kept (possibly no records) with `next_tx` at the
last transaction walked, and the next page continues from there.

A graph migration can introduce a durable **member migration boundary** without
changing the file's `log_epoch`. A cursor before the crossing (or inside its
transaction range) cannot resume that member graph. Pull returns HTTP 409 with
`code: "member_migration_boundary"`, `graph`, `boundary_tx`, `member_generation`,
`reason`, and `restart: {graph, since, member_generation}`. Rebootstrap that
graph at the restart coordinate, then resume with `since` from the response;
do not merely skip unapplied data. ROOT and unrelated graph scopes continue
normally. Predicate, subject and membership filters do not bypass the boundary.
An all-graphs page refuses only when its requested transaction interval spans
a boundary and reports `all_graphs: true`.

SSE and WebSocket resumes use the same check, including replay from the shared
ring. They emit one terminal `quipu.error` frame whose data is the same JSON
refusal; it carries no cursor ID and acknowledges nothing. A migration and its
restart marker commit atomically, including a migration that writes no facts.
These boundaries are local to the file's history and are excluded from
reconstruction shares, whose fresh log epoch requires readers to bootstrap.

### `GET /entity/{iri}`

Both `GET /entity/{iri}` and `GET /entity?iri=…` check for substrings in
`Accept` in this order, regardless of quality weights.

1. `application/ld+json` or `application/json` selects JSON-LD.
2. `text/turtle` or `application/x-turtle` selects Turtle.
3. Otherwise the server returns an HTML preview card.

Pin the format with `GET /entity/{iri}/json`, `GET /entity/{iri}/ttl` or
`GET /entity/{iri}/html`. JSON-LD defaults to a compact `@context` generated
from the shape-history prefix bindings described under `/query`. For full
IRIs without a compact context, set `expanded=1` or `expanded=true`. Use
the query form to encode slashes and fragments safely.

```bash
curl -sS -G localhost:3030/entity -H 'Accept: application/ld+json' \
  --data-urlencode 'iri=https://example.org/resource#1' --data 'expanded=1'
```

### `POST /spotlight`

Send a string `text` and optional numeric confidence threshold (default 0.5).

```json
{"text":"Ada wrote a program.","confidence":0.9}
```

The response echoes `text` and lists `annotations` with surface text, IRI,
type, confidence and byte offset. The generation cache reads current ROOT
labels and asserted types, excluding named graphs and attached packs.
A cold fill streams indexed rows with a 10-second budget and row limits.
If another request holds the cache lock, the server can return an empty
annotation list even when the text contains a known entity.

### `GET /fragments`

Omit unused selectors. Empty values still bind a selector. Supply bare IRIs
for `subject` and `predicate`. An `object` beginning with `http://`, `https://`
or `urn:` is an IRI. Other objects are strings.

```bash
curl -sS -G localhost:3030/fragments \
  --data-urlencode 'predicate=http://www.w3.org/2000/01/rdf-schema#label' \
  --data 'object=Ada&page=1&pageSize=25'
```

The JSON response includes `triples`, `totalCount`, `page` (default and
minimum 1) and `pageSize` (default 100, capped at 1000). Use a positive size.

### `POST /reconcile`

Send `{}` for the OpenRefine service manifest. For a batch, supply a
`queries` object keyed by your query IDs.

```json
{"queries":{"q0":{"query":"Ada","type":"Person","limit":3}}}
```

Read candidates from `q0.result`. Each query defaults to five candidates.
The optional `type` filters by case-sensitive substring of the type IRI.
An exact case-insensitive label or IRI short-name match scores 100 and
sets `match` to true. Other case-insensitive substring matches score
80 times the lowercased query's byte length divided by the longer of the
lowercased label and short-name byte lengths, capped at 95. This scoring
is independent of `/resolve`.

### `POST /search_query`

Retrieve up to 100 distinct seed IRIs before evaluating a SPARQL SELECT.
`seed_limit` defaults to 20 (range 1–100). Give `seed_variable` without
the question mark (default `s`) and use it in the graph pattern.
Subqueries are unsupported.

```json
{"query":"Ada","sparql":"SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 10"}
```

`mode` defaults to `keyword`, which needs no embeddings. Use `semantic` for
vector retrieval or `hybrid` to combine both rankings with reciprocal rank
fusion (`k = 60`). Seed ranks and bounded completeness accompany the query
result. Optional `valid_at`, `entity_type` and `group_ids` scope the search.
`query_options` passes other `/query` options, but not `query`, `tx`, `valid_at`
or `federated`. See [the request and scope contract](https://github.com/intigraph/quipu/blob/main/docs/design/search-rooted-sparql.md).

## `GET /graph/writer-instance`

Authenticated owner observation of one committed named graph's writer
instance, used to enroll a [scoped machine writer](scoped-writers.md) without
stopping the listener (`src/server/writer_instance.rs`). The only query
parameter is `graph`; any other parameter is refused.

```bash
curl -s -H "Authorization: Bearer $TOKEN" \
  "localhost:3030/graph/writer-instance?graph=https%3A%2F%2Fexample.org%2Fgraphs%2Fanswers"
```

```json
{"store_id": "urn:uuid:…", "graph": "https://example.org/graphs/answers",
 "generation": "<64 hex>"}
```

- A request without an authenticated principal returns 401, even if the router
  was mounted without the usual guard.
- An empty `graph`, or one longer than 2048 bytes, is refused as an invalid
  value before the store is read.
- ROOT, an unregistered graph, a pack-sourced graph, a frozen graph or a graph
  without a writer pin returns 403 `scoped writer denied`
  (`src/store/writer_scope.rs`: `writer_graph_instance`).

The route creates no graph, grant, term or pin. The CLI equivalent is
`quipu graph writer-instance <iri>`.

## Cross-graph alignment: `POST /align/propose`, `/align/decide`, `/align/apply`

The HTTP transport for [concept alignment](../sharing/align.md). Each route
calls the same function as the matching MCP tool (`quipu_align_propose`,
`quipu_align_decide`, `quipu_align_apply`) and takes the same JSON arguments
(`src/server/align.rs`).

| Route | Body | Effect |
|---|---|---|
| `POST /align/propose` | `graph_a`, `graph_b` (required), `mapping_set_id` | Read. Scores candidates between two existing named graphs and returns `set_tsv` (SSSOM) and `expected_version`. An unknown graph IRI is refused, not treated as empty. |
| `POST /align/decide` | `set_tsv`, `reviewer`, `decisions` (all required); each decision has `subject_id`, `object_id`, `decision` (`accept` or `negate`) | Read. Touches no store. Returns the decided set and its `expected_version`. |
| `POST /align/apply` | `set_tsv`, `graph_a`, `graph_b`, `expected_version` (required), `actor` | **Write.** Records accepted pairs as `owl:sameAs` and negated pairs as `quipu:distinctFrom` in a derived alignment graph. |

Only `apply` writes. `expected_version` must be carried from `propose` or
`decide`; the server never recomputes it, so a concurrent decision is refused
rather than silently overwritten. `propose` and `apply` both take the store
handle for the duration of the call, and only `apply` commits.

## Local ownership staging

Inspect an existing database locally with `quipu store status --db ./graph.db`.
This opens it read-only. A legacy store without ownership records returns
`{"ownership":"INACTIVE"}`. Ordinary startup and replication grant no ownership.
Explicit native adoption persists an `ownership_enforcement` marker and a
verified filesystem binding. A valid adopted store reports `ENFORCED`.

A raw copy retains the marker. Without a matching binding, opening that copy
fails, as does opening a store with partial or malformed ownership records.
Reconstruction shares exclude ownership authority and the binding.
There is no HTTP route for adoption.

## Version-pinned shape mappings

`POST /mapping/propose`, `POST /mapping/decide`, and `POST /mapping/apply`
expose the master-side mapping lifecycle. All three are owner-only on servers
using scoped read authorization. Preparation grants no graph access.

`/mapping/propose` takes a single `mapping` object containing an `id`, a registered
named `graph`, explicit `maps_from` and `maps_to` graph arrays, exact `pins`,
and correspondence `rows`. Each pin specifies `registry` (`shapes` or
`ontologies`), `name`, `valid_from`, and canonical RDF `digest`. Each row carries
`subject_id`, `predicate_id`, `object_id`, `mapping_justification`, `author_id`,
and `quipu_review`. The response binds the complete proposal to an
`expected_digest`; proposing writes no transaction or decision.

For `/mapping/decide`, pass the entire proposal response as `proposal`, a
`reviewer` IRI and exactly one decision per proposed row. At least one
decision must accept a row. For example, given a reviewed single-row
proposal saved as `proposal.json`, use `jq` to build the request.

```bash
jq '{proposal: ., reviewer: "urn:example:reviewer",
     decisions: [.mapping.rows[0] | {subject_id, predicate_id, object_id, accept: true}]}' proposal.json
```

The response includes `declined_rows`, the accepted `mapping` and its new
`expected_digest`. Each accepted row gets the reviewer as `author_id`,
`quipu_review` set to `accepted` and `mapping_justification` set to
`semapv:ManualMappingCuration`. This step records no transaction and grants
no permissions.

`/mapping/apply` is a write. For application, supply `action: "apply"`, the
accepted `mapping` object, its exact `expected_digest`, a declared `actor` IRI,
and optionally an existing named `operations_graph`. The default operations
graph is `urn:quipu:graph:operations`. It must exist and be separate from
the mapping graph and every graph in `maps_from` and `maps_to`. The actor
must match every accepted row's `author_id`. For the reviewer above, build
the apply body from the decision response saved as `decided.json`.

```bash
jq '{action: "apply", mapping, expected_digest, actor: "urn:example:reviewer"}' decided.json
```

Write authority and validation apply to both graphs. Application records its
lifecycle decision and `MappingRecord` in the same transaction as the mapping.
For retirement, supply `action: "retire"`, the mapping IRI as `mapping`,
`expected_digest`, and `actor`. Retirement closes validity and retains history.

Allowed correspondence predicates are `owl:equivalentClass`,
`owl:equivalentProperty`, `owl:inverseOf`, `rdfs:subClassOf`, and
`rdfs:subPropertyOf`, expressed as full IRIs. Chains and conflicting rows are
refused. Receipts report `assert_writable` per target term: only a unique,
invertible inverse across active mappings in overlapping target scope qualifies.
Flagged and retired mappings report false. Exact application replay returns the
original application record without resurrecting a retired mapping.

Closing a pinned registry version flags affected mappings and records the old
pin, replacement versions, lifecycle record, and `mapping.flagged` event in the
same transaction. No mapping is automatically repinned. Explicitly proposing and
applying the replacement pin produces a different digest. Loading mapping
vocabulary alone creates no mapping, replica, scoped view, or grant.

### Graph-set query refusals

For central `/query` composed reads, each request emits the query start line
and a correlated query observation. Successful responses record the query shape
and logical result count; failed responses retain the shape with an unknown
result size. Member capture failures, changed publication bindings and exhausted
composition admission return HTTP 503 with `outcome: "incomplete-read"`.
Evaluation, response-size and view refusals retain the ordinary query error
status (400, or 403 for policy denial); expired deadlines return 408. Query
complexity limits and a `GROUP BY` that stops early because it cannot finish in
time return 422.

When configured, `POST /graph-sets/query` checks the query's `GRAPH`, dataset
and `SERVICE` scopes against the authorized selection before physical owner
capture. A scope denial returns HTTP 403 with only
`{"error":"composed read denied"}` and no composition-cut header, head or
selection metadata. It does not expand the request to another graph.

Owner capture, file placement fences, I/O and unavailable or unverifiable
reads remain HTTP 503 with
`{"error":"composed read unavailable","outcome":"UNKNOWN"}`. These failures
are not policy decisions and do not carry a composition cut.
