# Read-only credentials cannot write

`read_only.py` starts two loopback servers with synthetic data and gives each
kind of caller its own `read_only` credential on each server.

- **central** is a split server. Its board graphs live in an owner file and are
  read through the composed path. Ordinary reads are open.
- **owner** is a separate writable server that holds the board graphs itself,
  with `read_auth = "bearer"`.

It sends every registered route with every credential and compares the store
files around each attempt: row count and content of every table. The recorded
run is [`read-only-results.json`](read-only-results.json), from a clean build
of `ed68e1b77cb2`.

The read result is weaker than the write result. The server answered 36 of the
90 read routes on central, and 38 on owner, with a status other than 2xx, for
example 400 for a sample request it does not accept. For those routes the run
shows only that the refused request changed nothing.

The lab turns off two server workers that write to a store without a request:
vector retention and webhook delivery. Any change it sees comes from a request.

The stores have no substring index, because no request here uses one and the
CLI refuses to build it during UTC minutes 10 to 20. The matrix can therefore
run at any time.

| Check | Result |
| --- | --- |
| 16 readers, 57 mounted write routes, both servers | 401 `missing_or_invalid_bearer_token`, store unchanged |
| The same readers on all 90 read routes | No read changed a store |
| 38 write tools on `/mcp` | Same refusal, store unchanged |
| Write paths spelled differently (`/knot/`, `//knot`, `/%6bnot`, `/KNOT`) | 4xx, store unchanged |
| Watermark and total rows before and after all of this | Equal on both servers |
| An ordinary named credential from the same registry, same requests | Admitted, 31 routes changed the store |
| Granted graphs | The known row comes back |
| A board graph outside the grant, `/graph-sets/query` | 403, alone or beside a granted graph |
| Unknown token, revoked token, the other server's reader | 401 on every write route and on owner reads |
| The same three on central board reads | 403, as [documented](../../book/src/reference/central-composed-reads.md) |

A revoked reader loses central board reads at once. The other routes use the
registry read at startup, so the revocation checks there follow a restart.

## What `read_only` does not do

It does not select graphs. A reader granted one board graph also read another
board graph, and a legacy graph, through central `/query` (`limits` in the
recorded run). Only `/graph-sets/query` applies grants for each graph. The
owner server applies none: a named reader there reads the whole store.

## An older release

Release 0.19.27 does not know `read_only`. The result depends on `read_auth`:

| Configuration | `--check-config` | Startup | A reader's write |
| --- | --- | --- | --- |
| `read_auth = "bearer"` | exit 2 | Refused, exit 2 | Not reached |
| `read_auth` not set | exit 0 | **Starts**, with a warning | 401, store unchanged |

In the second case the release drops the whole registry. No reader becomes a
writer, but every named credential stops working, ordinary writers included.
Both rows have `auth_token` set. Without it, writes are open to everyone.

## Each write route

The reader column is the same for all 16 readers on both servers. Two routes
belong to the ingest pilot, which this lab does not mount; for those,
`tests/named_reader_routes.rs` checks the authorization decision instead. A
writer status other than 2xx is a refusal after authentication, for example a
disabled feature or a request that needs a signed proposal. `/predicate/cas`
takes only its own kind of grant, so it refuses an ordinary writer too.

