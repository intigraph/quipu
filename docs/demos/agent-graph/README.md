# An agent and its graph

![The agent works in the terminal on the left while the Quipu explorer shows the graph on the right](agent-graph.gif)

The demo registers its [shapes](scenario/shapes.ttl) once. To do the same
from this demo directory, run `quipu shapes load shop scenario/shapes.ttl --db demo.db`.

Steps 1 to 3 also pass `--shapes` explicitly to each `knot` command.
Neither step 4 command passes that flag. The migration knot runs with the
registered shapes and, in a SHACL build, `validate_on_write = true` by
default under `[quipu.shacl]`.

A scripted agent records what it learns about a small, fictional shop stack. On the left
is its terminal; on the right is Quipu's own explorer (`/ui`), served from the same store.
[The recorder](record.mjs) runs `quipu` against a fresh local store and displays
its output. The scripted captions use `qp`, shorten IRIs and queries, and omit
the database path and knot timestamps.

1. **Learn.** The agent records four services and their dependencies, each citing a trace
   or the service catalogue. They appear in the graph.
2. **Refuse.** It guesses that a cache sits in front of `orders`, with no source. The
   [shape](scenario/shapes.ttl) requires `sourceKind` and `prov:wasDerivedFrom`, so the
   write is refused: the graph does not change.
3. **Correct.** Citing a trace, the same claim is accepted and the node appears.
4. **Change.** `orders-db` moves from `db-a` to `db-b`: the old host is retracted (`qp retract`
   has no valid-time argument, so `db-a` ends at the moment of retraction) and `db-b` is
   recorded as valid from January 3.
5. **Ask the past.** `--valid-at 2026-01-02T12:00:00Z` answers `db-a`; the current read answers `db-b`.

The data are illustrative fixtures under `https://example.org/shop/`. No server outside
the recording, no credentials and no real hosts are involved.

## Re-record it

Needs Node 18+, Chrome or Chromium, Python 3 with Pillow, and a Quipu build
(`quipu` and `quipu-server`, for example from `cargo build --release --features shacl,onnx,owl,server`).

```bash
cd docs/demos/agent-graph
npm install
node record.mjs <dir-with-quipu-binaries> out      # CHROME=/path/to/chrome to override
python3 make-gif.py out/frames agent-graph.gif 960
```

The recorder stops if the step 2 command succeeds. Any command failure
passes that guard. Check the displayed SHACL violations for the missing
provenance before attributing the refusal to the shape. `out/` also holds the full-resolution WebM.
