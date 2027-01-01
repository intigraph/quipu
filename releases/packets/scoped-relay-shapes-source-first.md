# Upgrade a source and its relays to 0.20.0

Packet for the record `scoped-relay-shapes-source-first`. It is a runbook, not an
authorization. Tested on Linux x86-64 with invented stores, with the 0.19.27
release and a development build of 0.20.0. The other platforms were not tested.

It applies to servers with a `[quipu.server.relay]` table. A read-only standby
with `[quipu.server.replica]`, kept up by `quipu follow`, needs none of this.

## Check

List every relay with its upstream, down to the last child. For each client of a
relay, answer these questions:

- Does each query use one of the three forms in step 7?
- Does it use anything besides `/query` and keyword `/search`?
- May it get no answer while the relay has lost its source?

## Correct

1. Upgrade the source. Relays on 0.19.27 keep following it.
2. Upgrade the relays one by one, each upstream before its children. Stop the
   relay first.
3. Set its database aside, with the files beside it that start with the same
   name. Keep the signing key and the configuration. 0.20.0 does not start on a
   relay database made by 0.19.27.
4. Set the greatest acceptable age of the data. Without it, `/replica/ready`
   never answers 200:

   ```toml
   [quipu.server.relay]
   max_staleness_ms = 60000
   ```

5. Start 0.20.0 with the same database path, which is now empty. The relay copies
   its graphs again. Children on 0.19.27 keep following it, because it still
   signs with the same key.
6. Wait for status 200 before you send reads to it:

   ```sh
   curl -s http://RELAY/replica/ready
   ```

   The answer has `"ready":true` and a `shapes_revision`.
7. Change the queries of each client to one of these three forms. `GRAPH_IRI` is
   a graph from the `graphs` list of the relay:

   | Form | Example |
   |------|---------|
   | `FROM` | `SELECT ?s FROM <GRAPH_IRI> WHERE { ?s ?p ?o }` |
   | `FROM NAMED` with `GRAPH` | `SELECT ?s FROM NAMED <GRAPH_IRI> WHERE { GRAPH <GRAPH_IRI> { ?s ?p ?o } }` |
   | `graph` field of the request | `{"query": "SELECT ?s WHERE { ?s ?p ?o }", "graph": "GRAPH_IRI"}` |

   `GRAPH <GRAPH_IRI>` alone is not enough and gets 403 `outside_replica_scope`,
   like a query that names no graph. `FROM NAMED` without a `GRAPH` block gets
   200 with no rows. `DESCRIBE` always gets 403.
8. Send everything else to the source. For example, `/stats` and `/search_nodes`
   on a relay answer 403.

To keep answering reads while the source is away, set `request_shapes = false`
in the same table. The relay then copies facts only. `shapes_revision` is
`null`, and a read that requires a revision gets 409. Every relay below it needs
the same setting.

## Graph-scoped credentials

0.19.27 has no graph-scoped replication, so this is only for a new setup on
0.20.0. Without the switch below, the source answers 403 to a relay that
requests shapes. Either set `request_shapes = false` on the relay, or do this on
the source after both ends are upgraded:

1. Assign each shape history by its exact name:

   ```toml
   [quipu.server.scoped_replication.shape_scopes]
   board_rules = { graph = "urn:graph:board" }
   common_rules = "store_wide"
   ```

   A name that is not listed is not sent. A `store_wide` history is sent only if
   the follower's grant lists it in `store_wide_shapes`.
2. Start the source with `QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES=true`.

To take this back, unset the variable and restart the source. Relays that
still request shapes answer 503. Histories already copied stay on the relay.

## Roll back

1. Go back from the last child up to the source. A 0.20.0 relay that requests
   shapes gets no usable data from an older upstream.
2. On each relay, remove `max_staleness_ms` and `request_shapes`. 0.19.27 does
   not start while either is present.
3. Start 0.19.27 on the relay. It can use the database that 0.20.0 made.
4. On the source, remove `[quipu.server.scoped_replication]` if you added it.
   0.19.27 does not start with it.
5. If the source store has `cas` write grants, also revoked ones, replace them
   before you go on. Otherwise 0.19.27 refuses all scoped writers with 403.
   [Going back](../other-breaking-changes-0.20.0.md#going-back) has the
   commands, and more settings that 0.19.27 does not accept.
6. Start 0.19.27 on the source with the same database.

No source data is changed in either direction.
