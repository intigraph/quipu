# Configuration

The default-off scoped current-read profile is documented in
[Scoped current reads](../reference/scoped-reads.md). It requires separate
owner-controlled policy authority and independent rollout admission.

Quipu is configured via `.bobbin/config.toml` in your project directory
or `~/.config/bobbin/config.toml` for global defaults.

## Config File

```toml
[quipu]
# Path to the SQLite triple store
store_path = ".bobbin/quipu/quipu.db"

# Base namespace new IRIs are minted under. There is no default: a write
# that mints names (an episode) is refused until this is set. Set it before
# the first write; an IRI namespace is data identity and cannot be changed
# afterwards without re-ingesting every episode.
base_ns = "http://example.org/kb/"

[quipu.server]
# Compatibility only. Launch quipu-server to listen for HTTP requests.
# Setting this to false does not disable the listener.
# enabled = false
# Bind address
bind = "127.0.0.1:3030"
# Require this bearer on write endpoints.
# auth_token = "current-token"
# Dedicated attest-only gateway verifier registry; unset by default.
# Requires native attest_http, separately enrolled exact-proposal grants,
# and a qualified server-side gateway. Never put a bearer in browser assets.
# attest_gateway_credentials_file = "/secure/path/gateway-verifiers.json"
# Maximum grant lifetime in seconds (1..=604800); restart after changing.
attest_gateway_max_lifetime_secs = 900
# During a credential rotation only, accept the old bearer for at most 24h.
# Use an absolute deadline so restarting cannot renew the old bearer.
# previous_auth_token = "old-token"
# previous_auth_token_expires_at_epoch_secs = 2000000000

[quipu.events]
# Event-log retention, in days. Default 30; 0 keeps every event forever.
# The first pass starts 10–15 minutes after startup. Hourly passes delete
# up to 50,000 events in batches of 500, releasing the writer lock between
# batches. Writer metrics use client "event-retention". Pruning skips any
# event a registered consumer has not yet committed past, so a lagging
# consumer's replay is never broken (its backlog stays on disk). Only a
# consumer that commits a cursor (POST /events/commit, or
# /events/graph/commit for a named graph) is registered; a reader that only
# pulls /events?since= or streams SSE is not protected. A consumer that
# registers after a prune replays from the oldest retained event, not from
# genesis. Event ages compare as instants, and an event whose timestamp
# cannot be parsed is kept.
# retention_days = 30
# Sign push webhook deliveries (HMAC-SHA256 over delivery id, timestamp
# and body). Unset sends them unsigned.
# push_signing_key_file = "/etc/quipu/push-signing.key"
# push_max_attempts = 8
# push_timeout_s = 10

# Read-only databases mounted alongside the store. Each block is one layer:
# a knowledge pack, a shared reference database, a frozen archive someone
# handed you. Their named graphs become readable by `GRAPH <iri>` / `FROM <iri>`
# without changing what any existing query returns.
# [[quipu.attachments]]
# alias = "reference"
# path = "/srv/quipu/reference.pendant.db"
```

## Config Fields

Every key below is wired — `src/config.rs` carries a test
(`config_knobs_are_wired_or_listed_unwired`) that fails if a documented knob
stops being read.