| Route | Reader | Ordinary writer, central | Ordinary writer, owner |
| --- | --- | --- | --- |
| `POST /graph/create` | 401 | 200, store changed | 200, store changed |
| `POST /graph/label` | 401 | 200, store changed | 200, store changed |
| `POST /knot` | 401 | 200, store changed | 200, store changed |
| `POST /retract/source` | 401 | 200, store changed | 200, store changed |
| `POST /episode` | 401 | 200, store changed | 200, store changed |
| `POST /episodes/complete` | 401 | 200, store changed | 200, store changed |
| `POST /set` | 401 | 200, store changed | 200, store changed |
| `POST /update` | 401 | 200, store changed | 200, store changed |
| `POST /patch` | 401 | 200, store changed | 200, store changed |
| `PUT /rdf-graph-store` | 401 | 201, store changed | 201, store changed |
| `POST /rdf-graph-store` | 401 | 204, store changed | 204, store changed |
| `DELETE /rdf-graph-store` | 401 | 204, store changed | 204, store changed |
| `POST /episode/retract` | 401 | 200, store changed | 200, store changed |
| `POST /retract` | 401 | 200, store changed | 200, store changed |
| `POST /shapes` | 401 | 200, store changed | 200, store changed |
| `POST /ontology` | 401 | 200, store changed | 200, store changed |
| `POST /queries` | 401 | 200, store changed | 200, store changed |
| `POST /datasets` | 401 | 200, store changed | 200, store changed |
| `POST /subscriptions` | 401 | 200, store changed | 200, store changed |
| `POST /entity_ref` | 401 | 400 | 400 |
| `POST /overlay/create` | 401 | 200, store changed | 200, store changed |
| `POST /overlay/write` | 401 | 200, store changed | 200, store changed |
| `POST /propose` | 401 | 200, store changed | 200, store changed |
| `POST /proposal/reject` | 401 | 200, store changed | 200, store changed |
| `POST /proposal/accept` | 401 | 400 | 400 |
| `POST /events/commit` | 401 | 200, store changed | 200, store changed |
| `POST /events/graph/commit` | 401 | 200, store changed | 200, store changed |
| `POST /project` | 401 | 200, store changed | 200, store changed |
| `POST /reason` | 401 | 200, store changed | 200, store changed |
| `POST /impact` | 401 | 200 | 200 |
| `POST /graph/freeze` | 401 | 200, store changed | 200, store changed |
| `POST /graph/thaw` | 401 | 200, store changed | 200, store changed |
| `POST /fluent/observations` | 401 | 400 | 400 |
| `POST /embed_backfill` | 401 | 200 | 200 |
| `POST /embed_backfill_graph` | 401 | 400 | 400 |
| `POST /embed_refresh` | 401 | 400 | 400 |
| `POST /knot/stage` | 401 | 400 | 400 |
| `POST /knot/promote` | 401 | 400 | 400 |
| `POST /knot/cancel` | 401 | 400 | 400 |
| `POST /import` | 401 | 200, store changed | 200, store changed |
| `POST /import/promote` | 401 | 200, store changed | 200, store changed |
| `POST /align/apply` | 401 | 400 | 400 |
| `POST /mapping/apply` | 401 | 400 | 400 |
| `POST /merge/apply` | 401 | 400 | 400 |
| `POST /mini/recover` | 401 | 400 | 403 |
| `POST /mini/hold` | 401 | 400 | 403 |
| `POST /mini/promote` | 401 | 422 | 422 |
| `POST /update/seal` | 401 | 400 | 400 |
| `POST /cas` | 401 | 422 | 422 |
| `POST /predicate/cas` | 401 | 401 | 401 |
| `POST /deck/present` | 401 | 403 | 403 |
| `POST /deck/attest` | 401 | 403 | 403 |
| `POST /attest/challenge` | 401 | 403 | 403 |
| `POST /attest/commit` | 401 | 403 | 403 |
| `POST /owner/knot` | 404 | 404 | 404 |
| `POST /owner/knot/seal` | 404 | 404 | 404 |
| `POST /share/asof` | 401 | 200 | 200 |
| `POST /replicate/stream` | 401 | 200 | 200 |
| `POST /replicate/challenge` | 401 | 404 | 404 |

## Reproduce

The matrix runs in CI as `tests/named_reader_matrix.rs`. A route added to the
router without an entry in [`read-only-routes.json`](read-only-routes.json)
fails `tests/named_reader_routes.rs`, which needs no server features.

```sh
just test --features full --test named_reader_matrix --test named_reader_routes
python3 docs/probes/seeds-routed-lab/read_only.py \
  --quipu TARGET/debug/quipu --server TARGET/debug/quipu-server \
  --previous-server RELEASE/quipu-server --output local-results.json
```

`--previous-server` is optional and is not part of the CI run, which stays
offline.
