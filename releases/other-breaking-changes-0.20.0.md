# Other breaking changes in 0.20.0

Three breaking changes of 0.20.0 have their own record in
[BREAKING-CHANGES.md](BREAKING-CHANGES.md): restoring an enforced store, upgrading
the source before its relays, and, only if #2042 is part of the release, the
`carried` field in the change feed. This document covers the other 29 in one line
each. It is a draft and approves nothing.

Read groups A to C before you upgrade. They can lose data, change answers without
an error, or stop a service. Most of group D only refuses a call that was wrong or
had no effect before.

Groups A to C were tried on Linux x86-64 with invented stores, with the 0.19.27
release and a development build of 0.20.0. Group D was checked against the merged
changes; only part of it was tried.

## A. Can lose data

| What changes | Who is affected | What to do |
|---|---|---|
| **Webhooks skip events (#1743).** After 8 failed attempts, about 2 to 6 minutes, the server gives up on a batch and goes on with the next one. Before, it kept trying. | Everyone with a webhook subscription whose receiver can be away for longer, or refuses the new body field `delivery_id` | Let the receiver accept `delivery_id` and repeated events. Raise `push_max_attempts` in `[quipu.events]`; 600 covers at least a day. Alert on `quipu_push_undelivered_total`. [Send skipped events again](#send-skipped-webhook-events-again) before they are pruned, by default after 30 days. |
| **Retracting an episode now also removes its facts in named graphs (#1744).** Before, the answer counted them as retracted, but they stayed. | Everyone who calls `/episode/retract` or `quipu_retract_episode` for an episode with facts in a named graph | Before each call, check that nobody still needs these facts. After a mistake, send the episode again; the history also keeps the facts. To remove facts that an earlier version left behind, repeat the call. |
| **Removing a rule also withdraws the facts that only this rule derived (#1909).** Replacing a shape set without the rule does the same. Before, they stayed. A new rule now derives from all stored facts at once. A file with a rule that cannot run is refused as a whole. | Everyone who loads shapes with rules into a server | Keep every rule whose results you need. Loading the rule again derives them again. Correct the rules that the error names. To withdraw what a rule removed earlier left behind, send `{"withdraw": ["RULE_ID"]}` to `/reason`. |

## B. Changes answers without an error

| What changes | Who is affected | What to do |
|---|---|---|
| **Named queries use the `graph` that you name (#1741).** Before, the answer came from ROOT. An unknown graph, `graphs`, `fork` and `include_kinds` are now refused. | Everyone who sends `graph` to `/ask` or `quipu_ask` | Name a registered graph, a dataset or ROOT. If you relied on the old answer, leave out `graph` or name ROOT. |
| **Search returns an IRI once for each graph that holds it (#1534).** Before, it came once. With the same `limit` you can get fewer different IRIs. | Everyone who searches more than one graph | Use `graph` and `entity` together as the key, or combine the rows yourself. Raise `limit` if you need as many IRIs as before. |

On a server with graph sets, the first lines about moved graphs in group C also
belong here. `COUNT` over attached files can also return a lower, correct number
(#1991); the release notes do not count that as a breaking change.

## C. Can stop a service or a scheduled job

| What changes | Who is affected | What to do |
|---|---|---|
| **The server does not start if its witness fails a check (#1957, #1984).** The witness must refuse a second create of the same key. Dry runs of set cutover and set reverse check it too. | Enrolled stores, including the owners in `[quipu.graph_sets]` | Before you upgrade, allow read and conditional create on `<prefix>-probe/*`, and make sure that [the witness server is suitable](../docs/book/src/getting-started/configuration.md#what-the-witness-server-must-do). Garage 2.2.0 and 2.6.0 are not. If the witness accepts a second create, do not go back to 0.19.27 to get around the check: two hosts could then own one store. |
| **Feeds and projections answer 503 for a moved graph (#1876, #1882).** Without a graph name, `/changes` answers 200 but leaves moved graphs out, and its cursor moves on. Before, both gave old records from the central file. | Readers of a server with `[quipu.graph_sets]` enabled | Read a moved graph from the feed of its owner, with a new checkpoint. For current data, send `/query` with `FROM` or `GRAPH` and turn on `central_reads`. Check the header `X-Quipu-Coverage`. |
| **Searches, exports and writes that need a moved graph fail with `graph_moved` (#1959, #1963, #1987).** A search that does not name it answers, but leaves it out and says `"complete": false`. Before, all of them used the old copy and said nothing. | Users of a server with `[quipu.graph_sets]` enabled | Send the request to the owner. Check `complete` and `search_scope.moved_graphs` before you treat "not found" as true. Keep class graphs and policy evidence in the file of the writer. |
| **Exports of a frozen graph fail (#1981).** Before, they wrote an empty result and reported success. Keyword search leaves frozen graphs out and lists them in `search_scope.frozen_graphs`; if you name one, it fails. | Everyone who uses `quipu graph freeze`, above all with scheduled exports | Run `quipu graph thaw <IRI>` before the export, or read the graph with SPARQL. Check the exports that you already have: those of frozen graphs are empty. |

## D. All others

### Stores

| What changes | Who is affected | What to do |
|---|---|---|
| Reversing a graph set can need temporary disk space beside each database (#1964). | Operators of graph sets | Keep free space for the largest member in each directory. |
| A graph of the kind `identity` can no longer be frozen (#1737). | Jobs that freeze graphs | Remove such graphs from the job. |

### Command line

These calls now stop with exit status 2 and do nothing.

| What changes | Who is affected | What to do |
|---|---|---|
| `read --tx` and `unravel --tx` refuse a value that is not a whole number of 0 or more (#1748, #1749). Before, `read` ignored it and showed current data. | Scripts that pass `--tx` | Correct the value, and check earlier results. |
| `acquire scope` refuses a sign in `--tx`, and `--tx`, `--source-store-id`, `--max-vm-steps` or `--deadline-ms` given twice (#1750, #1787). | Scripts that use it | Give each option once, and `--tx` as digits only. |
| `merge` and `fork promote` refuse `--propose` or `--slot-scoped` without `--emit-decisions`, and `--dry-run`, `--reviewer` or, for `fork promote`, `--actor` without `--decisions` (#1721). Before, they ignored the option and could write, even with `--dry-run`. | Scripts that use these options | Add the missing option or remove the other one. Check whether an earlier "dry run" wrote to the store. |
| `share` refuses `--actor` (#1724). It was never recorded. | Scripts that use it | Remove it. To name the author, sign the share and use `--attest-agent`. |
| `import delta` refuses `--db` and `--destination` (#1727). They never had an effect. | Scripts that use them | Remove them. |

### Server, MCP and Python client

| What changes | Who is affected | What to do |
|---|---|---|
| Parts of one search can see different states of the store if somebody writes at the same time (#1974). The metrics count an incomplete search without hits as `unknown`, no longer as `empty` (#1945). | Search clients and dashboards | Check coverage before you treat zero hits as an empty result. Change dashboards that count `empty`. |
| MCP refuses a filter on the subject over all named graphs above `search.max_join_rows` (#1948). A `GROUP BY` over `GRAPH ?g` can stop early with HTTP 422 (#1978). | Queries over all named graphs in a large store | Name a graph with `FROM NAMED`, or bind a predicate. |
| Asking for a signing prompt no longer uses up a grant (#1977). Grants that were reserved earlier can be signed again. At most 16 prompts can be open at once. | Users of the signing gateway | Withdraw every question that nobody should sign any more. After a 403, wait for the time in the answer. |
| A named query refuses a short name such as `item-42` where it needs a full IRI (#1645). Before, the answer was empty. | Callers of `/ask` and `quipu_ask` | Send the full IRI. |
| `quipu_search` refuses a `context_similarity_floor` below 0.52 (#1719). | MCP clients that set it | Use 0.52 or more. |
| A SPARQL `SERVICE` call is refused if the remote is below a trust or freshness floor, also with `SERVICE SILENT` (#1765). | Servers with a floor in `[quipu.labels]` | Correct the label of the remote, or lower the floor. |
| Two principals in a delegation chain that each hold `*` beside named graphs no longer pass on `*` (#1891). Together they could write to every graph before. | Setups with such grants | Name the graphs that both share, or make `*` the only `authorityOver` value. |
| The Python client does not follow a redirect for a request with a credential and raises an error (#1735). | Python programs behind a redirect, for example from HTTP to HTTPS | Set `base_url` to the final address. |

### Rust library and removed files

| What changes | Who is affected | What to do |
|---|---|---|
| `ReadGrant` has the new field `store_wide_shapes`, and `ScopedReplicationConfig` has `shape_scopes` (#1985). | Code that builds these structs | Add the fields. `Default::default()` gives empty ones. |
| `compact::PrefixCache` is removed (#1962). | Code that uses it | Use `PrefixMap::from_store`. |
| `push::deliver_tick` takes a `RetryPolicy` and another callback, and `Delivery` has new variants (#1743). `resolve_episode_nodes` takes a `graph` (#1672). `ReactiveReasoner::reload` returns the old rules (#1909). | Code that calls them | Adapt the calls. |
| Public configuration and result structs have new fields, and some public enums have new variants. | Code that builds or matches them | Use `..Default::default()` where there is a default, and add a `_` arm to each `match`. |
| The Desire Path recipe with its shapes, query and import script is removed (#1658). | Users of the recipe | Keep your copy from 0.19.27. |

## Programs that refuse unknown fields

Change such programs before you upgrade the server. 0.20.0 adds these fields:

| Answer | New fields |
|---|---|
| `GET /events` | `history_lost`, `pruned_through` (#1775) |
| `GET /changes` with graph sets | `coverage` (#1882) |
| Webhook body | `delivery_id` (#1743) |
| `entity.lapsed` event | `event_id` in the payload (#1743) |
| `POST /episode/retract` | `graphs` (#1744) |
| `POST /shapes`, if rules are involved | `rules` (#1909) |
| `POST /search` | more fields in `search_scope` |
| `quipu store restore` | `exclusive`, `store_id` (#1890) |

`GET /changes` on a single store has no new field. That changes only if #2042 is
part of the release: it adds `carried`.

## Send skipped webhook events again

1. Find the line in the server log that contains `push: ALERT`. It names the
   subscription and the skipped offsets, for example `offsets (0, 13] skipped`.
2. Make sure that the receiver works again and accepts repeated events.
3. Set the cursor back to the first number of that line:

   ```sh
   curl -s -X POST http://SERVER/events/commit \
     -H 'Content-Type: application/json' -H "Authorization: Bearer $TOKEN" \
     -d '{"consumer_id": "sub:SUBSCRIPTION", "offset": 0}'
   ```

The server sends every event after that offset again, also those that the
receiver already has.

## Going back

0.19.27 ignores `push_max_attempts`, so you can leave it in. New settings for
relays and scoped replication must go first; see the relay record in
[BREAKING-CHANGES.md](BREAKING-CHANGES.md). Going back does not bring back
retracted or withdrawn facts and does not send skipped events.
