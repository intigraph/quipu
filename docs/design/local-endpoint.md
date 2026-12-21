# One local HTTP endpoint for a relay and writable minis

**Status: the routing core, its listener and `quipu-server --local-endpoint`
are implemented; the continuous relay tail is not.** See
[Implementation status](#implementation-status). One listener per host serves the
[Quipu HTTP API](../book/src/reference/rest-api.md). A client chooses a
dataset and an operation. The server chooses the store. A successful local
write means the mini committed it. Only a home receipt proves publication.
Implementation waits for design approval and qualification of the relay.

> **What exists versus what this proposes.** The pieces this design would
> compose exist separately: exact graph-set membership planning
> (`src/graph_catalog/graph_sets.rs`), a standalone unbound mini identity and
> member atomicity (`src/store/mini_quipu_unbound.rs`), `/set` refusing a
> `graph` field, and relay-only source headers with 400/409 freshness
> refusals (`src/server/relay_reads.rs`). The unified listener itself is
> **not built**: no single catalog of the three store kinds, no per-host
> UID/token, no local write grants, no one-owner dispatch of version, shapes,
> query, search, knot and episode, no 401/400/403/409/503 table as a whole,
> and no lease issuance. The opt-in scoped read and scoped writer profiles are
> separate, per-instance options; they are not this endpoint and are no tenant
> guarantee. Socket paths, `127.0.0.1:3031` and the client recipes below are
> illustrative. Component tests do not establish whole-listener readiness.

## Catalog and authority

Build a host-local view with the exact membership checks of
[GraphSetCatalog](../../src/graph_catalog/graph_sets.rs) and the fencing and
snapshot rules of [per-graph stores](per-graph-writable-stores.md). Keep the
home catalog unchanged. A bound mini owns local proposals only, as required by
[mini-Quipu](mini-quipu.md). Never enroll it as another home writer.

Extend the local manifest with the following fields. Publish a validated
generation atomically. Retain the physical route's opaque file ID, store ID,
epoch, generation, schema and policy revisions, owner fence and resource limits.

| Field | Required invariant |
| --- | --- |
| `kind` | Exactly one of `relay`, `bound_mini`, `standalone` per set |
| `members` | Explicit non-ROOT graph IRIs with access mode and policy pin. One physical owner per member across the host |
| `references` | Read-only links to admitted relay members for bound minis. No duplicate membership or write rights |
| `base` | Signed coverage lineage and slice revision for relay, registered fork and fixed base cut for bound mini, `UNBOUND` for standalone |
| `grant_revision` | Pin to owner-managed principal, exact graph, operation and expiry grants |
| `actions` | Closed list of operation classes with disposition `local` or `home_required` for `relay` and `bound_mini` only. Reject this field on `standalone` |

For example, the shared relay holds the approved slice including read-only
Seeds. A bound set for A holds `urn:example:lead:a:work` and
`urn:example:lead:a:draft`. B has distinct IRIs and a separate file.
A's private capture uses a third set with `urn:example:lead:a:private`.
Record relay references separately from fork contents. Tailing never changes
the merge base. Preserve whole-set membership at fork and promotion.

Reject duplicate owners, partial sets, invalid identities and conflicting
action rules before activating a generation. Never derive paths from IRIs.
Treat ROOT as a separate relay binding only when explicitly admitted and
authorized. A mini's internal default graph never becomes endpoint ROOT.

Authenticate the Unix peer UID against a local principal map. Shared UIDs
require distinct authenticated local tokens, as does loopback HTTP. Reject
conflicting credentials. Neither a declared actor nor a client name grants
authority. Apply [graph read authorization](graph-read-authorization.md)
before planning, ranking, metadata access or cache lookup. Extend the guarded
grant schema and shapes with independent local write operations. Require a
current grant for every affected member, including generated provenance.
Fence commits and response release against revocation and catalog changes.
Key caches by principal, grants, generation, dataset and snapshot. Tenants
cannot edit grants, labels, routes or shape pins through data calls.

## Route table

Reuse HTTP methods, bodies, successful response shapes and native validation.
The following restrictions and machine-readable errors define the local profile.
Advertise capabilities in `GET /version`. Deny unlisted operations.

| Request | Destination and result |
| --- | --- |
| `GET /version` | Local build and supported contracts only. No tenant inventory |
| `POST /shapes` | List authorized pinned shapes. Load and remove require home administration |
| `POST /query` | One scoped evaluation over selected relay and mini snapshots |
| `POST /search` | Keyword over exactly covered authorized indexes. Hybrid and semantic use the fallback below |
| `POST /knot`, `POST /episode` | Validate the complete mutation and commit once through the selected mini writer |
| `POST /set` | Preserve the current ROOT-only contract. A supplied graph returns 400. An implicit ROOT write is refused locally |
| Declared governed action on `relay` or `bound_mini` | Return 403 `home_required` with `target: "main"`. Publication requires a separate explicit home request |

The [current set contract](../book/src/reference/rest-api.md#post-set)
precludes graph-scoped local supersession. Before enabling that use case,
add named-graph support to the common API and test parity on both servers.
Then route an explicit target through the same mini checks and atomically
supersede only inside that graph. Never strip a graph field or infer one from
the caller. Graphless legacy writes cannot migrate by changing a URL alone.

### Write admission and refusals

1. Authenticate and parse the entire request. Require an exact target for
   every mutation. Resolve any request-level graph and item-level targets
   consistently. Include retractions, derived writes and generated companions.
   Reject conflicting declarations before opening a writer.
2. Check authority for every target and reject batches spanning owners before
   classifying actions. A `standalone` set has no home and publishes nothing.
   It admits every validated operation class locally, including private
   operator messages and directives. Never return `home_required` for a
   standalone target. To issue an authoritative action, the caller must
   explicitly select home in a separate request. Never redirect a capture.
3. Only for `relay` and `bound_mini`, classify the validated content of the
   entire batch using the trusted action table. Decisions, directives,
   operational rules, actionable work changes and alerts require home even
   when addressed to a bound draft. Refuse direct relay writes and admit
   only declared local operations on a bound mini.
4. Commit to one writable set. Check shape
   revision, grant revision and owner fence inside the writer. Run ordinary
   validation and provenance handling. Acknowledge after durable commit.
   Preserve native completion and reconciliation semantics on timeout.

Return JSON with `error` and stable `reason`, also filling the required
`reason_code` for knot client errors. These proposed refusals precede mutation.

| HTTP | Reason | Condition |
| --- | --- | --- |
| 401 | `local_identity_required` | Missing or invalid local binding |
| 400 | `graph_required`, `ambiguous_target` | Missing or conflicting target |
| 403 | `graph_not_authorized` | Hidden or ungranted graph, including unknown targets for ordinary callers |
| 403 | `read_only_graph`, `action_not_allowed` | Direct relay write or unclassified action on a relay or bound mini |
| 409 | `unowned_graph`, `multiple_owners` | Authorized target lacks a route or batch spans owners |
| 403 | `no_export` | Attempt to transfer restricted data |
| 503 | `owner_unavailable`, `validation_unknown` | Unreachable or unfenced owner, missing required shape or reference evidence |

Never retry against another store. The caller retains its spool on refusal.
A lost acknowledgement after dispatch is indeterminate. Reconcile the original
attempt before retrying. The endpoint stores no production bearer and never
forwards request bodies, even on a home-required result.

### Local-only data

Use [standalone mode](mini-quipu-cli.md#phase-2-adapter-configuration-and-reconciliation)
with no home binding or references. Admit only the exact graph and, if
declared, its native derived provenance companion. Require
`quipu:policyClass "no-export"` in `urn:quipu:graph:meta` for both before
admission. Verify the pin on reopen. Missing or changed policy closes the route.
Apply the [graph label join](graph-labels.md) to derived results.

Enforce the obligation at registration for outbound sync and again at export,
relay, binding, changeset creation and merge-back, including direct CLI paths.
Refuse before serialization or network access. Reject attempts to rebind,
rename or promote restricted members, including mixed sets. Keep payloads
out of remote telemetry and embedding services. A bound mini may use the
existing explicit signed [merge process](merge-reconcile.md) with fresh home
authorization and atomic conflict handling. There is no automatic promotion.

## Reads, containment and freshness

The design targets independent availability for each owner. The current
[query path](../../src/local_endpoint/read.rs) checks an explicit graph
grant first, then [attaches and verifies](../../src/local_endpoint/compose.rs)
all sets granted to the principal before resolving the full dataset. A
failure in an unselected but granted set can therefore return 503
`graph_unavailable` for the whole query. Keyword search opens only the
selected owner.

The target is to resolve the parsed dataset before opening readers.
Omission means ROOT only.
Respect `graph`, `FROM` and `FROM NAMED`. Prove every possible source,
including nested patterns and search expansion, lies within the authorized
selection. Bound `GRAPH ?g` to that selection. Reject unbounded variables,
union-all, `SERVICE` and undecidable scope with 403 `scope_not_contained`.
Never narrow a request silently. Filter before scoring, counting or limiting.

Pin a common local snapshot across selected owners with a bounded deadline.
Evaluate joins once with logical RDF terms across files. Return graph IRIs
per row and per hit alongside existing bindings and scores. For joins and
aggregates carry all contributing graphs through projection and deduplication.
Use row labels for policy and freshness, with a parallel graph list per row
when the binding omits the graph. Refuse unsupported provenance plans.
A subsequent read after an acknowledged draft sees its commit or a newer
head, independent of relay progress. Require keyword index coverage through
that head or return 503 `index_unknown`.

For relay participation use the [replica contract](crew-host-read-replica.md)
on the very snapshot read. Return `X-Quipu-Replica-Source-Tx`,
`X-Quipu-Replica-Source-Time` and `X-Quipu-Relay-Staleness-Ms`, including
literal `unknown` for unproved values. They describe relay coverage only.
Keep local heads separate. Never compare mini transactions to source numbers.
Reject malformed or repeated `X-Quipu-Min-Source-Tx` with 400. If the signed
coverage cursor is absent or below the minimum, return 409
`min_source_tx_not_covered` with held `source_tx` or `unknown` and no rows.
A mini-only read cannot prove a source minimum.

If a selected backend cannot serve, return 503 `graph_unavailable` with
`UNKNOWN` for affected authorized graphs. No partial rows or false empty
answer. The target is to keep unrelated owners usable. A disconnected yet valid retained
snapshot can still answer covered reads with its stated age.

The current endpoint checks only whether every selected graph belongs to
the relay when setting `retry_allowed`. It cannot tell whether the query
text is safe to export. Clients must verify both scope and query before
sending anything to main. The following is the target retry policy.

Without complete local vector coverage, return this proposed HTTP 409 for
hybrid or semantic search, including defaults resolving to those modes.

```json
{"error":"Vector coverage unavailable","reason":"main_fallback_required",
 "target":"main","mode":"hybrid","retry_allowed":true}
```

Echo the actual mode. No hits, keyword substitution, redirects or automatic
retry. Allow explicit retry only for an exportable, home-equivalent scope
and query. Set `retry_allowed` false for local drafts or restricted inputs.
Never send private terms home. Main cannot answer for unpublished edits.

## Provisioning and clients

The host supervisor (`st`) provisions one restricted Unix socket, owner-only
manifest and store directories, principal mappings, local credentials and
per-tenant budgets. It registers each mini through the existing lifecycle,
checks relay identity, coverage, grants and shape pins, then publishes readiness
per route. The separate relay applier retains its scoped replication credential.
Rotate local tokens and generations atomically. On rollback drain and fence
writers, withdraw the listener and retain files and spools for reconciliation.
Keep local-only capture offline until restored.

Use HTTP over the socket with a socket-capable transport. For URL-only clients
enable an authenticated loopback listener on the same service, for example
`http://127.0.0.1:3031`. Never bind a public interface.

| Client | Configuration |
| --- | --- |
| st | Set the local QuipuRegistry `server` to the base URL for local operations. Target standalone graphs for private captures. Select home explicitly for authoritative actions |
| Seeds | Use `--quipu http://127.0.0.1:3031` for scoped reads. Send actionable changes through the home writer |
| ingest-episode | Set its Quipu base URL to the listener and supply the existing explicit destination graph for staged episodes |

Use the existing HTTP credential mechanism with a local token on loopback.
No consumer-specific routes. Verify each client preserves refusal bodies and
does not resend local-only operations to a default server.

## Delivery slices and acceptance

1. **Catalog and identity.** Start with two tenants sharing the relay and
   identical sentinel text in separate drafts. Reject duplicate membership
   and mismatched epochs. Probe B as A via direct graph, join, search, counts,
   warm cache and shapes. Responses must match an invisible graph. Revoke A
   mid-read and mid-write and verify no release or commit after the fence.
2. **Local writes.** Exercise all three clients and compare HTTP fixtures with
   home. Commit a draft, immediately query and keyword-search it as A, reopen
   and repeat. B and home see no draft. Post a valid `Directive` knot via
   `POST /knot` to A's standalone no-export graph. Verify a successful commit,
   local read-back after reopen, unchanged home head and facts, and zero
   outbound bytes. Send a separate synthetic directive to a bound draft and
   expect 403 `home_required`. For each refused write compare store
   heads, facts and outbound requests before and after. All stay unchanged.
   Stop A's owner and verify refusal, retained spool and continued B service.
3. **Composition.** Join a relay fact to a draft and assert both source IRIs.
   Check scoped variable success and out-of-slice refusal. At cursor 41 request
   41 then 42, expecting success then 409. Advance coverage past an unrelated
   transaction and retry. Race a tail update against a pinned read and verify
   headers match rows. Measure relay lag p95 below five seconds under load.
   Test unavailable graphs and both vector modes with a keyword match present.
4. **Publication boundary.** Promote a bound proposal explicitly, verify home
   read-back and test an atomic conflict hold. Repeat with standalone data,
   companion, mixed results and direct merge entry points. Assert refusal,
   zero outbound bytes and unchanged home state across restart. Qualify local
   semantic search separately when embeddings and coverage proof are available.

## Implementation status

`quipu::local_endpoint` implements the routing core as a library and, with
the `server` feature, `local_endpoint::listen` serves it over HTTP. The core
takes an already authenticated local principal and returns a status, a JSON
body and headers. `quipu-server --local-endpoint <config.toml>` starts the
listener; no supervisor starts it yet.

- **Catalog.** `LocalManifest` validates the `relay`, `bound_mini` and
  `standalone` kinds, references and action tables, and rejects an action
  table on a standalone set. Grants are per principal and exact graph, and a
  write grant on a relay member is refused. Every set is admitted through
  `GraphSetCatalog`, which refuses duplicate membership, ROOT and two routes to
  one file. `LocalEndpoint::open` refuses a missing file, a store identity or
  epoch that differs from the manifest, an unregistered writable member, a
  standalone member without its `no-export` pin, and two files that share a
  term space.
- **Writes.** `knot` checks identity, the exact target, authority and the
  catalog route, then the set's kind, before any writer opens. A relay member
  returns `read_only_graph`. A standalone set commits every validated class
  and never returns `home_required`. On a bound mini, classes come from the
  `rdf:type` of every subject. The reserved `untyped` key covers a subject with
  no type. A `home_required` class returns 403 with `target: "main"`, and an
  undeclared class or unreadable payload returns `action_not_allowed`. The
  writer checks the store identity and log epoch against the manifest inside
  the transaction for both `knot` and `episode`. It also rechecks the
  standalone no-export pin. Cached writers verify that the configured path
  still names the open file before execution and again before commit or
  keyword result release. A moved or unverifiable file fails closed.
- **Composition storage.** Provision `state_dir` as a private directory under
  trusted parents that other accounts cannot replace. On Unix use mode 0700
  and the endpoint account as owner. Existing databases, SQLite sidecars and
  leases must be regular, singly linked files owned by that account with no
  group or other access (0600). On Windows restrict access with the directory
  ACL. Links are refused. The endpoint rechecks storage on reuse and restart.
- **Reads.** Each principal gets a private composition file that attaches,
  read-only, only the sets it holds grants on. A probe for another tenant's
  graph therefore gets the same answer as a probe for a graph that does not
  exist. `admitted_scope` proves containment before evaluation and returns
  `scope_not_contained` for an unbounded dataset, `GRAPH ?g` without
  `FROM NAMED`, or `SERVICE`. IRIs that two attached files share are interned
  in the composition so joins meet across files. If a newly shared IRI lacks
  a canonical term on the reader snapshot, the request returns 503
  `graph_unavailable`. The next request refreshes the vocabulary.
  Each relay set requires both `upstream_store_id` and `upstream_log_epoch`
  in the manifest, independent of its local `store_id` and `log_epoch`.
  Queries and keyword searches report a cursor in the replica headers only
  when both upstream pins match coverage on the evaluated snapshot. A new
  upstream epoch requires a new manifest generation. Staleness stays `unknown` because this process holds no
  freshness proof. `X-Quipu-Min-Source-Tx` gets 400 when malformed or
  repeated, and 409 `min_source_tx_not_covered` when not covered, including
  every mini-only read. Without a requested minimum, missing matching relay
  coverage allows a query with `unknown` source headers, while a relay
  keyword search returns 503 `index_unknown`.
- **Search.** Keyword search runs over exactly one owner's members with a
  complete scoped index, or returns 503 `index_unknown`. A draft is searched
  on its writer's connection, so a write is visible as soon as it is
  acknowledged. Each keyword search verifies the store identity and log
  epoch on the search snapshot, including on a cached writer connection.
  A search across owners returns 409 `multiple_owners`.
  Any mode other than `keyword` returns 409 `main_fallback_required`
  with the mode echoed (default `hybrid`). A true `retry_allowed` indicates
  relay membership alone. The endpoint never forwards the query.

- **Listener.** `bind_unix` creates an owner-only (0600) socket and refuses
  an existing path. `serve_loopback` refuses any non-loopback bind. Every
  request authenticates before routing and fails closed with 401
  `local_identity_required`. It needs exactly one `Authorization: Bearer`
  header. On the socket the kernel peer UID must match the credential's UID.
  On loopback only credentials marked `loopback` count. `LocalAuth` holds
  SHA-256 token digests only, refuses two credentials sharing a token and
  redacts them in `Debug`. No credential is logged or echoed. Routes are
  `GET /version`, `GET /metrics`, `POST /query`, `/search`, `/shapes`,
  `/knot` and `/episode`. Anything else returns 404 `operation_not_local`.
- **Starting from the binary.** `quipu-server --local-endpoint <path>` is the
  only way the binary serves this profile, and it takes no other option. It
  never opens the main store or binds the main listener. The TOML file names
  `manifest`, `socket`, `credentials` and an optional `loopback` address, and
  rejects unknown fields. The manifest and the credential file (a JSON list of
  principal, `token_sha256`, `uid` and `loopback` entries) must be regular
  files with no group or other permission bits. An empty credential list, a
  failed manifest activation, a non-loopback address or an existing socket
  path refuses startup before anything is served. On SIGINT or SIGTERM both listeners drain active
  requests. Dropping the listener, cancelling its task, or leaving startup
  after a bind error also triggers cleanup. Cleanup removes the socket only
  if the path still names the original device and inode. A socket left by
  an abrupt process exit must be removed by the
  supervisor, never replaced by the listener.
- **Shapes.** `POST /shapes` reads the shapes stored in every set holding a
  member still granted to the principal, and never opens another tenant's
  file. `list` (the default) returns each shape set's name, `loaded_at`, the
  principal's granted `graphs` in that set and a `sha256` pin over its
  Turtle. `get` adds the Turtle for one `name`; a name only another tenant
  holds returns the same 404 `shape_not_found` as a name nobody holds.
  `vocabulary` returns the sanctioned classes of those sets. `load` and
  `remove` return 403 `home_required` with `target: "main"`, and an unknown
  action returns 400 `unsupported_action`. A revocation while shapes are read
  releases nothing from the revoked set.
- **Episodes.** `episode` uses the `/knot` admission order with the
  episode's `graph` as the exact target. On a bound mini each node's type,
  expanded in the manifest's `base_ns`, is classified through the same
  action table. A governed class returns 403 `home_required` with
  `target: "main"`. A standalone set commits every validated class.
- **Revocation fences.** `revoke_grant(principal, graph)` and
  `revoke_binding(set_id)` take effect at the next check. Admission, the
  commit check under the writer lock and the release check after a read is
  evaluated all see the revocation. A write revoked while it waits for the
  writer commits nothing. A read revoked mid-evaluation releases no rows and
  answers as a fresh request would. Revocations are monotone within a
  generation. Restoring access needs a new generation.
- **Graph IRIs per row.** A query answer carries `graphs`, a `row_graphs`
  list parallel to `rows` or `triples`, and `graph_provenance`. With one
  admitted graph each entry is `exact`. With several, a SELECT is attributed
  exactly: on the same snapshot, a companion query wraps every default-graph
  triple pattern in `GRAPH ?v` with `?v` held to the default graphs, copies
  every explicit `GRAPH` into a fresh variable and drops the outer `LIMIT`,
  `OFFSET` and `DISTINCT`. Each row's entry is the union of the graphs of
  every derivation with that row's projected bindings, so a relay-to-draft
  join names both graphs and a row matched wholly in the draft names only
  the draft. Joins, `UNION`, `OPTIONAL`, `MINUS`, `FILTER`, `BIND`, `VALUES`,
  sub-selects and `GRAPH ?g` bounded by `FROM NAMED` are attributed.
  If the companion adds default graphs to the named graphs, `MINUS` falls
  back to `dataset` because its right side could remove valid derivations.
  If a compact graph name also identifies another selected graph, both
  compact and verbose responses use `dataset` to avoid misattribution.
  Volatile expressions such as `RAND()`, `UUID()` or `NOW()` also force
  `dataset`, since the companion could see different matches.
  Property paths, aggregates, nested limits, `EXISTS`, nested `GRAPH`,
  CONSTRUCT, a truncated companion or any row without a matching derivation
  keep the whole admitted dataset (`dataset`), a conservative superset for
  policy and freshness checks. Every search hit names its `graph`, and a hit
  that cannot be attributed is refused with 503 `provenance_unknown`.
- **Relay lag.** Each read that sees a relay coverage cursor past the last
  one seen records the delay from that watermark's source time. `relay_lag()`
  returns the nearest-rank p95 over the last 4096 samples. `GET /metrics`
  exposes it as `quipu_local_relay_lag_p95_ms`. A test advances coverage
  while four readers run joins and checks a p95 under five seconds.

Not yet implemented: exact provenance through aggregates and property
paths, and the continuous relay tail subscription. The tail waits for the
feed cursor resume work rather than duplicating it.
