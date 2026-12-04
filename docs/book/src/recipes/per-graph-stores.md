# Per-graph stores

A writable store owns one **term space**. Its term IDs are
`space * 2^40 + k`, with `1 <= k < 2^40`; graph ROOT keeps its sentinel ID 0.
Every term the store mints, including bootstrap graph terms and IRI references,
uses its own space. Opening the store again preserves that space.

Ordinary first opens retain the legacy default, space 0. Two such stores
cannot be attached together: their numeric IDs could refer to different IRIs.
Create writable graph stores in allocated spaces instead:

```sh
quipu store init --db home.db
quipu store init --db library.db --home home.db
quipu store init --db notes.db --home home.db
```

The home durably reserves the next free nonzero space in its `term_spaces`
registry. Reservations serialize across connections, skip attached spaces,
and are never recycled. Failed creation can leave an unused reservation;
retrying reserves a fresh space. Two stores allocated from the same home
therefore never share a space. Independent homes are separate allocation
domains: coordinate spaces before composing their files.

For an explicitly coordinated space, use:

```sh
quipu store init --db library.db --space 7
```

`--space` and `--home` are mutually exclusive. Initialization refuses an
existing destination; it does not change an existing store's space or IDs.
Native Rust callers can use `Store::create_in_space` and
`Store::allocate_term_space`. `quipu mini materialize` automatically reserves
a space through its home owner before creating the mini file, so its copied
and later written terms also stay in that space.

## Write locally, read through home

Create the named graph in the graph store, then start its own `quipu-server`.
Configure `[quipu.server].auth_token` on that server and supply its bearer on
write requests. For example, write Turtle with `/knot` and the `graph` field
set to `https://example.org/graphs/library`.

On home, configure the existing read-only attachment surface:

```toml
[[quipu.attachments]]
alias = "library"
path = "library.db"
```

Restart home once to mount the attachment. `/query` can then select it with
`FROM <https://example.org/graphs/library>` or `GRAPH`, and `/search` can
select it with the `graph` field. Hybrid search with parallel graph shards
reads the graph store directly; enable its keyword index or embeddings as
appropriate. Space collisions still refuse startup, including collisions
between two explicitly assigned nonzero spaces.

Keep the graph file and its WAL sidecars together. Later committed writes to
an already mounted graph are visible through ordinary WAL readers without
restarting home. The process acceptance test warms both home query readers
and parallel hybrid search readers, writes again through the graph server,
and requires both to see the new IRIs within five seconds. Adding a new graph
to the file is a separate graph-registry change; this guarantee covers writes
to graphs already mounted at startup.

## Respace copies

`quipu db respace` remains an offline operation for **read-only composition
copies**, including packs. Continued writing to its output is unsupported.
Use allocated spaces at creation for writable graph stores; respace is not
the creation or update path for them. Keep the original writable file as the
source of any future read-only copy.
