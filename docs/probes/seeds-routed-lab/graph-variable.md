# Graph variables on one store and on a split store

`graph_variable.py` runs the same queries and the same Seeds commands against
two loopback servers that hold the same synthetic messages. One keeps every
graph in one file. The other keeps this week's message window in an owner file
and last week's in the legacy file.

| Raw run | Quipu server | Result |
| --- | --- | --- |
| [`graph-variable-before.json`](graph-variable-before.json) | `0867ad69b624` with only test files added, so it reports `git_dirty` | FAIL |
| [`graph-variable-after.json`](graph-variable-after.json) | `86ebd86c79bb` | PASS |

Both runs use debug builds and the released Seeds 0.45.0 client. Each file
holds the query text, HTTP status and full body for both stores (`pairs`), the
client listings (`inbox`), the commands and the server versions. The single
store gave the expected answer to every query in both runs.
SHA-256 digests of scratch files are masked as `$SHA256`.

## Split store, before and after

| Query | Expected rows | Before | After |
| --- | --- | --- | --- |
| `VALUES ?g` + `GRAPH ?g`, owner graph | 2 | 400 | 2 |
| the same, with `FROM NAMED` | 2 | **200 with 0** | 2 |
| `VALUES ?g` + `GRAPH ?g`, both graphs | 3 | 400 | 3 |
| the same, with `FROM NAMED` | 3 | **200 with 1** | 3 |
| Fixed `GRAPH <iri>`, owner graph | 2 | 2 | 2 |
| Fixed `GRAPH <iri>`, empty graph in each file | 0 | 0 | 0 |
| `GRAPH ?g` with `FROM NAMED`, no `VALUES` | 3 | 3 | 3 |
| `GRAPH ?g` with neither | refusal | 400 | 400 |
| `VALUES ?g` + `GRAPH ?g`, no credential | refusal | 400 | 403 |

## Seeds inbox

Three messages with known IDs go to one reader: two sent by the client this
week and one written into last week's window. The run compares IDs, not only
counts.

| Command | Before, split store | After, split store |
| --- | --- | --- |
| `sd msg list`, with and without `--to` | exit 1 | the 3 known IDs |
| `sd msg list --unread --ttl 0 --weeks 3` | exit 1 | the 3 known IDs |
| `sd msg count` | exit 1 | 3 |
| `sd msg list --unread` and `sd msg inbox` | the 3 known IDs | the 3 known IDs |

## Seeds changes still needed

Two other Seeds 0.45.0 queries give the server no graph range, so a split store
refuses them with 400:

- **Delivery receipt** (`src/native/remote/inbox.rs:164`). `sd msg send` writes
  the message, then cannot confirm it and exits 8 with `INDETERMINATE`. The
  runs record this under `sends` and `refused`. Reading the binding first and
  then the window with a fixed `GRAPH <iri>` would work.
- **Blocker graph discovery** (`src/blockers/condition.rs:70`), which lists all
  graphs. This was found by reading the source; the runs do not exercise it.

A send writes three graphs in one update: the window, the window's
`#seeds-provenance` graph and `message-bindings`. All three must be members of
the same owner. Otherwise the server refuses the send with 409.

## Run it again

```bash
python3 docs/probes/seeds-routed-lab/graph_variable.py \
  --binaries target/debug --seeds-client "$(command -v sd)" \
  --quipu-sha "$(git rev-parse HEAD)" --output /tmp/graph-variable.json
python3 -m unittest discover -s docs/probes/seeds-routed-lab -p 'test_graph_variable.py'
```

`target/debug` needs `quipu` and `quipu-server` built with
`--no-default-features --features full`.
