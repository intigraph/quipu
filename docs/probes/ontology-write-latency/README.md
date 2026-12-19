# Write latency during `POST /ontology` derivation

Question: do production `/ontology` callers derive entailments inline, holding
the writer for the whole derivation? This probe answers it from source and then
measures ordinary write latency on a throwaway store for each mode.

## How each action runs

`POST /ontology` dispatch is in `src/server/owl_materialize.rs` (`dispatch`):

| Request | Path | Writer held for derivation? |
|---|---|---|
| `{"action":"materialize"}` | `materialize` → `run`: snapshot from the read pool, derive privately, publish in 64-assertion batches | **No.** A server with no read pool refuses; there is no writer fallback |
| `{"action":"load","materialize":"deferred"}` | `load_deferred`: persist under the lock, then the same `run` | **No**, only the brief persist |
| `{"action":"load"}` or `"materialize":"inline"` | `ontology_locked` → `tool_load_ontology` → `Ontology::materialize` | **Yes**, for the whole derivation |
| `list`, `remove`, `retract_materialization` | `ontology_locked` | (no derivation) |

The library `tool_load_ontology` also accepts `action: materialize`, which derives
inline. The HTTP server never routes that action to it; only in-process library
callers can reach it.

## Production callers

| Caller | Request | Mode |
|---|---|---|
| goldblum `quipu-owl-materialize.sh` timer | `{"action":"materialize"}` | off-lock |
| camayoc `cy init` (`camayoc_cli/initialize.py`, `load_vocabulary`) | `{"action":"load", name, turtle}` with no `materialize` field | **inline**. It runs only when the vocabulary terms are missing (first setup or a vocabulary change), and then it derives over the whole store |
| `quipu_load_ontology` over the HTTP MCP transport (`src/mcp_transport.rs`) | passes the agent's input through to `/ontology` | the caller's choice; omitting `materialize` means inline |
| `quipu ontology load` CLI (`src/main.rs`) | local `--db` store, not the server | inline in that process. A live server's writers do not wait on it, but the SQLite write lock does |

No aegis, shantytown or tambo source posts to `/ontology`.

## Measurement

`run-probe.sh` seeds 120,000 facts (60,000 entities, one property, 50 classes)
and loads a 53-axiom ontology (`inverseOf`, `equivalentProperty`,
`subPropertyOf`, 50 `subClassOf`). Each derivation adds 240,000 facts. A client
writes one fact through `POST /knot` every 20 ms for the whole call, and
records each write's latency. Server: `quipu-server` 0.19.28, read pool 4,
SQLite on local disk.

```sh
bash docs/probes/ontology-write-latency/run-probe.sh
```

| Mode | Call duration | Writes landed during the call | Max write latency | Median write latency |
|---|---|---|---|---|
| `load`, inline (default) | 50.6 s | 7 | **48.5 s** | 96 ms |
| `load`, `"materialize":"deferred"` | 424.8 s | 4,769 | **4.09 s** | 29 ms |
| `{"action":"materialize"}` | 426.9 s | 4,437 | **7.67 s** | 33 ms |

Inline holds every write for nearly the whole derivation. Off-lock modes keep
writes flowing, but derivation is about eight times slower on this workload.

Off-lock is not stall-free. The `materialize` response reported
`max_writer_batch_micros` of 3,728,391: one 64-assertion publication batch held
the writer for 3.7 s. That batch accounts for most of the 7.67 s maximum. Which
batch it was, and why it was slow, is not established here.
That matches the earlier measurement on a production copy: 5.23 s blocked
inline against a 1.03 s maximum deferred, with the load taking 44 s instead of 5 s.

The single-run numbers are from one host. They show the shape of the trade-off;
they are not a production latency bound.

## Recommendation

- The goldblum timer is already off-lock. No change is needed.
- `cy init` should send `"materialize":"deferred"`. It should also treat
  `materialization.complete == false` as a setup failure. A deferred load
  returns HTTP 200 with that flag when derivation fails after the persist. The
  retry is `{"action":"materialize"}`.
- Agents loading an ontology through `quipu_load_ontology` against a live store
  should send `"materialize":"deferred"`.
