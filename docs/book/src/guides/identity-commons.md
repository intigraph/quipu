# Per-identity stores with a shared read-only commons

Run one server process for each identity's writable database. Attach a shared
commons database read-only to each process. A separate commons server owns writes
to that file:

```text
identity client --identity bearer--> identity server --> seat.db (read/write)
                                          |
                                          +----------> commons.db (read-only)
commons curator --commons bearer--> commons server ---> commons.db (read/write)
```

A database produced by `quipu mini materialize` can be the identity server's
main database. Its materialized facts remain queryable; the server can accept
local writes and load shapes. Mini materialization still requires the owner
registry and catalog described in [Mini transaction declarations](../sharing/mini.md).
Serving the file does not perform a merge back to its home owner.

Configured attachments currently disable the server's ordinary read pool:
reads use the composed main connection so they retain the attachment topology.
Parallel graph search still opens independent shard readers. Budget query
concurrency accordingly when choosing this topology.

## Configure the identity server

Use separate working directories and configuration files for the two processes.
For the identity process, configure:

```toml
[quipu]
store_path = "seat.db"
base_ns = "https://example.org/"

[[quipu.attachments]]
alias = "commons"
path = "../shared/commons.db"

[quipu.server]
bind = "127.0.0.1:3031"
auth_token = "FAKE_SEAT_BEARER"
read_auth = "bearer"

[quipu.search]
keyword = true
parallel = true
```

The commons process uses `commons.db` as its main store and its own bearer,
such as `FAKE_COMMONS_BEARER`, with `read_auth = "bearer"`. These are synthetic
examples; supply independent secrets in an actual installation.

Attachments always mount read-only. They contribute named graphs, excluding
their ROOT and internal metadata graph. Put shared facts in an explicit graph,
for example `https://example.org/commons`. Independent files must have disjoint
term spaces: use `quipu db respace` offline to prepare a separate destination
file before either process opens it. See
[Pack composition](../concepts/pack-composition.md) for compatibility requirements.
Use the prepared file as the commons server's main store too; writing the old
source file will not update the attached destination.

## Bearers and probe matrix

The identity server's bearer authorizes reads of both its main store and its
attachments. Possession of the commons server's bearer does not authorize the
identity server. Conversely, the identity bearer grants no commons write access.
This topology provides process-level identity isolation; an attachment is shared
knowledge readable by every authorized client of that process.

| Probe against identity server | Expected result |
| --- | --- |
| `/query` with identity bearer and explicit commons graph | Shared facts visible |
| Hybrid `/search`, `all_graphs: true`, identity bearer | Separate commons shard and per-hit provenance |
| `/query` or `/search`, anonymous or commons bearer | 401 |
| `/health` and `/version`, anonymous | 200 |
| `/knot` into main store, identity bearer | Accepted |
| `/shapes` load, identity bearer | Accepted |
| `/knot` into attached graph, identity bearer | Clear read-only refusal |
| Mixed SPARQL update into local and attached graphs | Refused, no local partial write |
| Commons server commits into existing shared graph | Visible on next identity query without restart |

Query the shared graph explicitly with `FROM <https://example.org/commons>` or
`GRAPH <https://example.org/commons>`. An omitted query dataset remains ROOT.
Search scope is independent: use `all_graphs: true` or select the commons graph
explicitly, especially with an older store whose persisted default is ROOT.

Parallel search reports `search_scope.execution = "parallel-graphs/v1"` and
coverage entries naming graph, store alias and status. Each hit's `provenance`
names its contributing graph and store. Inspect `partial` before treating an
empty response as evidence of absence. Hybrid search needs a query embedding
or configured embedding provider; the conformance test supplies fixed vectors
and exercises lexical plus vector search without a model download.
Materialization copies facts, not derived search indexes. Prepare the identity
file's lexical index with `quipu search-index backfill --db seat.db` before
using hybrid search, and prepare the commons index through its writer too.

## Live visibility and conformance

`tests/identity_commons_server.rs` starts two actual server binaries on temporary
stores with synthetic bearers. It materializes the identity file through the CLI,
warms attachment reads, then commits through the commons process in WAL mode.
The visibility assertion checks the first subsequent query and hybrid search,
completed within two seconds after the successful write response (about 9 ms
in a local run). This is a
bounded local test, not a production latency guarantee or a replication SLA.
It covers new rows in an existing, already registered graph; it does not promise
live discovery of new graph registrations or schema changes.

Run the focused test with:

```bash
just test --no-default-features --features shacl,onnx,server --test identity_commons_server -- --nocapture
```

A later server that routes multiple identity stores in one process would change
the serving layer. These same database files remain the storage units; this
pattern does not require combining identity data into a single writable store.