| Field | Default | Description |
|-------|---------|-------------|
| `store_path` | `.bobbin/quipu/quipu.db` | SQLite database path |
| `base_ns` | unset | Base namespace for the names a store mints: an absolute IRI ending in `/` or `#`. **Required** for any write that mints a name (episodes); there is no default, and such writes are refused until it is set. Set it before the first write and never change it on an existing store. `--base-ns` overrides per CLI call. |
| `code_base` | unset | Base of code-entity IRIs (`{code_base}{repo}/{path}`), which the import reconciler (`quipu::reconcile`) reads; the code vocabulary (`imports`, `name`, `language`, `definedIn`) is read under `base_ns`. No default: reconciliation is refused until it is set. Set it to the scheme your code producer actually mints, and never change it on an existing store. |
| `vocabulary_map` | unset | Path to a Turtle file of `owl:equivalentProperty` / `owl:equivalentClass` statements. For each term Quipu would mint under `base_ns` (the subject), the object IRI is written instead. Vocabulary packs ship their own map; Quipu names none. Individuals keep `base_ns`. Configure a map only once readers see the mapped IRIs. A map that cannot be read stops startup. |
| `server.enabled` | `false` | Parsed for compatibility. Neither value starts or stops HTTP serving. Launch `quipu-server` for HTTP. [`quipu mcp`](agent-setup.md#local-stdio-mcp) runs the companion over stdio. |
| `server.bind` | `127.0.0.1:3030` | Server bind address |
| `server.auth_token` | unset | Bearer token required on write endpoints when set |
| `server.previous_auth_token` | unset | Previous write bearer accepted temporarily during rotation; requires `server.auth_token` and a positive grace duration |
| `server.previous_auth_token_expires_at_epoch_secs` | unset | Absolute UTC Unix epoch expiry for the previous bearer; at most 24 hours away when starting; expired previous bearers are ignored |
| `server.replication_credentials_file` | unset | Version-1 verifier registry for full-store (unscoped) replication identities; see [Replication-only identities](../reference/rest-api.md#replication-only-identities) |
| `server.scoped_replication` | unset | `[quipu.server.scoped_replication]`: a separate verifier registry (`credentials_file`) and owner read policy (`policy.policy_path`, `policy.owner`) for graph-scoped replication. May be set beside `server.replication_credentials_file` only when the two registries share no principal, credential id or verifier; see [Graph-scoped replication](../reference/rest-api.md#graph-scoped-replication) |
| `server.read_only` | `false` | Refuse all write endpoints and suppress event and superseded-vector retention workers. Writable servers retain their configured policy; zero retention disables the corresponding worker |
| `server.cors_allowed_origins` | `[]` | CORS allowlist for the UI/API |
| `server.read_pool_size` | `4` | Read-only connection pool size (0 = all reads take the writer lock) |
| `server.heavy_read_operations` | `[]` | Opt-in cooperative `/query` cap for the `X-Quipu-Operation` labels listed here (any well-formed label, each once). Does not classify undeclared queries or grant permissions. |
| `server.heavy_read_permits` | `1` | When the cap is enabled, must be positive and less than the actual ordinary reader count after point reservation. With read processes, one service-wide heavy-operation executor runs on worker 0. See [Read concurrency](../reference/read-concurrency.md). |
| `server.read_admission_wait_ms` | `0` | Early read shedding. `0` keeps today's admission (a queued read waits until its request budget ends, then 408). When positive, a read not admitted within this many ms is refused before it runs with 429 + `Retry-After`, and `X-Quipu-Priority: background` reads never queue. See [Read concurrency](../reference/read-concurrency.md#early-read-shedding). |
| `server.read_background_reserve` | `1` | Read permits a `background` read must leave free for normal reads. Used only when `read_admission_wait_ms > 0`. |
| `server.declared_label_limit` | `256` | Distinct client-declared `X-Quipu-Source` labels, and separately `X-Quipu-Operation` labels, logged as themselves per process; later new labels log as `_overflow`. Applies to every client alike. |
| `server.memory_budget_mib` | unset | One aggregate memory budget (MiB) for the primary and every read worker; sizes SQLite caches. Required for `read_processes`. |
| `server.read_processes` | `0` | Separate read-only worker processes. Off by default: with workers on, every read endpoint is forwarded to them, each worker takes one request at a time, and overflow is an immediate 503 (429 + `Retry-After` when `read_admission_wait_ms` is set). See [Read concurrency](../reference/read-concurrency.md). |
| `server.read_process_base_port` | `3031` | First loopback port for read workers |
| `server.inflight_snapshot_rss_bytes` | `6442450944` (6 GiB) | Resident-memory threshold for in-flight request snapshots. At or over it, the server logs one `request_inflight_snapshot` record per in-flight request (request id, client, task, endpoint, elapsed time, allocation so far), at most once every 10 s. `0` disables the watcher. See [Request memory attribution](../reference/rest-api.md#request-memory-attribution). |
| `server.update_full_copy_max_facts` | `250000` | Facts an unsliceable `/update` (open subject AND open predicate) may copy before it is refused with advice; 0 = unbounded |
| `server.reserve_point_reads` | `false` | Reserve one existing reader for bounded ground point-ASK requests. Opt-in; needs at least two usable readers and opens no extra connection |
| `server.query_singleflight` | `false` | Share overlapping identical local `/query` reads. Off until separately admitted |
| `events.retention_days` | `30` | Prune events older than N days, never past any registered consumer's committed offset; `0` keeps every event |
| `events.push_signing_key_file` | unset | File holding the HMAC-SHA256 key (at least 32 bytes; a trailing newline is ignored) that signs push webhook deliveries. Unset sends unsigned requests. Set but unreadable or too short, the push worker does not start. The key is never logged. See [`POST /subscriptions`](../reference/rest-api.md#post-subscriptions). |
| `events.push_max_attempts` | `8` | Attempts per push batch before it is recorded `undelivered` and the subscription moves past it |
| `events.push_timeout_s` | `10` | Per-attempt timeout for one push POST, in seconds |
| `labels.min_freshness` | unset | Graph-label floor: refuse results staler than this |
| `labels.min_trust_rank` / `labels.min_trust_chain` | unset | Trust floors on the query path |
| `labels.deny_policy_tokens` | `[]` | Policy-class tokens that exclude a graph from results |
| `labels.deny_data_kinds` | `[]` | Refuse queries composing graphs of these `dataKind` tokens (a blocklist — undeclared kinds pass) |
| `search.default_limit` | `10` | Result limit when the caller passes none |
| `search.keyword` | new stores on; existing unindexed stores off | SQLite FTS5 keyword search. Explicit `true` activates an existing store and bounded backfill prepares its facts. Explicit `false` opts out on any store. Omission preserves an already initialized index without a schema upgrade. |
| `search.keyword_rank_max_documents` | `100000` | Ceiling on indexed documents one keyword request ranks; `0` disables. Above it, ranking uses labels and type names only, or ranks nothing if that tier is also over. The response reports `truncated`, `complete: false` and `keyword_bound`. |
| `search.hybrid` | `true` | Lexical/vector fusion. `auto` mode selects it only for content ranking with a complete lexical index; set `false` to refuse hybrid requests. No startup backfill. |
| `search.mode` | `"auto"` | Omitted-mode requests use semantic search with a provider or supplied embedding, otherwise keyword search. Explicit semantic, keyword and hybrid modes remain authoritative. |
| `search.alpha` | `0.5` | Semantic contribution in hybrid mode; 0 and 1 use exact pure endpoints. |
| `search.fusion` | `"rrf"` | Weighted reciprocal ranks or `"weighted"` min-max scores. |
| `search.rrf_k` | `60.0` | Positive RRF denominator offset. |
| `search.named_graphs` | `true` | Named-graph scope for semantic and hybrid search, and automatic named-only embedding text. Keyword search accepts named scope without it. On an existing store, named-only entities have no vector until bounded backfill prepares them, and new writes to named graphs are embedded automatically; set `false` to keep the previous refusal and avoid that embedding load. Disabling retains the ROOT exclusion for prepared vectors. |
| `search.default_graph_scope` | unset | Stored default: ROOT plus registered named graphs for new stores, ROOT for legacy stores, minus exclusions. Independent of `parallel`. Set `"all"` or `"root"` to override; semantic named scope requires `named_graphs = true`. Does not change SPARQL datasets. |
| `search.default_graphs` | `[]` | Omitted-scope search covers exactly these graph IRIs; name `urn:quipu:graph:root` to keep ROOT. Mutually exclusive with `default_graph_scope`. A listed graph that is not registered yet is skipped and reported in `search_scope.default_graphs_unregistered`; a list with no registered graph refuses. Explicit request selectors still override it. |
| `search.exclude_graph_prefixes` | `[]` | Literal, case-sensitive IRI prefixes excluded even from explicit selections. Empty prefixes and prefixes matching ROOT are invalid. |
| `search.exclude_graphs` | `[]` | Graph IRI exclusion list for all search selections, including explicit ones. Empty selections refuse. Retrieval policy, not authorization. |
| `search.parallel` | `true` | Independent graph searches on read-only SQLite connections; disabled for in-memory stores, external vector backends, anchored and structured requests. |
| `search.request_timeout_ms` | `0` | Request admission budget covering queue and execution time; 0 keeps the separate per-stage limits |
| `search.episode_request_timeout_ms` | `0` | Admission budget for `/episode` alone; 0 uses `request_timeout_ms` |
| `search.anchored` | `false` | Graph-anchored search (`anchor` on `/search`); an anchored request is refused while this is off |
| `search.neighborhood` | `false` | Strict ROOT neighborhood traversal and hybrid ranking |
| `search.structured` | `false` | Explicit structured candidate filters (SQLite backend only) |
| `search.shard_timeout_ms` | `0` | Multi-shard deadline: 0 uses 80% of remaining request time (30 seconds without a request deadline); positive values set milliseconds. Single-shard searches use only the request budget. |
| `search.max_search_shards` | `16` | Maximum concurrent graph readers per search handle, in 1..64. Slots refill as searches finish within the shared deadline. |
| `search.compact_vectors` | `false` | Scan a compact `vectors_current` mirror of the current embeddings for current-only semantic search. SQLite only. When on, startup installs the mirror and its triggers in one backfill transaction; about 2 KiB more per current vector and a second blob write per embedding. An enrolled file without the mirror is served without it, with a warning. Turn it off to read `vectors` again at once. See [Vector Search](../architecture/vector-search.md#compact-current-vector-mirror). |
| `search.shared_vector_copy` | `true` | Share current vector data in process memory; `false` restores SQLite scans, including the compact mirror when enabled. About 730 MB of vector data at 477k rows × 384 dimensions, plus identities and norms, per database per process. |
| `search.startup_warm_wait_ms` | `5000` | Longest the server delays its listener, in milliseconds, while the shared vector copy loads and the shape history's prefix bindings are replayed. Both continue if the wait runs out; `0` starts them without waiting. See [Loading before serving](../architecture/vector-search.md#loading-before-serving) and [Prefix bindings before serving](../reference/read-concurrency.md#prefix-bindings-before-serving). |
| `search.max_limit` | `1000` | Hard cap on requested result limits |
| `search.max_sparql_rows` | `10000` | Cap on SPARQL result rows |
| `search.query_timeout_ms` | `30000` | SPARQL evaluation deadline |
| `search.max_join_rows` | `1000000` | Abort a join, or a `GROUP BY` over `GRAPH ?g`, once an intermediate exceeds this; also the most named-graph facts an unanchored native MCP subject scan may examine (see [`quipu_query`](../reference/mcp-tools.md#quipu_query)). `0` disables all three limits. The query timeout still applies |
| `search.refuse_unbound_text_scans` | `false` | Refuse a text filter over every graph with nothing bound before it runs, instead of at the deadline. See [Request budgets](../reference/read-concurrency.md#request-budgets) |
| `search.oversample_factor` | `10` | Vector-search oversampling before filtering |
| `shacl.validate_on_write` | `true` (`false` in builds without the `shacl` feature) | Validate writes against the stored shapes: full validation on episode ingest, and cardinality/value admission on the touched nodes of every write. Set false to accept non-conformant writes |
| `owl.validate_on_write` | `true` | Enforce `owl:disjointWith` / `owl:FunctionalProperty` at write time (with functional-property supersede); set false for an explicitly informal deployment |
| `owl.reactive_materialize` | `true` | Re-run OWL materialization after a committed write touches vocabulary the loaded ontologies mention. Takes effect only in a build with both the `owl` and `reactive-reasoner` features (the default build has both) |
| `governance.enforce_on_write` | `false` | Evaluate action-boundary policies against every write (the write-time gate) |
| `governance.validate_placement` | `false` | Check SARC class↔placement rules when a write defines/amends a policy |
| `governance.verify_transitions` | `false` | Refuse a write landing an `aegis:TransitionEvent` whose signature is missing or does not verify under a registered key |
| `governance.enforce_authority` | `false` | Make a supplied principal chain binding for graph writes |
| `governance.hardware_verdict_schemes` | `false` | Accept WebAuthn and SSHSIG `sk-ssh-ed25519` verdict signatures beside ed25519; while off, those verdicts and registrations declaring them are refused |
| `governance.quarantine.enabled` | `true` | Record a sealed, digest-only quarantine entry for each verdict of a refused write, outside the governed graph, so `quipu audit replay <verdict>` can re-derive the refusal |
| `governance.quarantine.retain_full` | `[]` | Graph IRIs (or `"*"`) whose refused attempts are also kept in full, sealed; purge with `quipu audit quarantine purge` |
| `resolution.enabled` | `false` | Entity resolution (dedup) on the episode write path |
| `resolution.cache_labels` | `true` | Reuse writer-maintained labels in unattached stores; `false` restores scans. Stores with attachments always scan |
| `resolution.threshold` / `top_k` / `strict_mode` | `0.85` / `3` / `false` | Match threshold, candidate count, refuse-on-ambiguity |
| `embedding.auto_embed` | `true` | Auto-embed entities on write (needs model/tokenizer paths) |
| `embedding.model_path` / `tokenizer_path` | unset | ONNX model + tokenizer for embeddings |
| `embedding.dimension` / `max_sequence_length` / `embed_batch_size` | `384` / `256` / `32` | Embedding runtime parameters |
| `embedding.exclude_predicates` | `[]` | Predicate IRIs whose values are left out of embedding text, so a value that changes on every write (a probe marker) does not create a new vector each time; the facts are still stored and queryable |
| `embedding.superseded_retention_days` | `30` | Days a superseded (closed) embedding is kept before the server deletes it; `0` keeps them forever. Narrows `search` with `valid_at` older than the window to entities whose embedding was current then and now (see [Vector Search](../architecture/vector-search.md#retention-of-superseded-embeddings)); fact reads are unaffected |
| `embedding.superseded_prune_max_per_pass` | `50000` | Most superseded embeddings deleted in one hourly pass, so a large backlog drains over several passes |
| `vector.backend` | `sqlite` | `sqlite` or `lancedb`; selects the store's vector backend at open (see below) |
| `federation.remotes` | `[]` | Remote quipu endpoints (`{name, url, auth_token?, timeout_ms?}`); health-checked at startup, queried via `federated: true` |
| `attachments` | `[]` | Read-only databases mounted alongside the store (`[[quipu.attachments]]` with `alias` and `path`); see below |
| `graph_stores` | `[]` | Separate named-graph owners mounted read-only; each requires `graph`, `alias`, and `path`; see [Per-graph stores](../recipes/per-graph-stores.md) |
| `ingest_pilot` | unset | One enrolled per-graph owner served at `/owner/knot` (`[quipu.ingest_pilot]`); unset is ordinary startup. Requires an `ownership-witness-s3` build; see below |
| `graph_sets` | unset | Graph-set owners from a graph-set catalog (`[quipu.graph_sets]`); unset is ordinary startup. Enabled startup admits the owners and routes their members' `/update` writes; it requires a Unix `ownership-witness-s3` build and refuses in any other; see below |

## Predicate grants

In the JSON registry named by `[quipu.server].scoped_writer_credentials_file`,
a [predicate-cas grant](../reference/scoped-writers.md#conditional-writes-to-one-root-predicate)
can specify `class_graph` as one absolute named graph IRI. This selects the
only graph checked for explicit membership in `subject_classes`. Omit the
field to check ROOT. The predicate value stays in ROOT in either case.

## HTTP request metrics

Reserve client labels in the server configuration before startup.

```toml
[quipu.metrics]
declared_clients = ["example-worker", "example-reader"]
```

Use unique, normalized client labels (1–32 lowercase ASCII letters, digits,
dots, underscores or hyphens). The server rejects invalid labels, duplicates,
`other` and lists longer than 31. The 32-label limit includes `other`.

Each declared client reserves a slot for HTTP request counts, elapsed seconds
and duration histograms, even before its first request. Its slot never expires.
Undeclared callers share the remaining slots. When full, the server reclaims
the least recently used undeclared slot idle for at least 30 minutes or counts
the new caller under `other`. Omitting the key or setting `[]` leaves all 31
named slots available to undeclared callers.

## Zero-downtime bearer rotation

Quipu captures bearer configuration at startup. To rotate without a write
freeze, configure the new value as `server.auth_token`, the old value as
`server.previous_auth_token`, and a short
`server.previous_auth_token_expires_at_epoch_secs`, then restart `quipu-server`. Both
bearers authenticate writes until the grace deadline; request telemetry records
`authenticated_current` or `authenticated_previous` without recording either
secret.

After consumers have switched, remove both `previous_auth_token` fields and
restart again. That explicitly invalidates the old bearer immediately. If the
cleanup restart is delayed, the old bearer still expires at the configured absolute
deadline, and a restart never extends it. On restart, an expired previous bearer is dropped with a warning; the current
bearer remains required and valid. Forgotten cleanup cannot cause a delayed
startup outage. Invalid pairs, identical bearers, and deadlines over
24 hours away still make startup fail closed.

## Attachments

`[[quipu.attachments]]` mounts other SQLite databases alongside your store, so
their named graphs are readable in the same query as your own. Both binaries
honour it at open — every `quipu` subcommand and `quipu-server` alike.

```toml
[[quipu.attachments]]
alias = "reference"
path = "/srv/quipu/reference.pendant.db"

[[quipu.attachments]]
alias = "tenant_a"
path = "packs/tenant-a.db"
```

| Key | Required | Description |
|-----|----------|-------------|
| `alias` | Yes | SQLite schema name the file mounts under, and the `source` its contributed graphs carry in the graph registry. Must match `^[a-z][a-z0-9_]*$` |
| `path` | Yes | Path to the database file; relative paths resolve against the working directory |

What to expect:

- **Nothing silently changes.** The default dataset stays your own ROOT alone,
  so an attachment is visible only to a query that names one of its graphs —
  `GRAPH <iri>`, `FROM <iri>`, or a dataset that includes it.
- **Mounts are read-only, always.** There is no `read_only = false`:
  cross-database writes are permanently out of scope, so the key would be an
  affordance for something the store refuses anyway.
- **A bad declaration refuses the open** — it never degrades into fewer rows. A
  missing file, an invalid or duplicate alias, a file with no `g` column (it
  predates named graphs), or one whose term space collides with yours all fail
  at startup, naming the alias and the remedy. A term-space collision is fixed
  with `quipu db respace`.
- **The packs you already build are attachable.** `quipu pack --space N` ships a
  pack in its own term space, which is exactly what a collision-free mount
  needs.

See what is actually mounted — including deep freeze's archives, which no
config declares:

```bash
quipu db attach --list --db my.db
```

`quipu-server` prints the same list to stderr at startup.

## Graph sets (several graphs per owner file)

`[quipu.graph_sets]` names a graph-set catalog: several exact logical graphs
that must share one owner file because one write spans them atomically. Leave it
unset and startup is unchanged: no file is read.

```toml
[quipu.graph_sets]
enabled = true
catalog_file = "/etc/quipu/graph-sets.json"
root = "/var/lib/quipu/owners"             # directory holding the owner files
installed_policy = "policy-v1"             # must equal every route's policy
memory_mib = 512
inventory = "/var/lib/quipu/owners/inventory"   # S1 records for every owner file
profile = "sets"
endpoint = "https://witness.example.org"
bucket = "witness"
region = "us-east-1"
timeout_secs = 5                           # 1..=30
# witness_ca_file = "/etc/quipu/witness-ca.der"   # optional DER trust anchor
credentials_file = "/etc/quipu/witness.json"      # owner-only (0600)

[quipu.graph_sets.prefixes]                # one existing lineage per routed owner
"https://example.org/app/data" = "lineage/app"
```

Every key shown except `witness_ca_file` is required and an unknown key
refuses the config. `legacy_witness_config`, the path of a protected legacy
enrollment witness TOML, is optional. The optional `[quipu.graph_sets.reads]`
table and the optional `central_reads` and `episodes` keys are described below. `prefixes` must name exactly the routed owner graphs of the catalog. `catalog_file` is
JSON that no group or other user can write. Every member is an exact IRI; there
is no prefix or pattern membership, so an open-ended family of graphs stays on
the ordinary writer:

```json
{"version": 1, "revision": 7, "legacy_store_id": "<legacy store id>",
 "max_graphs": 8,
 "budget": {"max_owners": 1, "queued_per_owner": 1, "readers_per_owner": 1,
            "max_queued": 1, "max_connections": 3},
 "sets": [{"owner": {"graph": "https://example.org/app/data", "file_id": "app",
                     "store_id": "<owner store id>", "log_epoch": "<epoch>",
                     "generation": 3, "policy": "policy-v1"},
           "graphs": ["https://example.org/app/data",
                      "https://example.org/app/data#provenance"]}],
 "legacy": {"participant": {"graph": "urn:quipu:graph:root", "file_id": "legacy",
                            "store_id": "<legacy store id>", "log_epoch": "<epoch>",
                            "generation": 1, "policy": "legacy-policy"},
            "graphs": ["urn:quipu:graph:root"]}}
```

With `enabled = true` the server validates the catalog and refuses any graph,
owner file or store lineage that `[quipu.ingest_pilot]` also claims. Before any
credential is read, the prefixes must match the routed owners and the legacy
writer's fence must name exactly every routed member. Each owner file then
opens through enrolled ownership (S1) against the live witness. **Any refusal
exits the server** with one line; it never falls back to an ordinary writable
open. The admitted owners live for the process, and `/update` requests that
target their members are routed to the owning file (see
[routed updates](../reference/rest-api.md#durable-write-ids-on-routed-updates)).

Set `episodes = true` under `[quipu.graph_sets]` to route
[episode writes](../reference/rest-api.md#post-episode) too. The default is
false. Before enabling, provision each owner's named shape registry with the
same names and Turtle bytes as ROOT. Pause routed episodes during registry
changes. Enable this only for graphs whose validation facts are self-contained
and whose entities may resolve against the whole owner file.

Central search leaves out moved graphs and names them in its answer; see
[search after a move](../reference/central-composed-reads.md#search-after-a-move).

Two read surfaces are opt-in and off by default:

- `[quipu.graph_sets.reads]` mounts `POST /graph-sets/query`, an authenticated
  reader of one routed owner at its published head (see
  [routed graph-set reads](../reference/rest-api.md#routed-graph-set-reads-opt-in)).
  Without the table nothing read-side is mounted.
- `central_reads = true` lets the ordinary `/query` compose routed members with
  ROOT. It requires the `reads` table for its budget and timeout; see
  [central composed reads](../reference/central-composed-reads.md).

A build without `ownership-witness-s3`, or a non-Unix build, exits with
`graph_sets enabled but enrolled set-owner open is not available; refusing`.

## Ingest pilot (per-graph owner)

`[quipu.ingest_pilot]` starts one already-enrolled per-graph owner beside the
ordinary writer. Leave it unset and startup is unchanged: no file is read and
no credential is resolved. It needs a server built with the
`ownership-witness-s3` feature; any other build prints a warning when the table
is enabled, and does not start the pilot.

```toml
[quipu.ingest_pilot]
enabled = true
graph = "https://example.org/graph/code"   # the catalog's only route
root = "/var/lib/quipu/owners"             # directory holding the owner files
inventory = "/var/lib/quipu/owners/inventory"
profile = "pilot"
endpoint = "https://witness.example.org"
bucket = "witness"
region = "us-east-1"
prefix = "lineage"
timeout_secs = 5                           # 1..=30
# witness_ca_file = "/etc/quipu/witness-ca.der"   # optional DER trust anchor
installed_policy = "policy-v1"             # must equal the route's policy
credentials_file = "/etc/quipu/witness.json"      # owner-only (0600)
catalog_file = "/etc/quipu/catalog.json"
memory_mib = 512
```

Every key except `witness_ca_file` is required, and an unknown key refuses the
config, so a typo cannot drop a pin. Secrets are never TOML values:
`credentials_file` is a JSON object `{"access_key_id": ..., "secret_access_key": ...}`
that must not be readable by group or other.

`catalog_file` is JSON that no group or other user can write:

```json
{"version": 1, "revision": 7, "legacy_store_id": "<legacy store id>",
 "budget": {"max_owners": 1, "queued_per_owner": 1, "readers_per_owner": 1,
            "max_queued": 1, "max_connections": 3},
 "routes": [{"graph": "https://example.org/graph/code", "file_id": "ingest",
             "store_id": "<owner store id>", "log_epoch": "<epoch>",
             "generation": 4, "policy": "policy-v1"}],
 "legacy_participant": {"graph": "urn:quipu:graph:root", "file_id": "legacy",
                        "store_id": "<legacy store id>", "log_epoch": "<epoch>",
                        "generation": 1, "policy": "legacy-policy"}}
```

With `enabled = true` the server validates the catalog, then verifies the
legacy writer's routed-graph fence, then reads the credentials and runs startup
admission against the live witness. **Any refusal exits the server.** It never
falls back to serving that graph through the ordinary writer. Once admitted, the
owner serves `POST /owner/knot`, `/owner/knot/status` and `/owner/knot/seal`
behind the ordinary authentication. Each request carries the v2 completion
contract and exact `x-quipu-catalog-revision`, `x-quipu-owner-generation` and
`x-quipu-owner-policy` pins. Legacy `/knot` is unchanged.

### Reading the pilot owner's graph

After cutover the routed graph's facts live in the owner file, not the
ordinary store, so the ordinary `/query` does not return them. To serve them,
add a `[quipu.ingest_pilot.reads]` table. The admitted dataset then also serves
`POST /owner/query`. Leave the table out and only `/owner/knot*` is mounted, as
before.

```toml
[quipu.ingest_pilot.reads]
policy_file = "/etc/quipu/read-policy.db"       # OwnerReadPolicy grants
owner = "urn:principal:owner"                   # grant issuer
registry_file = "/etc/quipu/read-registry.json" # named-bearer registry
timeout_secs = 10                               # 1..=30
concurrency = 1                                 # composed reads at once
runtime_mib = 16
view_mib = 16
query_mib = 64
max_response_mib = 1                            # at most query_mib
```

Every key is required. The read reservations come out of the pilot's
`memory_mib`, and a budget too small for them refuses startup. The policy file
must be a separate file from the owner and legacy data files. The policy file
and the registry are re-read on every request.

A request names its read participants explicitly. They are the pilot graph,
ROOT (`urn:quipu:graph:root`), or both. The query selects them with
`FROM` / `FROM NAMED`:

```json
{"graphs": ["https://example.org/graph/code"],
 "query": "SELECT ?s ?p ?o FROM NAMED <https://example.org/graph/code> WHERE { GRAPH <https://example.org/graph/code> { ?s ?p ?o } }"}
```

The caller needs a named bearer from the registry and an unrevoked `Query`
grant covering every selected graph. Otherwise the server returns `403`. An
exhausted read admission returns `503` with `"outcome": "UNKNOWN"`.

### Enrolling the pilot owner

An owner file must be enrolled before `[quipu.ingest_pilot]` can start it.
`quipu::store::enroll_pilot_owner` (an `ownership-witness-s3` build, Unix
only) is the library entry point, and `quipu pilot enroll` wraps it:

```bash
quipu pilot enroll --db owner.db --journal owner.journal --unit full-store \
    --principal pilot-owner --witness-config pilot.toml \
    [--identity-registry registry.json] [--execute]
```

`--witness-config` is a TOML file holding the same `[quipu.ingest_pilot]`
table the server starts with (the table's keys at top level are accepted
too). It must be a regular file that no group or other user can write, because
it pins the witness endpoint, bucket and prefix. It holds no secret; the
credentials come only from the owner-only `credentials_file` it names, and
never from argv or the environment. The endpoint must be `https://` and the
profile a 1 to 128 byte `[A-Za-z0-9_.-]` name, the same rule server startup
enforces; anything else is refused, dry run or `--execute`, before any
credential is read or file written, rather than enrolling an owner that startup
would then refuse. For a private witness CA, name it with `witness_ca_file`.
Without `--execute` it is a dry run: a
read-only preflight plus the planned authority, with no local or remote
write. The receipt prints the planned (or executed) enrollment and the before
and after identity of the database, journal and inventory.

With `--execute` it runs, in order: an owner-only intent file next to the
journal; witness genesis as one conditional create (`If-None-Match: *`) of
`active/00` under the configured prefix; the Active journal; the owner-only
inventory (`<journal>.inventory`); the database marker in one SQLite
transaction; and a real enrolled startup against the same witness. Before the
first step it [checks the witness](#what-the-witness-server-must-do). The
intent is retired only after that startup admits the file. A run interrupted
at any step resumes to the identical receipt when re-run with the same
arguments. Existing genesis bytes are accepted only when they are identical,
and nothing is ever deleted or overwritten.

#### What the witness server must do

The witness decides which host owns a store. That works only if the FIRST
record of a key stays. The server must:

- refuse a second create of a key (`PUT` with `If-None-Match: *`) with 412 and
  keep the first bytes, also when two creates arrive at the same time;
- return a record to every reader as soon as its create was answered;
- never expire or delete a record;
- let the configured credential read and create below `<prefix>/` and below
  `<prefix>-probe/`, and list `<prefix>/`.

**Before upgrading an enrolled store**, grant its witness credential read
(`s3:GetObject`) and conditional create (`s3:PutObject`) on `<prefix>-probe/*`.
A grant on `<prefix>/*` alone leaves the sibling probe keys inaccessible and
every enrolled startup will refuse. For example, a store using `lineage/abc/`
also needs access to `lineage/abc-probe/`.

**Garage 2.2.0 and 2.6.0 are not suitable.** They ignore the header on `PUT`,
answer 200 and overwrite the first record. Two hosts could then both be told
that they own the store.

Quipu asks the configured endpoint itself, because a feature list can be wrong:

| When | Check | Keys left at the witness |
|---|---|---|
| `pilot enroll --execute`, before anything else is written | create one probe key, create it again with other bytes, read it back; then four pairs of concurrent creates | the fixed key and four small ones for each run |
| every enrolled startup; `pilot retire --execute` and `pilot set-activate --execute`, before their first record | the same second create on the fixed key | the fixed key, made once |
| `pilot set-admit --execute` and `pilot set-write --execute` | the same second create on the fixed key | the fixed key, made once |
| set cutover and set reverse, **also as a dry run**, because they admit the file like a startup | the same | the same |

A witness that fails gives one line that names the fault, for example `witness
does not keep the first record: it accepted a second create of the same key`.
Enrollment then writes no intent, journal, inventory, marker or genesis, and an
enrolled server does not start. No clear answer to a probe refuses too; a
missing answer is asked for once more. The dry run of `enroll` writes nothing, so
it does not check this.

Probe keys lie beside the lineage, in `<prefix>-probe/`, so no reader takes
them for records and an older release can still read the lineage. Do not use that
name as the prefix of another store. A probe can show the fault but cannot
prove that there is none: a server might lose a race only under load or during
a network partition. Test a new kind of witness server for that separately.

#### Checking CLI principals

`pilot enroll --principal`, and `pilot retire --root-principal` and
`--operator`, are free command-line strings. They are checked against the
infrastructure-identity scoped registry once it is enabled. The registry is
the server's verifier-only `scoped_writer_credentials_file` (see
[Scoped writers](../reference/scoped-writers.md)). It is enabled for these
verbs when the `--witness-config` file is a full server configuration whose
`[quipu.server]` table names `scoped_writer_credentials_file`, or when
`--identity-registry FILE` names it explicitly. If both are given they must
name the same path, or the verb refuses.

With a registry enabled, each principal must equal a `principal` IRI that the
registry lists. Otherwise the verb refuses, dry run or `--execute`, naming the
flag but not the value. The refusal happens before any witness call or local
write, and for `retire` before the catalogs are read. The registry must be a
regular file that no group or other user can write, and it must parse under
the same rules the server uses. A registry that is unreadable or invalid is
also refused.

With no registry enabled, the strings are still accepted as given. The
receipt's `principal_verification` then reads `"state": "unverified"` with this
note, verbatim: `principal unverified: no infrastructure-identity scoped
registry is enabled, so the CLI principal strings were accepted as given and
were not checked against any registry`. A checked run records
`"state": "verified"` and the registry path. This lives in the CLI receipt, not
in the witness object: the witness record is a byte-exact versioned encoding
that its readers re-encode and compare, so an added field would make them
refuse it.

Enrollment refuses, and leaves the database, inventory and witness unchanged,
when: the database already has a marker; an inventory already exists; the
witness prefix holds anything other than the identical genesis; the
credentials file or an existing journal is group- or other-readable; the
witness profile differs from the configuration; the witness does not keep the
first record of a key; the database path is a
symlink or not a regular file; or its device/inode changes before the marker
is written. Credentials are read only from `credentials_file` and never
appear in the report or errors.

### Pilot operator CLI

A `quipu` binary built with `ownership-witness-s3` adds `quipu pilot`, a set
of file-level operator verbs for rehearsing and performing the pilot's
cutover. Each verb wraps an existing library call and adds no semantics. None
of them contacts a server or reads an environment variable. A default build
has no `pilot` verb and its help is unchanged.

Every write verb is a **dry run unless `--execute`**. A dry run opens its file
read-only, prints the plan and writes nothing. Every verb prints one JSON
receipt. The receipt holds the target's `before` and `after` file identity:
device, inode, length, mode, sha256 and the WAL sidecar's sha256. Validation
refusals exit nonzero and leave the target byte-identical. An execution or
readback failure can follow a committed write; inspect the retained target
before retrying.

```bash
quipu pilot catalog --write catalog.json --from input.json [--execute]  # 0600, never overwrites
quipu pilot catalog --validate catalog.json   # refuses group/other-writable
quipu pilot read-policy --file /private/read-policy.db --owner urn:example:owner \
    --grant-file /private/read-grant.json --source "operator maintenance" [--execute]
quipu pilot export-slice --db legacy.db --tag snapshot:KEY \
    --graph urn:quipu:graph:root --out slice.json [--execute]
quipu pilot import-slice --owner-file owner.db --in slice.json \
    [--into IRI --legacy-db legacy.db] [--at TS] [--execute]
quipu pilot fence --db legacy.db --graph IRI --revision N --generation N [--execute]
quipu pilot fence --verify --db legacy.db     # read-only
quipu pilot cutover --db legacy.db --tag snapshot:KEY --graph IRI \
    --revision N --generation N [--at TS] [--execute]
```

- `catalog --write` validates its input with the same parser the server uses
  and reads it back once written.
- `read-policy` constructs the separate authority file consumed by
  `[quipu.ingest_pilot.reads]`. Its input is the native `ReadGrant` JSON:
  `version`, `id`, `principal`, explicit `graphs`, `operations`, `valid_from`,
  `valid_until`, `max_offline_seconds`, `issuer`, `revision` and `revoked`.
  Unknown or duplicate fields refuse. Use the independently observed named
  principal and only the selected dataset; this command issues no bearer,
  enrolls no owner and enables no listener. The issuer must equal `--owner`.
  Validity and operation constraints are the native read-policy constraints.
  A changed or revoked grant requires a strictly higher revision.
  Both input and policy use absolute protected regular-file paths, and the
  policy lives in a private directory. An existing file must already validate
  as read authority: an application store, symlink or hard link refuses.
  Default preflight reads the current policy and creates no policy file.
  Execution creates a new file exclusively with mode `0600`, or updates the
  existing policy through its guarded native writer, then verifies its
  committed generation through the serving reader. A competing update still
  rechecks the revision at commit. An incomplete creation is retained for
  inspection; it is never silently overwritten on a later attempt.
- The slice file carries its tag, graph, exactly typed facts and
  `multiset_sha256`, which is a sha256 over the library's sorted canonical
  fact forms. `import-slice` recomputes it before it opens the owner file and
  again after it writes, so a tampered slice is refused. It also refuses a
  graph the owner has not committed, and a second import of the same tag.
- Without `--into`, `import-slice` lands the slice in the graph its file
  names. `--into IRI --legacy-db legacy.db` lands a slice exported from ROOT
  in the routed graph `IRI` instead, so the slice file is never hand-edited.
  It refuses unless `legacy.db` (the slice's source) has `IRI` fenced with a
  verified fence, has not routed the tag to another graph, and still holds
  exactly this slice's multiset for the tag in ROOT. Run it after `fence` and
  before `cutover`. The multiset check is still against the slice's facts,
  and the receipt's `plan.retarget` records the move from ROOT to `IRI`, with
  the fence revision and generation and the legacy file identity.
- `cutover` refuses unless the graph is fenced at exactly `--revision` and
  `--generation`. A stale generation is refused.
- Flags are an exact allow-list per verb, and secret-looking flags such as
  `--secret-access-key` are refused before any file is opened.

`pilot enroll` is described under
[Enrolling the pilot owner](#enrolling-the-pilot-owner).

### Reverse: routing a graph back to legacy

`pilot reverse` moves a routed graph back to the legacy file after its owner
has accepted writes, without losing them. It wraps
`Store::reverse_routed_graph`, and it is offline: stop the owner first.

```bash
# 1. Publish catalog R+1: the same as R, minus this graph's route.
quipu pilot catalog --write cat8.json --from cat8-input.json --execute
# 2. Rehearse, then reverse.
quipu pilot reverse --db legacy.db --owner-file owner.db --graph IRI \
    --revision 7 --generation 4 --catalog cat7.json --next-catalog cat8.json [--execute]
```

`--revision` and `--generation` are `R` and `G`, the catalog revision and
`Route.generation` that the legacy fence was set to at cutover. They are not
the owner witness generation. The verb refuses unless:

- catalog `R` routes the graph at generation `G`, and catalog `R+1` differs
  from it only by dropping that route;
- the legacy file is fenced for the graph at exactly `(R, G)`, and its copy of
  the graph holds no current facts;
- it can hold the owner file exclusively without waiting: an exclusive lock on
  the owner's writer lease (`<owner>.writer-lease`) and a SQLite
  `locking_mode=EXCLUSIVE` lock, both kept for the whole run. Any other
  process or connection that has the owner file open refuses the reverse,
  including a running owner that is idle with no transaction in progress.
  Stop the owner and every other client of the file first. Taking and
  releasing the hold writes nothing to the owner file.

With `--execute` it runs these steps. Each step is one SQLite transaction,
recorded in the legacy table `routed_graph_reconcile`:

1. Export every current fact in the owner's named graph, with its source tag.
2. Move the legacy fence from `(R, G)` to Reconciling at `(R+1, G+1)`.
3. Import every owner fact into the same named graph, each under its own source
   tag, and prove that the whole graph matches the owner. The proof compares
   graph, subject, predicate, typed object, valid time and source tag. On a
   mismatch the import rolls back and the fence stays Reconciling.
4. Re-prove the match, then lift the fence: the graph row and its producer
   source-tag rows.

An interrupted run resumes from the recorded step. Its receipt is identical to
an uninterrupted run's, `at` timestamp included. A dry run reports the current
state (`planned`, `reconciling`, `proven` or `lifted`) and writes nothing. The
owner file is only ever read, and it is kept.

Reverse receipts report `witness_state: UNKNOWN` by default: reversing the
facts does not establish the owner's current witness state. Pass `--journal J`
with the protected owner journal from trusted configuration to read completed
retirement evidence. A valid `Retired` journal matching the locked owner's
store identity and log epoch reports `witness_state: retired`. Missing,
unreadable, malformed, incomplete or unrelated journals report `UNKNOWN`;
no active witness state is inferred. Receipt reads never modify that journal.
The journal must remain outside transferable database files and backups.

### Retiring the reversed owner

`quipu::store::retire_pilot_owner` (an `ownership-witness-s3` build, Unix
only, like enrollment) retires the reversed owner's witness authority, so the
owner is RETIRED rather than merely unrouted. It takes the owner journal, the
owner file, the legacy database, catalog revisions R and R+1, the legacy ROOT
writer principal and the operator principal. The sealed source cut is never
supplied: it is derived from the owner file.

The two principals are command-line input, the same as `pilot enroll
--principal`. Nothing mints a principal. Each one must be a well-formed
identifier: nonempty, at most 512 bytes, with no leading or trailing
whitespace and no control characters. Each is recorded verbatim in the witness
record and the journal, so it can be audited. A root principal equal to the
pilot owner's own principal is refused. Both are checked against the
infrastructure-identity scoped registry when one is enabled; see
[Checking CLI principals](#checking-cli-principals).
`quipu pilot retire` wraps it, with the same `--witness-config` file as
`pilot enroll`:

```bash
quipu pilot retire --journal owner.journal --legacy-db legacy.db \
    --root-principal legacy-root-writer --operator pilot-operator \
    --owner-file owner.db --catalog cat-R.json --next-catalog cat-R1.json \
    --witness-config pilot.toml [--identity-registry registry.json] [--execute]
```

It retires only a reversed, unrouted owner. Before any witness call it
refuses unless all of these hold:

- it holds the owner file exclusively (the same lock as `pilot reverse`) for
  the whole run, so a running owner refuses;
- every graph catalog R routes to this owner has a reverse journaled `lifted`
  in the legacy file from `(R, G)` to `(R+1, G+1)`, and legacy no longer
  fences it; a missing row or a `reconciling` or `proven` reverse refuses and
  names the graph;
- catalog R+1 routes none of those graphs (nor any other) to this owner;
- each graph's current owner multiset equals the journaled reverse's
  `multiset_sha256`, so the owner wrote nothing after its reverse.

Under that lock it derives the cut: the owner's last transaction id, a
whole-store fact-cut digest over every current fact (domain tag
`quipu-owner-cut-facts/v1`), and the SHA-256 of a consistent serialized image
of the owner database. Then it runs, in order:

1. refuse unless the configured profile equals the witness profile, both
   principals are well-formed identifiers, the root principal is not the
   owner's, the destination is the legacy ROOT placement of that legacy
   database, and the witness head and the journal both name the owner's exact
   tuple;
2. witness reserve (one conditional create), then journal Active to Retiring;
3. witness retire with the derived cut, then journal Retiring to Retired.

There is no activation step. Legacy ROOT does not seek admission through the
witness, and a Retired witness record is terminal for that store tuple: a
later re-enrollment is a new genesis with a new tuple. The ROOT placement's
native digest uses its own domain tag, `quipu-legacy-root-native/v1`, so it can
never equal an enrolled owner's placement; a destination under the enrollment
tag is refused.

Any UNKNOWN witness reply (an error, a timeout or a lost reply) stops the run
with an UNKNOWN refusal, with no retry. Re-running resumes from what the
witness and journal durably hold and returns the same receipt. Afterwards the
journal no longer admits the owner (`role is RETIRED`).

The retirement is not signed. Its authority is the witness's create-only
conditional write plus the profile match, the same basis as enrollment, and
the receipt says so with `"signed": false`. The dry run runs every check and
reports the planned request, the derived cut and the reversed graphs, and
writes nothing. A re-run recomputes the cut; if the witness already records a
retirement with a different cut, the run refuses.

## Choosing a vector backend

`[quipu.vector] backend` selects the store's vector backend at open, for both
binaries: search, entity resolution, auto-embedding and the MCP/REST search
tools all go through the selected one.

```toml
[quipu.vector]
backend = "lancedb"
lancedb_path = ".bobbin/quipu/quipu-vectors"
```

**`lancedb` requires a binary built with the `lancedb` feature, and the release
binaries are not.** The feature drags in protoc and the whole datafusion tree,
which most deployments do not need. A binary that lacks it **refuses**
`backend = "lancedb"` at startup and names the rebuild — it does not fall back
to the SQLite table, because a deployment that has run `quipu migrate-vectors`
would then have every search answered out of the store it migrated away from.

Move existing embeddings across with
`quipu migrate-vectors --from sqlite --to lancedb`. See
[LanceDB Vector Backend](../architecture/lancedb.md).

## Configuration coverage

Some settings depend on build features or other options. For example,
`owl.reactive_materialize` needs both `owl` and `reactive-reasoner`.
`unwired_warnings()` warns about an enabled ingest pilot on an unsupported
build. It does not flag `server.enabled` or check spelling.

The server ignores many unknown keys, but rejects misplaced or misspelled
scoped settings that resemble a protected profile. Put the read profile
under [`[quipu.server.scoped_reads]`](../reference/scoped-reads.md) and the
replication profile under
[`[quipu.server.scoped_replication]`](../reference/rest-api.md#graph-scoped-replication).

## Priority Order

Configuration is resolved in this order (highest priority first):

1. **CLI flags** (`--db`, `--bind`)
2. **Project config** (`.bobbin/config.toml` in working directory)
3. **Global config** (`~/.config/bobbin/config.toml`)
4. **Built-in defaults**

Config files are not merged: the first file that loads supplies every
configured key, and the rest come from the built-in defaults. The two binaries
treat a bad file differently. `quipu-server` parses strictly and refuses to
start when the selected file is unreadable or invalid. The `quipu` CLI parses
permissively and skips an unreadable or invalid project file in favour of the
global file, then the defaults. A valid project file without a `[quipu]`
section supplies built-in defaults in both cases and stops the search.

## CLI Overrides

CLI flags always take precedence:

```bash
quipu read "SELECT ..." --db /tmp/test.db    # Overrides store_path
quipu-server --bind 0.0.0.0:8080             # Overrides server.bind
```

## Read-only follower serving

A file-level replication operator can serve a changing follower with:

```toml
[quipu.server.replica]
primary_url = "https://primary.example"
expected_store_id = "<the primary's store_id>"
```

`expected_store_id` is the source store this follower must hold. It is read
only by `GET /replica/ready`, which answers 503 while it is unset.

Start `quipu-server --read-only --db /path/to/follower.db` from that configuration
directory. Keep `--read-only` in the service invocation: it refuses startup if
neither config nor `--primary-url URL` supplies a valid primary, even if the
config file disappears. `--primary-url URL` overrides the configured primary.
This is an opt-in serving role, separate from the older `server.read_only`
HTTP-only access-control flag. The default primary serving role is unchanged. Server startup now refuses invalid
or unreadable existing configuration instead of silently falling back to defaults.
Replica mode opens **only existing SQLite databases read-only**, with no schema
setup or migration. Every read connection explicitly waits up to one second for
short apply locks. It never falls back to opening a writable database. SQLite
may create WAL/SHM sidecars; the directory must support the follower's locking
protocol. Do not use `immutable=1` for a database that replication updates.

The replica does not initialize a keyword index, materialize OWL, register write
observers, load a signing identity, reset/checkpoint WAL, deliver subscriptions,
refresh graph-count snapshots, or prune events. Read policies (namespace, search
limits, labels and resolution) are still configured. Keyword search requires an
index already present on the primary. Attachments and external vector backends
currently refuse startup rather than silently dropping configured providers.
Graph-count metrics remain unavailable until an independent read-only refresh
contract is implemented; they must not be interpreted as healthy zeros.

Mutating HTTP routes return **503** with `reason: "read_only_replica"` and the
configured `primary` URL. Writes are never forwarded or redirected, including
signed writes: the refusal occurs before credential/nonce settlement. SQLite's
read-only handle independently refuses a planted writer that bypasses HTTP.
This role does not provision, replicate, promote or fail over a database.

### Keeping a follower current: `quipu follow`

`quipu follow` is the follower's only writer. It applies the primary's
committed change feed through the shared applier, so the follower database is
always at a source transaction boundary:

```sh
qp follow --primary http://primary.example:3030 --db /srv/quipu/follower.db
```

- It bootstraps by paging `GET /changes` from the follower's cursor
  (transaction 0 for a new follower) with old and new values, `--page-txs`
  transactions per page (default 200, at most 250) and a `--page-gap-ms`
  pause between pages (default and minimum 1000), one request at a time, so a
  bootstrap cannot push the primary toward its memory limit. It then tails
  `GET /changes/stream` from the cursor.
  `--bootstrap-only` exits once a page reaches the primary's watermark.
- A page body is read up to 256 MiB. A larger page is asked again with half
  the transactions, and the page size grows back once pages fit. One source
  transaction over 256 MiB ends the run with exit status 3, because no page
  can carry it.
- It reads only: no writer credential is needed. Every request carries
  `X-Quipu-Client: replica-follower`.
- The cursor is durable, so a restart resumes where the follower stopped. A
  dropped connection or an unreachable primary is retried with backoff (up to
  60 s).
- It never splices. Another source behind the same URL (a restore, a clone,
  removed history), a digest mismatch or a record it cannot reproduce exactly
  ends the run with exit status 3: rebuild the follower. A local store error
  exits 1.
- A primary that can never serve the follower's cursor also ends the run with
  exit status 3 and the primary's reason. Two answers mean this: an old
  retraction whose valid-time close was never recorded (HTTP 400, see below),
  and a member migration boundary after the cursor (HTTP 409). Any other error
  answer can be a passing fault of the primary, whatever its status. It is
  printed and retried with backoff. Versions up to 0.19.28 also answer HTTP 400
  for their own SQLite errors, and those are retried too.
- Graphs frozen into packs are not in the change feed, so a follower does not
  hold them. The run states how many the primary has (from `GET /graphs`), or
  that the count is unknown.

Run `quipu-server --read-only` on the same database to serve it; the two
processes share it through SQLite's locking.

Exit status 3 means that running `quipu follow` again cannot help. If a service
manager runs the follower, exclude that status from its restarts, or it repeats
the same stop for ever. In a systemd unit:

```ini
[Service]
ExecStart=/usr/local/bin/quipu follow --primary http://primary.example:3030 --db /srv/quipu/follower.db
Restart=on-failure
RestartPreventExitStatus=3
```

The unit then stays failed, where monitoring can see it, and the last line that
the follower printed gives the reason. If the primary changed or a record did
not match, `GET /replica/ready` answers 503. If the primary cannot serve the
cursor, the follower's data is still correct but gets no newer, and
`/replica/ready` stays 200.

#### Starting from a backup

A primary can hold an old retraction whose valid-time close was not recorded
and cannot be recovered. The change feed refuses that transaction, so a follower
that starts from transaction 0 stops there. A follower can start from a checked
backup of the primary instead, and follow the feed from the backup's last
transaction:

```sh
qp follow --primary http://primary.example:3030 --db /srv/quipu/follower.db \
  --from-backup /srv/backup/quipu.db --receipt /srv/backup/quipu.receipt.json
```

This happens only when both options are given. Later runs name neither. The
backup is one SQLite file (from `VACUUM INTO`, for example), and the receipt is
a JSON object written when the backup was taken:

```json
{
  "schema": "quipu-backup-receipt/v1",
  "sha256": "<SHA-256 of the backup file, in hex>",
  "integrity_check": "ok",
  "store_id": "<store_identity.store_id>",
  "log_epoch": "<log_epoch.epoch>",
  "latest_tx": 48211
}
```

`integrity_check` is the result of `PRAGMA integrity_check` on the backup, and
`latest_tx` is its highest transaction ID. Other fields are ignored.

The start is refused with exit status 3, and creates no database, when:

- a receipt value is missing or malformed, or the hash, the integrity check, the
  store ID, the log epoch or the last transaction differs from what the backup
  file holds. Each value is read again from the file, and the feed continues
  from the transaction found there;
- the primary is another store or at another log epoch, is behind the backup, or
  does not serve its feed from the backup's last transaction;
- the database already exists, whether or not it follows a primary, or files of
  an earlier store are left beside it;
- the backup is itself a follower, changes while it is read, or has tables this
  Quipu version does not match.

The new database is built in `<database>.follow-start` and moved into place in
one step. A start that was killed leaves that directory and no database. Every
later `quipu follow` for the same database then refuses and names the
directory. Remove it, and start again. The build needs free space for a full
copy on the follower's file system.

A follower started this way cannot become a second writer:

- It is a new store with its own store ID and log epoch. Terms, transactions,
  facts and the graph registry are copied by name and nothing else is, so
  leases, ownership, grants, credentials and signing enrolments stay behind.
- This Quipu version refuses every write to it, and to any copy of it. Only
  `quipu follow` applies the primary's transactions. The one other local write
  that is allowed builds the keyword index. Embeddings cannot be added.
- Quipu versions that do not know this kind of follower cannot write to it
  either. The tables have triggers that call a function only newer versions
  provide. An older version, and any other SQLite program, stops with
  `no such function: quipu_replica_from_backup_is_read_only`. An older version
  stops like this whenever it opens the store for writing, which includes its
  `quipu read`.
- It cannot be adopted as an owner.

This prevents mistakes. It does not stop a person who may write to the file and
removes the triggers on purpose.

As in any follower, shapes, stored queries, datasets, vectors and event logs of
the primary are not present. Graphs whose facts are in other files are not
either, and the start names them. The follower is not ready
(`GET /replica/ready`) until it has caught up with the primary.

An unrecorded close in a transaction **after** the backup still stops the
follower with the primary's reason. Take a newer backup and start a new
follower from it.

### Lag observations

`GET /watermark` returns the serving store's `store_id` and `watermark_tx` using
indexed reads. A replica polls that endpoint on its configured primary every
15 seconds, with a two-second HTTP timeout, no redirects and a bounded response.
This is its only background task and performs no database writes.

Responses include `X-Quipu-Replica-Lag-Tx`. The metrics are:

- `quipu_replica_lag_transactions`: primary minus follower transaction IDs;
  **-1 means UNKNOWN**.
- `quipu_replica_lag_known`: 1 only for a successful observation no older than
  30 seconds; otherwise 0.

A failed request, malformed response, mismatched store lineage, primary behind
the follower, unavailable local connection, or stale observation gives UNKNOWN,
not zero. Values describe the most recent bounded observation, not an atomic
cross-host snapshot, elapsed seconds or proof of identical contents. The
replication operator must establish the same primary lineage and common-prefix
contract before interpreting transaction distance. A primary without
`/watermark` yields UNKNOWN until upgraded; no expensive fallback query runs.

For a follower built by `quipu follow`, "the same lineage" is the source it
follows: the lag compares the primary's watermark with the source transaction
the follower holds (its `replica_progress` record), not with the follower's own
store ID. Every response also states what the follower holds, so a reader can
judge staleness while the primary is unreachable:

- `X-Quipu-Replica-Source-Tx`: the last source transaction held;
- `X-Quipu-Replica-Source-Time`: when that transaction committed at the source;
- `X-Quipu-Replica-Confirmed-Age-S`: seconds since a primary last confirmed the
  lag, or `unknown` if none has since the server started.

The metrics `quipu_replica_source_tx` and `quipu_replica_confirmed_age_seconds`
carry the same values, with -1 for unknown.

`just replica-test /path/to/quipu-server /path/to/quipu` checks a scratch follower:
100 positive reads, unchanged main DB hash/counter/mtime across start and stop,
503 write responses, lag failure handling and a pending-subscription trap that
must never deliver. Library/server tests also plant a write against the actual
read-only connection. The scratch test does not change or probe production.

## Relay serving

A relay follows an upstream's scoped replication stream and serves its own
children, so the source serves one stream per relay instead of one per
follower (design: `docs/design/shared-applier-api.md` §6).

```toml
[quipu.server.relay]
upstream_url = "https://source.example"
# Optional; transport authentication for a protected upstream:
# upstream_credential_file = "/etc/quipu/relay-upstream.bearer"
upstream_store_id = "<the source's store_id>"
upstream_key = "<the source's stream key, ed25519 public key in hex>"
graphs = ["urn:graph:board"]
context_graphs = []
# Default true. Set false to copy facts without the source's shape history:
# request_shapes = false
```

To follow in the foreground without serving HTTP, use the configured relay
with one or more stop flags. For example, this stops at the first limit or
refused frame.

```bash
quipu-server --max-tx 100 --max-duration 30m --exit-on-refusal
```

`--max-tx` counts newly committed source transactions. `--max-duration` takes a
positive integer in seconds or with an `ms`, `s`, `m` or `h` suffix. The timer
includes reconnect waits. An in-flight commit finishes before exit. Without
`--exit-on-refusal`, a refused frame counts against the run across reconnects.
Without any of these flags the server continues serving and reconnecting.

The follower sends a new nonce to `POST /replicate/challenge` for each session.
It prints one JSON object with `committed_tx`, `first_source_tx`, `last_source_tx`,
`refused_frames`, `nonce` (hex or null), `bounded`, `started_at`, `ended_at`,
`duration_ms`, `stop_reason` and `session_closed` (local applier only).
Exit status is zero only at `max_tx` or `max_duration` with zero refusals and a
verified freshness bound in the final session. A limit reached before the
signed challenge response yields a nonzero exit. The local store is retained.

- The relay store starts empty, or as an existing replica of the same source.
  A store holding other facts is refused at startup.
- It needs its own signing key. Children pin the relay's key, never the
  source's.
- Upstream coverage is trusted only under the pinned `upstream_key`.
- `upstream_credential_file` contains one bearer token, optionally followed by
  one LF or CRLF. On Unix it must be an absolute path to a regular file owned
  by the server's effective user, with no group/other permissions (for example,
  mode 0600), at most 4096 bytes. Final symlinks are refused. Configured files
  are unsupported on other platforms. Inline token configuration is refused.
- The file is checked at startup and read again before each upstream stream
  connection and freshness challenge. An invalid, missing or refused credential
  never falls back to an anonymous request or a previously loaded token.
  Rotation affects subsequent requests; removing the file does not revoke an
  already open stream. Without this option the relay sends no Authorization
  header, preserving compatibility with explicitly open sources only.
- Both operations refuse redirects. The upstream URL must be HTTP(S), without
  user information, query or fragment; credentials belong only in the file.
  Stream responses must be HTTP 200 with `text/event-stream`; challenges must
  return HTTP 202. Errors omit credential contents and response bodies.
- For a filtered relay, configure [graph-scoped replication](../reference/rest-api.md#graph-scoped-replication)
  on the source. Put only the dedicated follower bearer in
  `upstream_credential_file`. Keep writer credentials off the relay host.
  Revoke grants on the source to stop delivery on an open stream. Provisioning
  and activation still require operator approval.
- A graph-scoped source refuses the relay's default request for its store-wide
  shape history with HTTP 403. Set `request_shapes = false` to copy only the
  granted facts. The relay then reports its shapes revision as `unknown`, and
  [reads that require a revision](../reference/rest-api.md#scoped-relay-reads)
  are refused.

- It accepts writes only from its upstream stream. Every write endpoint except
  `/replicate/*` answers 503 with `reason: relay`. Like a replica, it runs no
  writer jobs, reasoner, OWL materialization or projection installs.
- For local FTS5 search, send `POST /search` with an explicit dataset, for
  example `{"mode":"keyword","query":"clockwork","graph":"urn:graph:board"}`.
  Use `graphs` for a nonempty list. Every graph must belong to the relay's
  data subscription. Select subscribed `ROOT` as `urn:quipu:graph:root`.
  Omitted, unrestricted and outside scopes are refused. The relay checks
  `X-Quipu-Min-Source-Tx` and returns the same evidence headers as `/query`.
  A missing bootstrap or disabled, absent or incomplete index returns HTTP
  503 with `reason` set to `index_unknown`. For semantic, hybrid or automatic
  mode, HTTP 503 with `fallback` set to `main` tells the client to retry on
  the primary. The relay never forwards the request or computes embeddings.
  The full request contract is in
  [Scoped keyword search on a relay](../reference/rest-api.md#scoped-keyword-search-on-a-relay).
- A child may ask only for graphs inside `graphs` and `context_graphs`.
- A child's freshness challenge is answered only from an upstream proof the
  relay requests after the challenge arrives. With the upstream unreachable,
  children's freshness stays UNKNOWN.
- Every response carries `x-quipu-relay-staleness-ms`: the relay's proven bound
  from its upstream, or `unknown`.
- `server.replica` and `server.relay` are exclusive.

## Local endpoint serving

`quipu-server --local-endpoint <path>` serves only the local profile of
one local endpoint (design: `docs/design/local-endpoint.md`): a shared relay and
each lead's writable mini behind one owner-only Unix socket. It is off unless
this flag is given, accepts no other option, and never opens the main store
or binds the main listener. The file is its own TOML, not `config.toml`:

```toml
manifest = "/srv/quipu/local/manifest.json"   # the local manifest generation
socket = "/run/quipu/local.sock"              # created with mode 0600
credentials = "/srv/quipu/local/tokens.json"  # principal, token_sha256, uid, loopback
loopback = "127.0.0.1:3031"                   # optional
```

Startup fails closed. Unknown fields, a manifest or credential file with any
group or other permission bit, an empty credential list, a manifest that does
not activate, a non-loopback address or an existing socket path each refuse
startup before anything is served. The credential file holds SHA-256 token
digests, never tokens. Every request needs exactly one bearer token, and on
the socket the peer UID must match the credential.

Use a JSON array for `tokens.json`. This template permits only socket
access. Replace the placeholder with 64 lowercase hexadecimal digits
and set `uid` to the connecting user's numeric UID.

```json
[
  {
    "principal": "https://example.org/agents/curator",
    "token_sha256": "<sha256-of-bearer-token>",
    "uid": 1000,
    "loopback": false
  }
]
```

Each entry needs a nonempty principal and a unique token digest. Omitting
`uid` requires `"loopback": true`. Enabling the TCP listener alone grants
no credential access to it. The local loader rejects extra fields such as
`credential_id` and `audience` from the server's named credential registry.

## Private bounded query specimen

`server.query_capture` is omitted by default. An omitted configuration or
`enabled = false` creates no capture worker, file or capture-state log. An
operator can explicitly configure `enabled`, an exact lowercase `query_sha256`,
`query_bytes` (1–4096), a unique alphanumeric/underscore/hyphen `window_id`, and
absolute `start_epoch_secs`/`end_epoch_secs`. The window is at most five minutes;
startup refuses an expired window or a start more than fifteen minutes ahead.
A parsed selector/window that fails validation disables the diagnostic without
changing normal query results; malformed configuration still follows normal
strict configuration-loading errors. There is no HTTP endpoint to arm it.

Only the first matching Seeds-category POST `/query` request can consume the
claim. Eligibility is the intersection of the absolute UTC window and its
startup-pinned monotonic start/end, so clock jumps cannot extend or start it early. At startup the
server exclusively claims `query-captures/<window_id>.json` beside the canonical
store file, using a same-owner private directory and descriptor-relative,
no-follow exclusive creation. Existing claims are never overwritten, including
empty files left by a crash: restarting cannot renew the attempt. Unsupported
platforms refuse enabled capture. Operators retain and adjudicate these private
artifacts; the server does not delete or retry them.

A capacity-one worker writes at most 16 KiB outside store locks. The record
contains exact raw SPARQL, bounded planning options, UTC, build identity and the
existing request/process/query/input digests. Headers, response bodies and
unknown JSON fields are excluded; omitted fields are explicitly flagged. Raw
query literals can be sensitive, and a digest is not anonymization. The Seeds
client category is an unauthenticated attribution label, not proof of caller
identity. Serialization overflow consumes the attempt and records refusal
without a truncated query. File failures leave an UNKNOWN partial or empty
claim; no request is retried. Default-off source deployment does not authorize
arming: use a separately approved window and flag-off rollback, then read back
that the flag is off.

### Validate a candidate before restart

Run the exact server executable that will serve the configuration, as the service
user and from the service working directory:

```bash
quipu-server --check-config /path/to/candidate.toml
```

This reads exactly that file, with no project or user configuration fallback.
It shares the server's strict TOML/profile parsing, memory/process topology,
session-key and bearer/registry checks. Configured credential registries are read
under the invoking user's permissions; keep their paths and candidate bytes the
same as the proposed deployment. Relative paths resolve from the working directory.
The command accepts no other flags, opens no store, binds no listener, starts no
workers, and exits nonzero on refusal without printing credential values.

An attest gateway registry requires `attest_http = true`, a compatible primary
profile and protected, distinct credentials. A registry reference with the HTTP
flag omitted is refused, just as at normal startup. Passing this check does not
prove store health, free ports, model availability or successful service startup;
retain deployment backup, restart observation and rollback. It does not enroll a
signer, enable the store's attested-write switch, or authorize a deployment.

### Attestation nonce retention

Writable primary servers prune spent attestation nonces once per minute,
starting immediately. Set `[quipu.server] attestation_nonce_prune_batch_size`
to control the rows deleted per pass (default `2000`, hard cap `2000`); `0`
disables the worker. Each pass uses one cutoff and releases the writer after
at most 32 deletions per transaction so waiting requests can proceed between
transactions. Read-only primaries, replicas and relays do not run it.
Only rows strictly older than the verifier's nonce horizon are eligible:
twice the 300-second attestation clock-skew window, including its safety
margin. Recent spent nonces remain recorded, so pruning preserves replay
protection. A backlog drains over successive passes; deletion makes SQLite
pages reusable but does not shrink the database file.
