# Changelog

All notable changes to this project will be documented in this file.

[Breaking changes and running-system corrections](releases/BREAKING-CHANGES.md)
are generated from the versioned release records.

## [Unreleased]

## [0.20.0] - 2026-12-27

Version 0.19.28 was never published. All its changes are in 0.20.0.

### Breaking changes

Stores and replication

- `quipu store restore` and `Store::restore` refuse a copy of a store with enforced ownership (#1890). First stop the original writer and every later owner of that store. Then run the command with `--independent-recovery`, or call `Store::restore_independent`. Do not add the option to scripts as an automatic second try.
- `quipu store adopt` refuses a copied store with enforced ownership (#1835). Restore the copy to a new path with `quipu store restore --independent-recovery` instead, after the same checks.
- A relay requests shape history by default (#1708, #1985). Upgrade the source first, then the relays from upstream to downstream. A relay without verified coverage can return 503. For scoped replication, leave `QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES` off until both ends are upgraded. Classify each history by name in `[quipu.server.scoped_replication.shape_scopes]` and list any required store-wide histories in the grant’s `store_wide_shapes`. Unclassified histories are omitted. Then enable the switch on the source and bootstrap again. To opt out, set `request_shapes = false` in `[quipu.server.relay]`.
- Enrolled stores refuse startup if the witness accepts a second create of the same key or cannot be checked (#1957, #1984). Before upgrading, verify that conditional creates preserve the first record and grant read and conditional create access to `<prefix>-probe/*` alongside the existing prefix. Even a dry run of set cutover or reverse probes the witness.
- A graph-set reverse can require temporary disk space beside each database (#1964). Reserve space for the largest member in each directory before starting.
- With `[quipu.graph_sets]` enabled, feeds and projections answer 503 for a graph that another owner file holds (#1876, #1882). Read such a graph with `/query` and an explicit `FROM` or `GRAPH`, with central reads enabled.
- An `identity` graph can no longer be frozen (#1737). Remove such graphs from freeze jobs.
- In Linux x86-64 tests, 0.19.27 and development build a32a9c5d reopened, read and wrote stores used by 0.20.0 after we restored their original settings. We observed no loss of acknowledged writes after clean or forced stops.
  Both older builds issued new signing prompts for grant revisions already used on 0.20.0. If you see a repeated prompt, check the original receipt before taking any action. In separate tests, repeat commits failed. We verified signing records only for the cases tested. We did not test signed mini promotion.
  On 0.19.27, a stored `cas` grant blocks all scoped writers until you replace every such grant. Revocation alone is insufficient. Rebuild relay stores created by 0.19.27 when upgrading to 0.20.0. After restoring a backup, renew scoped writer grants.

Command line: these calls now stop with exit code 2 and do nothing

- `quipu read --tx` and `quipu unravel --tx` with a value that is not a whole number of 0 or more (#1748, #1749). Correct the value. Before, the bad value was ignored or gave a wrong answer.
- `quipu acquire scope` with a sign in `--tx`, such as `+1`, or with `--tx`, `--source-store-id`, `--max-vm-steps` or `--deadline-ms` given twice (#1750, #1787). Give each option once, and `--tx` as digits only. A malformed `--tx` gave exit code 1 before.
- `quipu merge` and `quipu fork promote` with `--propose` but no `--emit-decisions`, or with `--dry-run` or `--reviewer` but no `--decisions` (#1721). The same applies to `merge --slot-scoped` without `--emit-decisions` and to `fork promote --actor` without `--decisions`. Add the missing option, or remove the other one. Before, the command ignored the option and wrote to the store.
- `quipu share --actor` (#1724). Remove it; it was never recorded. To name the author, sign the share and use `--attest-agent`.
- `quipu import delta` with `--db` or `--destination` (#1727). Remove them; they never had an effect.

Server, MCP and Python client

- Central reads, exports and writes that would use a moved graph’s frozen copy now fail with `graph_moved` (#1959, #1963, #1987). Send requests to the owner. Keep class graphs and live policy evidence local to the writer, even with central reads enabled. For central searches, check `complete` and search the owners of graphs listed in `search_scope.moved_graphs` separately.
- Frozen graphs refuse graph exports and are omitted from keyword searches (#1981). Check `search_scope.frozen_graphs`. Read the archive with SPARQL or run `quipu graph thaw <IRI>` before exporting or indexing it.
- A search can share rankings again after a concurrent commit (#1974). Readers can still see different snapshots. Check coverage before treating zero hits as an empty result. Monitoring now counts incomplete searches with no hits as `unknown` (#1945). Update dashboards that count them as `empty`.
- Native MCP can refuse a subject filter over all named graphs above `search.max_join_rows` even with `LIMIT` (#1948). Bind a predicate or name a graph with `FROM NAMED`. A `GROUP BY` over `GRAPH ?g` can also stop early with HTTP 422 (#1978). Narrow the input before retrying.
- Issuing a signing challenge no longer spends a gateway grant (#1977). Previously reserved grants can be signed again. Withdraw any question that should no longer be signable. Only one signature can commit per revision. With 16 open challenges, wait for the retry interval in the 403 response.

- A webhook subscription no longer repeats a failed batch without end (#1743). After 8 failed attempts, which take a few minutes, the server records the batch as undelivered and goes on with the next one. Watch `quipu_push_undelivered_total`, and raise `push_max_attempts` in `[quipu.events]` if your receiver can be away for longer. The REST reference tells how to send a batch again.
- `/ask` and `quipu_ask` use the `graph` that you name and refuse an unknown one (#1741). They also refuse `graphs`, `fork` and `include_kinds`. Name a registered graph, a dataset or ROOT. Before, the answer came from ROOT.
- A named query refuses a short name such as `item-42` where it needs a full IRI (#1645). Send the full IRI. Before, the answer was empty.
- Search returns the same IRI once for each graph that holds it (#1534). If you need one result for each IRI, combine the rows in your client; use `graph` and `entity` together as the key.
- `quipu_search` over MCP refuses a `context_similarity_floor` below 0.52 (#1719). Use 0.52 or more.
- `/episode/retract` also retracts the facts of the episode in named graphs (#1744). Before, it reported them as retracted, but they stayed. Check callers that relied on that.
- Loading shapes refuses a file with a rule that cannot run and stores nothing from it (#1909). Correct the rules that the error names. If you remove a rule, the server also withdraws the facts that only this rule derived.
- A SPARQL `SERVICE` call is refused if the remote is below a trust or freshness floor in `[quipu.labels]`, also with `SERVICE SILENT` (#1765). Correct the label of the remote or lower the floor.
- In a chain of delegation, two principals that each hold `*` beside named graphs no longer pass on `*` (#1891). Name the graphs that both share, or make `*` the only `authorityOver` value.
- The Python client does not follow a redirect when a request carries a credential; it raises an error (#1735). Set `base_url` to the final address.

Rust library

- Add `store_wide_shapes` to `ReadGrant` and `shape_scopes` to `ScopedReplicationConfig` literals (#1985). Use `Default::default()` for empty collections.

- `compact::PrefixCache` is removed (#1962). Use `PrefixMap::from_store`, which keeps its own cache.
- `store::push::deliver_tick` takes a `RetryPolicy` and a new kind of callback, and `Delivery` has new variants (#1743). `resolution::resolve_episode_nodes` takes a `graph` argument (#1672). `ReactiveReasoner::reload` returns the old rules (#1909). Adapt these calls.
- Public configuration and result structs have new fields, and some public enums have new variants. Build the structs with `..Default::default()` where they have a default, and add a `_` arm to a `match`.

Removed files

- The Desire Path recipe, with its shapes, query and import script, is no longer in this repository (#1658). If you use it, keep your copy from 0.19.27.

### Added

- *(auth)* Attribute open reads to a presented bearer (#1688)([64fa612](https://github.com/scbrown/quipu/commit/64fa6123f75f013b2d0c23bd366bd3416734e319))
- *(server)* Log body size class and client header presence (#1687)([fc99860](https://github.com/scbrown/quipu/commit/fc99860f6f7258ae4a2d2ad79d0da276baaf57e6))
- *(ci)* Add a stack-boundary lint and remove the Desire Path connector from quipu (#1658)([6f6aaef](https://github.com/scbrown/quipu/commit/6f6aaefe8e2e4fcd94a16991185a14c227679b16))
- *(store)* Add a bounded exact-receipt evidence reader (#1697)([b40ecd6](https://github.com/scbrown/quipu/commit/b40ecd60900d593ba57b069063258e508d918ccc))
- *(projections)* Validity tokens that keep row pages and aggregates valid across a tx change (#1695)([4b13a45](https://github.com/scbrown/quipu/commit/4b13a45083919f8f0501d60339cb74e9c196a162))
- *(search)* Resolve versioned ontology proofs on the neighborhood snapshot (#1681)([03e284c](https://github.com/scbrown/quipu/commit/03e284cf2817e99c7db26dda559da93a9899bc70))
- *(events)* Emit entity.lapsed when a declared expiresAt deadline passes (#1699)([903e9f0](https://github.com/scbrown/quipu/commit/903e9f00df8d7af7d70330f010b2dfe0602e179c))
- *(replication)* Validate live grants once per check and verify buffered cut revocation (#1700)([b840fbc](https://github.com/scbrown/quipu/commit/b840fbc1af0d3ada5a075e8a69dbdd2fc395848b))
- *(server)* Account for exclusive resolve phases across read workers (#1679)([67f37ae](https://github.com/scbrown/quipu/commit/67f37aea4053769c83a9c3f3634619de26f44a91))
- *(metrics)* Reserve declared HTTP client labels at startup (#1707)([493a70c](https://github.com/scbrown/quipu/commit/493a70c7e97cca645855e97b434c5641845e427e))
- *(replication)* Gate scoped relay reads on signed snapshot coverage (#1703)([0e6c17d](https://github.com/scbrown/quipu/commit/0e6c17d89983b09d9ddd17320f4976022c489de0))
- *(metrics)* Callers declare an optional agent class for query metrics (#1663)([1adc062](https://github.com/scbrown/quipu/commit/1adc062a53adf121c5a574f5fbe6312c053affb9))
- *(relay)* Serve scoped keyword searches with signed coverage evidence (#1715)([3211b05](https://github.com/scbrown/quipu/commit/3211b05609937b5af7655e5e0cb1d0a73384d304))
- *(replication)* Allow scoped replication beside disjoint legacy replication identities (#1746)([28e0a9f](https://github.com/scbrown/quipu/commit/28e0a9ffc0a415cae6ff92c1277cbbbafc2ac599))
- *(metrics)* Count write-side requests by declared agent (#1647)([8a3687c](https://github.com/scbrown/quipu/commit/8a3687c4724a6295f841762a11d740392958ce28))
- *(server)* Trace episode admission and execution on terminal requests (#1646)([b2059ce](https://github.com/scbrown/quipu/commit/b2059ce7bc9e215bcc5f68138001db36f693806d))
- *(replication)* Authenticate shape history with scoped relay coverage (#1708)([3520ebf](https://github.com/scbrown/quipu/commit/3520ebff17ba5856f570cef96fe8e9b5e093dc8a))
- *(feeds)* Split the event hub, test cursor resume and enforce per-graph replicate grants in the feed cursor (#1726)([fc831a6](https://github.com/scbrown/quipu/commit/fc831a66beede482c026e2d2531db54d92062888))
- *(relay)* Support finite follower runs with freshness summaries (#1714)([105de59](https://github.com/scbrown/quipu/commit/105de59533c710051592760fbf2edb71a1f8eb67))
- *(events)* Distinguish pruned ROOT history from type-filter gaps (#1775)([c84201f](https://github.com/scbrown/quipu/commit/c84201f363247ea1e0949c33cd8da2fa26b43cd8))
- *(server)* Grant conditional ROOT writes for a single predicate (#1717)([d487fee](https://github.com/scbrown/quipu/commit/d487fee609ef2d8157c528e7957a5cd9645b599f))
- *(server)* Route opted-in episodes to enrolled graph owners (#1784)([9d8417c](https://github.com/scbrown/quipu/commit/9d8417c6ef0c0b5eb399d674880491c6d8e5d9d9))
- *(search)* Rank eligible ROOT entities before hybrid branch limits (#1788)([c8cea63](https://github.com/scbrown/quipu/commit/c8cea63825c111a971fe416caec0acd03a77403e))
- *(local-endpoint)* Route a shared relay and per-lead minis behind one endpoint core (#1752)([87d3d25](https://github.com/scbrown/quipu/commit/87d3d25b812c71bb17e38607a038b9ed65d981c3))
- *(query)* Measure routed read phases and add an offline scale probe (#1857)([31ee034](https://github.com/scbrown/quipu/commit/31ee0346783c8c15f28786c989b97bfd0cd0327d))
- *(metrics)* Count committed automatic vector inserts and replacements (#1858)([a26d1b4](https://github.com/scbrown/quipu/commit/a26d1b4b4602132d0ab147016282aa3aa480d166))
- *(search)* Admit verifiable neighborhood evidence and isolate search metrics (#1861)([d06b2fb](https://github.com/scbrown/quipu/commit/d06b2fb8694ffa133b18e68e4d866172e7634bbe))
- *(pilot)* Recover offline graph sets and retire reversed owners through the witness (#1790)([98df921](https://github.com/scbrown/quipu/commit/98df92187b3d48b9a523f2afccd1ee882b194bf6))
- *(search)* Exclude selected graphs by IRI prefix (#1868)([ae75ac7](https://github.com/scbrown/quipu/commit/ae75ac752bd327fda17c5c1f1198ffffcbd379a0))
- *(pilot)* Activate and fence a retired graph-set successor (#1845)([ff99cd9](https://github.com/scbrown/quipu/commit/ff99cd92ef6e90d4e67ea7cc64b24ea399951a4a))
- *(auth)* Support read-only named credentials for central queries (#1875)([d278735](https://github.com/scbrown/quipu/commit/d2787352d4c8ece0d9b15c93ccc573d64f14b26b))
- *(replication)* Serve signed streams from a graph-set owner (#1886)([6309605](https://github.com/scbrown/quipu/commit/630960561cb4f7c3b40d9d1fe67dd3d2dcbb15d9))
- *(replication)* Let a relay follow a graph-scoped source without shape history (#1904)([08d7bd9](https://github.com/scbrown/quipu/commit/08d7bd93e21bc10049e0ed55c95aba824bb64dc9))
- *(replication)* First copy for a push reader from a graph-set owner (#1896)([c968501](https://github.com/scbrown/quipu/commit/c968501e0c0a3dd80884cf67f34f9dc3c4ba7719))
- *(search)* Log keyword paths once per HTTP search (#1905)([2bff304](https://github.com/scbrown/quipu/commit/2bff304a704d033879c176c02dd926152c34ee95))
- *(reasoner)* Settle derived facts when rules change and time each observer (#1909)([37cc8e2](https://github.com/scbrown/quipu/commit/37cc8e2466695059d6d5175125e065759d3d6140))
- *(shapes)* Add an opt-in hardware inventory vocabulary (#1922)([b3fb0d5](https://github.com/scbrown/quipu/commit/b3fb0d56a6bd78564b2caeeffc99bc7eb4640e58))
- *(search)* Time merge prefix loading and name the call in slow records (#1923)([0e732e5](https://github.com/scbrown/quipu/commit/0e732e5bad74e5e617204df19d92406238a7827c))
- *(ui)* Vendor the Workbench editor and adopt the shared control-page theme (#1930)([82172c7](https://github.com/scbrown/quipu/commit/82172c7df39e46f9c05527641ae352d3cc082c79))
- *(pilot)* Move a graph set in one stop (#1950)([6675dcb](https://github.com/scbrown/quipu/commit/6675dcb3b71411c41f8947bf7212680f7e975178))
- *(ownership)* Refuse a witness that does not keep the first record (#1957)([5d167da](https://github.com/scbrown/quipu/commit/5d167da5bd83274cccb21e0dd05f47ce62af8e04))
- *(metrics)* Count partial graph searches and test shared-scan fallback (#1894)([5739483](https://github.com/scbrown/quipu/commit/573948335ac969dafbe3f3bb91e1c2c59c3acb03))
- *(store)* Recover unbound snapshots in place and report read-only startup (#1979)([2df6f8b](https://github.com/scbrown/quipu/commit/2df6f8b34f8ecba6d68cc0b0f41e1e33f408d0eb))

### CI/CD

- *(boundaries)* Enforce the stack-boundary lint (#1701)([75df7a2](https://github.com/scbrown/quipu/commit/75df7a272e448a34073d6cf1782b471fdf36205f))
- *(test)* Run the shacl and OWL suites in parallel (#1895)([4e3aee3](https://github.com/scbrown/quipu/commit/4e3aee3019df38a70cc568ff6f823946b0ee9ec8))

### Changed

- *(cli)* Share transaction parsing across read, query and unravel (#1783)([c52246c](https://github.com/scbrown/quipu/commit/c52246ce1eed55770e5e52377bcca34309902a9b))

### Documentation

- *(mcp)* Ship a VS Code mcp.json template for Copilot agent mode (#1671)([f6c2b67](https://github.com/scbrown/quipu/commit/f6c2b67516589daa7762fabb0d328c0e3af1e924))
- *(search)* Correct model install side effects and shipped hybrid balance (#1754)([529a3de](https://github.com/scbrown/quipu/commit/529a3de53d955c7785b4987f108951c01db4195a))
- *(design)* Map multi-file publication and handoff scenarios to delivery evidence (#1766)([c7b1f35](https://github.com/scbrown/quipu/commit/c7b1f353c2726969937472a4fc9ee1e5bb68ddc7))
- *(book)* Use the admitted share and shapes load syntax (#1762)([be9d2dd](https://github.com/scbrown/quipu/commit/be9d2dd8c995c1324e9fc97e5d591f1606bf2d5f))
- *(reasoner)* State that reactive-reasoner is in the default build (#1758)([51d90a2](https://github.com/scbrown/quipu/commit/51d90a2f3a2ea2863a3ac2a0d5b47389fa049466))
- *(fluent)* Document fluent HTTP and CLI limits and refresh stream filter status (#1774)([a6b76a4](https://github.com/scbrown/quipu/commit/a6b76a4d390a3cb42398fd28334398a3bbb5e2d5))
- *(book)* Correct tutorial and recipe examples against the current CLI and API (#1768)([5c6622e](https://github.com/scbrown/quipu/commit/5c6622e8dd93e3b06c6f59fa0c7becfe3941a8c9))
- *(governance)* Reconcile episode, SHACL, shape and REST governance docs with the implementation (#1734)([180d7b9](https://github.com/scbrown/quipu/commit/180d7b90ddb68b93491104321d32255b7736e0a5))
- Reconcile the REST, API, CLI and README reference with the implementation (#1736)([8fe5845](https://github.com/scbrown/quipu/commit/8fe58452bf9fec3111230745327657fc64b06593))
- *(reasoning)* Reconcile reasoning, search and graph docs with the implementation (#1733)([ef21269](https://github.com/scbrown/quipu/commit/ef212690bd5221a2ad59093771a228a40a8b0fea))
- *(graph-sets)* Docs parity, refuse freezing identity graphs, episode scope tests (#1737)([888d71c](https://github.com/scbrown/quipu/commit/888d71c4f31f4152a2443d7fdc1b43c4b8b7fb8f))
- Reconcile the CLI, REST, tutorial and operations docs with the implementation; docgen stops advertising --db on store-free commands (#1738)([85a02f6](https://github.com/scbrown/quipu/commit/85a02f6886f07488c8b71d6e8864723c9bcad1ef))
- *(book)* Clarify write checks, search, sharing and navigation (#1805)([00c28fb](https://github.com/scbrown/quipu/commit/00c28fb4ad806961ac62d879425669b5ac70e6ae))
- *(cli)* Clarify change feed pagination and generated command help (#1816)([84070bd](https://github.com/scbrown/quipu/commit/84070bd46e1bb57bd03c6e6d2554813bd5f76c09))
- *(examples)* Clarify graph queries, benchmark recipes and container storage (#1806)([fc4e363](https://github.com/scbrown/quipu/commit/fc4e3635ad65a58e5966ed313f7966c64224597f))
- *(quipu)* Clarify listener grants, policy enforcement and mini refusals (#1848)([b1332c6](https://github.com/scbrown/quipu/commit/b1332c60242f72f59304fbe8dfb0d93b49bfeab3))
- *(security)* Add a security and access model page to the book (#1908)([0fd6a4a](https://github.com/scbrown/quipu/commit/0fd6a4a6141ca75b19808adc5ee59ae26e2bce0a))
- *(rest)* Match the REST reference to the server routes (#1942)([ebe3cc7](https://github.com/scbrown/quipu/commit/ebe3cc7393ba6a03869e30a5d2d79ab3dbddce00))
- *(mcp)* Match the MCP tool reference to the tool schemas (#1936)([289653c](https://github.com/scbrown/quipu/commit/289653cae17d4481e5306ff0964ae407c301137f))
- *(cli)* Describe every command and option on the CLI pages (#1943)([0c11912](https://github.com/scbrown/quipu/commit/0c11912a13aef3e56b175200d6182b836f8a2555))
- *(readme)* Cite the shape-aware merge preprint, arXiv 2611.34870 (#1969)([74f52b8](https://github.com/scbrown/quipu/commit/74f52b80a67ca76fe7897f786a7727942c17634b))

### Fixed

- *(graph-sets)* Hold the legacy lineage latch through update commits (#1660)([2a35687](https://github.com/scbrown/quipu/commit/2a356871671d9b448341b967f551f38d28e84ac5))
- *(vector)* Wait for a busy shared vector copy instead of scanning SQLite (#1702)([2366342](https://github.com/scbrown/quipu/commit/2366342a63ec5c3b4f30bf8cc1af28f478fec2d0))
- *(sparql)* Charge SQLite scan work to the per-graph path budget (#1648)([43e18ec](https://github.com/scbrown/quipu/commit/43e18ecfb306319f824628627768fe8ec70ff001))
- *(queries)* Refuse a relative IRI where a param is the whole IRI (#1645)([1700983](https://github.com/scbrown/quipu/commit/17009833013542d74bbdb5969044d5db7bc2ef25))
- *(proposal)* Reuse loaded shape sets with byte-identical Turtle (#1710)([8673703](https://github.com/scbrown/quipu/commit/867370374f2facedef735ff0a0381a819b252bbd))
- *(cli)* Reject a malformed unravel --tx even with --valid-at (#1749)([85ad1b2](https://github.com/scbrown/quipu/commit/85ad1b265efd3c843d181050f7a2f2dbf69ea24b))
- *(align)* Check apply version before creating the derived graph (#1728)([65a5fe3](https://github.com/scbrown/quipu/commit/65a5fe34ce6eb8954ee9bc9275ba501bf4459a76))
- *(asof-share)* Charge every digest run against the spool quota before writing it (#1725)([ce50818](https://github.com/scbrown/quipu/commit/ce50818dbd4cf9cfd4833a6e2eea4cde4cace6cc))
- *(cli)* Cover mini and feature-gated pilot verbs in help and the command index (#1751)([a81b84a](https://github.com/scbrown/quipu/commit/a81b84af354f4e6fd84e55df808063aeda95ef6b))
- *(cli)* Refuse repeated singleton options in acquire scope before store open (#1750)([fe79584](https://github.com/scbrown/quipu/commit/fe795847b4d64bbaf92d92dee7d3d4c1d34cb633))
- *(cli)* Refuse a malformed read --tx instead of reading another snapshot (#1748)([509baed](https://github.com/scbrown/quipu/commit/509baed51002905d6a48ded7a3c762fd69cac327))
- *(share)* Clear a stale delta staging sibling and document share side effects (#1761)([28f8fb2](https://github.com/scbrown/quipu/commit/28f8fb27a9f7a3e567a2bf98cc7e9a0779504a85))
- *(episode)* Retract named-graph episode facts in their owning graph (#1744)([1d7c7d2](https://github.com/scbrown/quipu/commit/1d7c7d21a170984535e0e14e3b94493f9d1fcaa4))
- *(push)* Send webhook deliveries without holding the writer lock (#1743)([40ad270](https://github.com/scbrown/quipu/commit/40ad270a75cc4632cdf4c7bbdd2b5c6fc25b122e))
- *(ui)* Query the emitted episode predicates in the Episodes example (#1742)([04c92d9](https://github.com/scbrown/quipu/commit/04c92d9b3969f43a85a657338b76281ff1fdab10))
- *(governance)* Stop recommending unadmitted endorse commands in transition refusals (#1739)([8b5aeda](https://github.com/scbrown/quipu/commit/8b5aedaf8c6418894f0974af2546cd3dfbb21601))
- *(test)* Make the sharing-flag doc drift check compare real flags (#1731)([b13dec9](https://github.com/scbrown/quipu/commit/b13dec96eb0d26667b36626e221e188068eb4f40))
- *(cli)* Admit entity-ref group help without assuming a root spec (#1730)([a231011](https://github.com/scbrown/quipu/commit/a231011e185d04bc29981902aafb0bc89fd5b75d))
- *(cli)* Admit import promote --into, --retire-from and --dry-run (#1729)([b181dc3](https://github.com/scbrown/quipu/commit/b181dc3aa76dd8fbf315076f57e0410163d75f2f))
- *(cli)* Refuse share --actor, which no share output records (#1724)([131c051](https://github.com/scbrown/quipu/commit/131c05177fb8a479ebfbd8a16635fb0d039c7625))
- *(audit)* Dispatch audit tree before opening the store (#1723)([5061327](https://github.com/scbrown/quipu/commit/50613278ba41c4bbed2ef67e90c27afa30d08fda))
- *(cli)* Refuse unpaired preview flags on merge and fork promote instead of writing (#1721)([baadea7](https://github.com/scbrown/quipu/commit/baadea76c3ae50d9f6d3178afab9cdda85aa42f0))
- *(mcp)* Align context similarity floor bounds with native projection (#1719)([1778a23](https://github.com/scbrown/quipu/commit/1778a23345cd78ac831d66750565f9fef1ffcc72))
- *(search)* Preserve graph identity in search results (#1534)([b8ecafc](https://github.com/scbrown/quipu/commit/b8ecafc9ce465b0277cf027ff0b86d4c8cc72014))
- *(cli)* Honor --json on path draft and audit quarantine purge (#1745)([3c7f6e7](https://github.com/scbrown/quipu/commit/3c7f6e77bd08ef574d7551124088f216bd1fa325))
- *(ask)* Bind an explicit graph scope in quipu_ask and /ask (#1741)([9493936](https://github.com/scbrown/quipu/commit/9493936944fadce9573095875f01d7f80b346297))
- *(service)* Apply label floors to SPARQL SERVICE and record cross-store design status (#1765)([84c55c5](https://github.com/scbrown/quipu/commit/84c55c5860625bfa957728a0e6466888f2874b5d))
- *(docgen)* Stop advertising --db on validate and derive store-free commands from dispatch (#1767)([7b9d3e1](https://github.com/scbrown/quipu/commit/7b9d3e172a9d8bf4c6dbb5e7abeb3ae9d43dd1b2))
- *(cli)* State HTTP-only scope in fluent help footers (#1756)([9e0af71](https://github.com/scbrown/quipu/commit/9e0af71f6ec73f6295ffe7e017398465e275c051))
- *(store)* Select due facts in the lapse event savepoint (#1780)([a0388f0](https://github.com/scbrown/quipu/commit/a0388f0b155fec3bf6405fe063f188a46d0afbb1))
- *(cli)* Admit documented share recipient profile options (#1720)([a76eca9](https://github.com/scbrown/quipu/commit/a76eca9136b56487a14e81661dbd17c78918a95d))
- *(cli)* Refuse storage options that import delta never applies (#1727)([e26aed9](https://github.com/scbrown/quipu/commit/e26aed987b5e79b34d4f46c5930b95ed19f329fd))
- *(events)* Index retention cutoffs and shorten writer holds (#1778)([a4856ee](https://github.com/scbrown/quipu/commit/a4856ee3fc25c6c6007ac90c97ea0a1fc477527a))
- *(client)* Opt-in Python read credential, no credentialed redirects, and governance docs parity (#1735)([0049063](https://github.com/scbrown/quipu/commit/00490639d8c663c9f61c3b66c61fd4c1c1639cd6))
- *(server)* Admit scoped replication bearers to graph-authorized feeds (#1786)([48d1044](https://github.com/scbrown/quipu/commit/48d10448b8346643a602a09712bb3c23c1eafa45))
- *(cli)* Reject signed acquire scope --tx values and exit 2 for invalid input (#1787)([cbbe816](https://github.com/scbrown/quipu/commit/cbbe816b12d280fd8295f44eefff0c1afdd9761e))
- *(query)* Preserve the final fractional second of composed reads (#1793)([4151614](https://github.com/scbrown/quipu/commit/4151614b2f1decc4d1bee2e2fe88fceaf48bcd32))
- *(sparql)* Preserve multiple interior dots in prefixed names (#1833)([afdff44](https://github.com/scbrown/quipu/commit/afdff445f3dc932c979e0503326d3b4543f05fdc))
- *(query)* Stop abandoned HTTP reads at worker checkpoints (#1838)([6c12046](https://github.com/scbrown/quipu/commit/6c12046109ab7e0a091980f764ab75220185275b))
- *(mini)* Retire verified archive promotions with durable receipts (#1826)([607eb64](https://github.com/scbrown/quipu/commit/607eb64cdb703dc74831eccb11e5eb7882549f5c))
- *(pilot)* Reverse enrolled WAL graph sets and retire their owners (#1844)([3de8b88](https://github.com/scbrown/quipu/commit/3de8b886692135b1d55b21d61fcfd967c6380b44))
- *(store)* Preserve shape registry commit errors after automatic rollback (#1850)([55821c2](https://github.com/scbrown/quipu/commit/55821c2fe9a56d1fa78d859c2c4dbde19a58d190))
- *(mcp)* Preserve unambiguous agent attribution on native HTTP calls (#1830)([be75182](https://github.com/scbrown/quipu/commit/be75182139b291a7cfcaef87b48c07631b6f3f6d))
- *(search)* Refill bounded graph readers and report coverage totals (#1863)([0c9c7ad](https://github.com/scbrown/quipu/commit/0c9c7ad5dd1a70d8fc6bde9fef17592d4fe05e2a))
- *(fixtures)* Respace pilot and Seeds databases directly to their owner paths (#1867)([3506d12](https://github.com/scbrown/quipu/commit/3506d1297f5958d9f787336013b0e61029233152))
- *(store)* Fence the original writer before local ownership transfer (#1835)([53cebfe](https://github.com/scbrown/quipu/commit/53cebfe52f31f7695b0c438f5371bad7803e25d6))
- *(vector)* Honor request deadlines during shared copy waits and full scans (#1872)([3b39b51](https://github.com/scbrown/quipu/commit/3b39b51b40690376ac0d1b82c0139cff7546406f))
- *(sparql)* Evaluate correlated EXISTS in scalar expressions (#1871)([1ce88ce](https://github.com/scbrown/quipu/commit/1ce88ce5957ed013388e4a3bd8472853df7abc50))
- *(server)* Refuse incomplete local reads on split graph servers (#1876)([cee3a51](https://github.com/scbrown/quipu/commit/cee3a510c657e668d533807e2c7c105a78095016))
- *(replication)* Stop legacy stream proofs when graphs move to an owner (#1880)([6debe6c](https://github.com/scbrown/quipu/commit/6debe6c30d1919afe68b98f91f19433819070d6e))
- *(resolution)* Retain the label index across interleaved commits (#1881)([b142836](https://github.com/scbrown/quipu/commit/b1428367deaf532933d97faf60cb20a59c81c4bc))
- *(server)* Serve local feeds and projections on split servers (#1882)([087d47f](https://github.com/scbrown/quipu/commit/087d47f9f96f9b7de3025100f39a5fa1909d5261))
- *(query)* Answer graph variables bound by VALUES across owner files (#1879)([5bae612](https://github.com/scbrown/quipu/commit/5bae61292c1dd309e302081e2338c856c8e5f373))
- *(search)* Rank pooled graph candidates before reciprocal rank fusion (#1885)([640a070](https://github.com/scbrown/quipu/commit/640a070f8b5f689145efa51d44fc4dd8a34d8d49))
- *(search)* Load the shared vector copy before serving and keep it through pruning (#1893)([9670439](https://github.com/scbrown/quipu/commit/9670439cb64263ceb82133e7c2f2144d97d2b2d5))
- *(governance)* Stop mixed wildcard grants widening a delegation chain (#1891)([ffb52d4](https://github.com/scbrown/quipu/commit/ffb52d47429d965a84c38c92af7cbbdfa43a80e4))
- *(store)* Require an explicit choice to restore an enforced store (#1890)([5aa7c93](https://github.com/scbrown/quipu/commit/5aa7c930cdd0c32d1f1dfe03e33d5757b092b790))
- *(ask)* Answer stored queries across graph owners (#1888)([48fad1d](https://github.com/scbrown/quipu/commit/48fad1d60b2c43baf9559d9c62a4918ea44c039a))
- *(reasoner)* Run recursive rules to a fixpoint on reactive writes (#1892)([8add242](https://github.com/scbrown/quipu/commit/8add24273e82a82fbd9b252ccebc72fcd9054caf))
- *(replication)* Read a small graph through its own index on a new follower's first page (#1907)([0184174](https://github.com/scbrown/quipu/commit/0184174f01b37cefa7b6065f2c04857cbac1cc58))
- *(mcp)* Keep healthy lexical rows when a graph times out (#1914)([ae37113](https://github.com/scbrown/quipu/commit/ae37113c9443407bf0ef7b6f38fbfc1b31f2d526))
- *(search)* Warm the vector copy under any configured search mode (#1919)([abe7af2](https://github.com/scbrown/quipu/commit/abe7af2be86e0cafb6c422c40bdd385e387379f8))
- *(python)* Build the source package without the root Cargo.lock (#1921)([ba0d198](https://github.com/scbrown/quipu/commit/ba0d1980d82d017f04b50bc6581caff852f6c0b8))
- *(server)* Move the capability tests to the end of update_write_id (#1946)([7cc1aaa](https://github.com/scbrown/quipu/commit/7cc1aaa97387c570a53eee80e0d38cd0bea8f35c))
- *(ci)* Publish the release conformance report in the run that measures it (#1924)([aafc41d](https://github.com/scbrown/quipu/commit/aafc41d298b49c0110b1fdfd66b938c4c6f42bc4))
- *(search)* Return a node first when the query is its exact name (#1933)([74ff328](https://github.com/scbrown/quipu/commit/74ff3280529f560614830579cdede42b119151b0))
- *(server)* Stream from an enrolled store under the writer's admission (#1949)([c83484f](https://github.com/scbrown/quipu/commit/c83484f63dc7372803871c25387805bdf7f98e5c))
- *(sparql)* Look up listed subjects the store does not know instead of scanning (#1954)([4d8c5e6](https://github.com/scbrown/quipu/commit/4d8c5e668d90ca54a201459fb382e4fa9da6417e))
- *(server)* Start with an enrolled file that lacks a search index (#1953)([bc5a8bf](https://github.com/scbrown/quipu/commit/bc5a8bf2b457cb0699ec68d62d4e4518f67a565c))
- *(store)* Release a dropped file lock while a forked child still has a copy (#1973)([46d9659](https://github.com/scbrown/quipu/commit/46d9659a73c64f7996b2e5bee2a4d992f819f17c))
- *(attest)* Keep a signing question signable until it is signed (#1977)([d3c5720](https://github.com/scbrown/quipu/commit/d3c572090875d2f455130e4d10d9db7880c4ce48))
- *(sparql)* Match FILTER IRI constants interned only in an attached layer (#1937)([3f12dd4](https://github.com/scbrown/quipu/commit/3f12dd444d4bf3820b53ceeae57f96621d93bb68))
- *(sparql)* Keep one id per IRI when a layer's term is learned late (#1941)([e8dcc2f](https://github.com/scbrown/quipu/commit/e8dcc2f2ee6552f0e5153b9f472628888d861a10))
- *(search)* Name moved graphs instead of answering from their frozen copy (#1959)([804a968](https://github.com/scbrown/quipu/commit/804a9680083c898e54b49158cbf9bcd32dfd14f7))
- *(server)* Name the accepted signed methods in the bearer refusal (#1947)([9b4b892](https://github.com/scbrown/quipu/commit/9b4b892a9d03849560098f427e89d98e7f23b26f))
- *(metrics)* Count a zero-hit partial search as unknown, not empty (#1945)([edd8a13](https://github.com/scbrown/quipu/commit/edd8a131a498c5a5be31f577d506bc365abe830e))
- *(store)* Build the substring index in a prepared graph-set owner (#1956)([f2ac5d7](https://github.com/scbrown/quipu/commit/f2ac5d759969436a7cbc4047d2151090cb7919d0))
- *(ui)* Give the Explorer graph room on phones and use theme colors (#1951)([a04b411](https://github.com/scbrown/quipu/commit/a04b4110f591da3f54bfee0fb7807de1608c3ca9))
- *(sparql)* Refuse unanchored all-graph subject scans from native MCP (#1948)([b2cf88e](https://github.com/scbrown/quipu/commit/b2cf88e1898a1287fd8a1b1ecd785b73e9170659))
- *(server)* Refuse whole-graph reads of a graph that moved to its own file (#1963)([2e43fa5](https://github.com/scbrown/quipu/commit/2e43fa5837ae0e250004380b00eda297fdabb288))
- *(store)* Refuse frozen graph exports and report keyword search omissions (#1981)([af5c467](https://github.com/scbrown/quipu/commit/af5c467d4e391dbdf7e003f0e24f8517872016a8))
- *(ownership)* Explain witness probe permissions and test race and activation refusals (#1984)([33ee369](https://github.com/scbrown/quipu/commit/33ee36943f4ffa066deb398f4a607f2e02b01b19))
- *(set-reverse)* Invalidate the legacy digest after a failed step (#1986)([717d3bd](https://github.com/scbrown/quipu/commit/717d3bd3fd3a461657c59d4aff868c2d695deda3))
- *(replication)* Scope signed shape history and keep verified relay reads available (#1985)([d80cc06](https://github.com/scbrown/quipu/commit/d80cc0610f9c83439c614ad2d9f1fb1464380c8e))
- *(pilot)* Report incomplete owner indexes until graph-set import finishes (#1989)([a5554d6](https://github.com/scbrown/quipu/commit/a5554d6a97909e0abb0b85acb3cd5e617b95418c))
- *(store)* Check columns only in SQLite’s main schema for lexical index readiness, named-graph keyword search and knot ownership (#1992)([cf13d3d](https://github.com/scbrown/quipu/commit/cf13d3d0662152738b276aba8f06efa69f350f2a))
- *(governance)* Refuse write decisions based on moved graphs (#1987)([abf4252](https://github.com/scbrown/quipu/commit/abf42527d2cfa71aa36ca517802a9d52999374fb))
- *(locks)* Preserve process ownership across fork (#1988)([fe4952f](https://github.com/scbrown/quipu/commit/fe4952fcfe2699eedee475ada58ddca2aab38e86))

### Miscellaneous

- Release v0.19.28 (#1689)([d9f10bf](https://github.com/scbrown/quipu/commit/d9f10bf0515a4ac1aea96c0a8eca0f28114c1b8a))

### Reverted

- *(sparql)* Run a type test once per group again (#1932) (#1935)([d84e10c](https://github.com/scbrown/quipu/commit/d84e10c7d7e9ee18299fb0e46c177d44775f427b))

### Testing

- *(census)* State the empty gap ledger in the qualification record (#1693)([c6a52f1](https://github.com/scbrown/quipu/commit/c6a52f1d8454d2fd62cd4620180998cbb3f79f30))
- *(census)* Reject incomplete prior identity and reversed write times (#1685)([9828172](https://github.com/scbrown/quipu/commit/9828172b145141c06bbc69a54a4c35420635d188))
- *(search)* Freeze paired agent controls and verify fixture hashes at runtime (#1705)([edeb15d](https://github.com/scbrown/quipu/commit/edeb15d03d18ea11043b2ba3a14101e693ecbcf7))
- *(search)* Replay the startup keyword DDL through the real ownership fence (#1656)([a77e42c](https://github.com/scbrown/quipu/commit/a77e42c271956b5614124b26094d3e7c1b64101b))
- *(writer)* Borrow the CAS server fixture in contention checks (#1680)([7a574b4](https://github.com/scbrown/quipu/commit/7a574b4205dfee02b4a8729911cc46b6f95a834e))
- *(search)* Extend walk fairness property to hubs, all directions and tight caps (#1753)([71ef46a](https://github.com/scbrown/quipu/commit/71ef46a7cc78fa098ba20f401f38b3a538561074))
- *(store)* Profile offline composed read phases (#1781)([96be46f](https://github.com/scbrown/quipu/commit/96be46fd529f104d7fcb2e22f861e68ee4906779))
- *(episode)* Compare isolated and shared repository resolution and validation (#1785)([ed47cfb](https://github.com/scbrown/quipu/commit/ed47cfbd97d34ee299aa7477310a62ef46a22c7c))
- *(search)* Freeze per-call limits and compare global development controls (#1789)([51a2303](https://github.com/scbrown/quipu/commit/51a23036f6de54585bd6828398766953381ee830))
- *(store)* Reject a stale member epoch before graph-set reverse (#1791)([3578f34](https://github.com/scbrown/quipu/commit/3578f34e9a4972750ff6b6e29b1ffd102cd257d6))
- *(merge)* Verify native competency answers and document fixture gaps (#1812)([2b00136](https://github.com/scbrown/quipu/commit/2b00136bc613abf98925c6a5c1fb636d1dd29486))
- *(relay)* Measure continuous local visibility for two principals (#1817)([0338104](https://github.com/scbrown/quipu/commit/03381042e640515e9c6b8a67472557d3d4335bc7))
- *(cli)* Check tutorial and recipe commands through argument admission (#1837)([8ad54b1](https://github.com/scbrown/quipu/commit/8ad54b1ef66eff0e1b1f73a438bf5a73b73be73c))
- *(query)* Verify routed GitHub attempts and ROOT policy joins (#1847)([a390777](https://github.com/scbrown/quipu/commit/a390777cb2f4084791315b22f961d5781fd82f55))
- *(endpoint)* Isolate inferred companion joins on partial relay slices (#1852)([de170f9](https://github.com/scbrown/quipu/commit/de170f93ce1efb09cec33c61e4c9bea4fae542ca))
- *(replication)* Distinguish heartbeat replay from fresh challenge answers (#1854)([9688370](https://github.com/scbrown/quipu/commit/96883707c3a35ef7bd191bf4b618c9dd3301337e))
- *(merge)* Cover reciprocal share agreement and conditional refusal inputs (#1853)([574ad02](https://github.com/scbrown/quipu/commit/574ad023957726ceb26f59ef37766fa9ba08cafd))
- *(freeze)* Verify graph kind admission through CLI and shared tool handler (#1829)([f56363d](https://github.com/scbrown/quipu/commit/f56363d7e6e42e892089351eb89e36a6a0ed0cdd))
- *(pilot)* Verify single-owner episode parity and fenced reverse (#1856)([df15452](https://github.com/scbrown/quipu/commit/df15452d047b98121434f2c8c9b374b4de85305b))
- *(store)* Verify deletion, verdict and proposal boundaries (#1832)([1d83f6d](https://github.com/scbrown/quipu/commit/1d83f6da00c9f7dfb4fc5140b45222b6edf2bf5c))
- *(search)* Compare global and strict retrieval on frozen tasks (#1862)([bbe00ba](https://github.com/scbrown/quipu/commit/bbe00bad22afde8e9161dc65cbe4f132d84b5d7d))
- *(search)* Compare graph reader limits under an eight-core quota (#1877)([fd1d28c](https://github.com/scbrown/quipu/commit/fd1d28cecd761d3be2ad2afb062e2e2e07a259f0))
- *(mini)* Cover refresh after reference-only home changes (#1901)([6ff9e6e](https://github.com/scbrown/quipu/commit/6ff9e6e1290eae812f8eabe37e52259ad083abb7))
- *(mini)* Refuse a stale merge plan after an unrelated home transaction (#1898)([3df5312](https://github.com/scbrown/quipu/commit/3df531286a025be77df4a6cd4a5f712da63a3b56))
- *(auth)* Prove read-only named credentials cannot write (#1887)([f7d6187](https://github.com/scbrown/quipu/commit/f7d61872dbc5dc4f9c28722ef96837277a5624e3))
- *(mini)* Refuse final retirement after a late local edit (#1903)([a592be6](https://github.com/scbrown/quipu/commit/a592be6529e19b7dc2f32f8c968f2ef4b69cf44e))
- *(mini)* Keep receipt lookup scoped to its owner (#1897)([f074937](https://github.com/scbrown/quipu/commit/f0749378efb67a6cbeaa2ef18be21b7588f62c23))
- *(pilot)* Refuse set reverse to a catalog that does not advance (#1902)([13fd548](https://github.com/scbrown/quipu/commit/13fd548f1001a4862e29c3f8031b9d0588c15fa7))
- *(mini)* Prove recovery leases stay isolated between sibling seats (#1899)([fc301de](https://github.com/scbrown/quipu/commit/fc301de5f79487b6e8a260e2c4c0bbe402360b5e))
- *(pilot)* Refuse a set reverse that drops only the middle member (#1900)([0529aca](https://github.com/scbrown/quipu/commit/0529acab3b401905c247b61dafd673eee8db6708))
- *(pilot)* Cover torn journals and overlapping names in set reverse (#1906)([f5f0ade](https://github.com/scbrown/quipu/commit/f5f0ade85a088000f05cbc74f899e5710d88e604))
- *(pilot)* Refuse a set reverse whose owner file was replaced (#1910)([ba927da](https://github.com/scbrown/quipu/commit/ba927da8710c4af7ad02d5b1b0aa30baaab7108a))
- *(pilot)* Kill an ingress owner handoff and reverse at every sync (#1917)([c0c10dd](https://github.com/scbrown/quipu/commit/c0c10dd3c6e5269681e438e67d7dc0ba7a9025ed))
- *(server)* Cover concurrent sibling owner writes in composed reads (#1916)([588cbf0](https://github.com/scbrown/quipu/commit/588cbf0f328217923021ca8da205486a958c0c1b))
- Read the whole request in the hand-made HTTP servers (#1940)([220988c](https://github.com/scbrown/quipu/commit/220988c6a76f1c32b676b44306c3a714801bbdae))
- *(search)* Check matched 24-hour latency windows offline (#1913)([cd008f9](https://github.com/scbrown/quipu/commit/cd008f9a44a072737e2c02f0df8879f84df8ddfa))
- *(query)* Name own and foreign terms in ingress isolation (#1965)([7c4b8d2](https://github.com/scbrown/quipu/commit/7c4b8d29c89529f2c81a5919964ad390e559d1df))
- *(search)* Refuse a strict keyword search over partial graph coverage (#1967)([4584df7](https://github.com/scbrown/quipu/commit/4584df738e8759bee8ca0a44e3374da811ab6587))
- *(shacl)* State the unknown-term and computed-target admission gaps (#1966)([0e26d06](https://github.com/scbrown/quipu/commit/0e26d0677e0f57aa179de64aef320467a84b752c))

### Perf

- *(vector)* Rank resolution candidates on the shared in-memory vector copy (#1686)([99f223b](https://github.com/scbrown/quipu/commit/99f223b4d0920e5af0b7eb1fa88c5380feb5e9cb))
- *(search)* Share FTS ranking across compatible graph readers (#1694)([667ec58](https://github.com/scbrown/quipu/commit/667ec581fd3303887ed4c3942eac9b0c1f532ce8))
- *(search)* Render lexical evidence for winners after releasing the shared rank lock (#1698)([937a43b](https://github.com/scbrown/quipu/commit/937a43b0defa7171f6800f1141c17ca7af1cc05b))
- *(episode)* Skip resolution work for subjects that already exist and prune the vector scan (#1672)([d18a52a](https://github.com/scbrown/quipu/commit/d18a52a0a9ad472c204532b03006d9449297c7a3))
- *(server)* Profile hybrid searches and reuse cold worker label scans (#1706)([8be9fad](https://github.com/scbrown/quipu/commit/8be9fadd008a358f339785628b008bd8d169388b))
- *(server)* Isolate session verification and maintenance scans from query readers (#1712)([da6f48d](https://github.com/scbrown/quipu/commit/da6f48dd1bd74ecc8662b2d7abcd30024b8330aa))
- *(search)* Score the shared vector copy on several threads and probe ROOT visibility with one cached statement (#1716)([d310fef](https://github.com/scbrown/quipu/commit/d310fef700f06863592a1604058634e05e9fa170))
- *(server)* Release the verifier before a signed read's ledger spend (#1722)([4a91226](https://github.com/scbrown/quipu/commit/4a91226f720c4f27faf146d989220694212cd984))
- *(store)* Reuse SHACL post-state probe statements (#1641)([4dc6945](https://github.com/scbrown/quipu/commit/4dc6945931c670564b9994eee0e4cedf7010cda7))
- *(episode)* Reuse reader vocabulary validation under the writer lock (#1779)([36be889](https://github.com/scbrown/quipu/commit/36be889caa7cec40dd408041b35db396c15501ca))
- *(sparql)* Seek value and graph for object-bound leaves in a one-graph default (#1776)([851eb33](https://github.com/scbrown/quipu/commit/851eb330558d19d03a4b3ccd6ba71996257448c3))
- *(store)* Resolve composed aliases on demand for bounded graph reads (#1782)([531fe5d](https://github.com/scbrown/quipu/commit/531fe5d8d65521b97bb2ab4ecffbaa00f3233a02))
- *(sparql)* Index pinned pages and probe incoming edges by object (#1792)([08b9c16](https://github.com/scbrown/quipu/commit/08b9c16545a2fb31a628c3c0ce792056deca30a6))
- *(sparql)* Seek pinned named graph predicates at the current snapshot (#1836)([220a1e0](https://github.com/scbrown/quipu/commit/220a1e03361f479ca6b340bec291aa2b1e29a070))
- *(sparql)* Bound dictionary lookups during routed graph joins (#1859)([424669b](https://github.com/scbrown/quipu/commit/424669bb816f7124b68e9d7e5bf5a55833896e47))
- *(sparql)* Deduplicate single reference projections by dictionary id (#1860)([8aaf963](https://github.com/scbrown/quipu/commit/8aaf963528dad832091519e6af62063ec419353a))
- *(search)* Share lexical bounds and reuse graph membership plans (#1873)([010b60d](https://github.com/scbrown/quipu/commit/010b60d65a0615c2e0c5807f2ec055651155d106))
- *(resolution)* Read the label delta by transaction, once per generation (#1911)([8c544f9](https://github.com/scbrown/quipu/commit/8c544f99922ba6990eb18b74cc81281ed7b7a27c))
- *(sparql)* Stop a named-graph ASK at its first match (#1926)([8b3859f](https://github.com/scbrown/quipu/commit/8b3859ffa2893636350f0576763cc694c5a688e2))
- *(reasoner)* Key rule-body joins on every bound column (#1915)([4932430](https://github.com/scbrown/quipu/commit/49324308c820b755a8e5a7aa205b03372b712a4f))
- *(sparql)* Order nested-loop patterns by selectivity in groups with a type (#1932)([994e04d](https://github.com/scbrown/quipu/commit/994e04dde76a760a30731dd85354b590dfcfc2c4))
- *(set-cutover)* Read each member once and copy only later claims (#1939)([70bc0f6](https://github.com/scbrown/quipu/commit/70bc0f6d22cc6bfcb049830649ffc0d72c5171c3))
- *(search)* Share one vector ranking across the graphs of a request (#1934)([11eb983](https://github.com/scbrown/quipu/commit/11eb983e8b7d1dc6925ef29382bc6d260cfb1ce6))
- *(sparql)* Choose hash-join columns from the rows, not from hash order (#1938)([3a75958](https://github.com/scbrown/quipu/commit/3a75958eafcda246be6a1c5871f41a8cd06cef45))
- *(query)* Share one replay of the shape history between all readers (#1962)([c5ce1ab](https://github.com/scbrown/quipu/commit/c5ce1ab48805e4f607bf549b8095c4d1201cf717))
- *(search)* Look a name up once for all graphs of a request (#1972)([a32a9c5](https://github.com/scbrown/quipu/commit/a32a9c5d91999a0a336e1c0548e755d4093f2d33))
- *(search)* Share rankings again after a commit during the search (#1974)([0b9c158](https://github.com/scbrown/quipu/commit/0b9c158e858bf29ceef416eabbf937e64c884260))
- *(sparql)* Look up listed subjects in a UNION with GRAPH ?g (#1970)([50102c3](https://github.com/scbrown/quipu/commit/50102c32a2a39fdc9e8b16f4a167e0fc0035dc09))
- *(sparql)* Order nested-loop patterns and test types in batches (#1944)([670091e](https://github.com/scbrown/quipu/commit/670091e40fcedfab0c0d6386f68d0243325c70f7))
- *(set-reverse)* Reverse a graph set in linear time and bounded memory (#1964)([bac2411](https://github.com/scbrown/quipu/commit/bac2411ca7d1970833f97adddbf45899c081ce7a))
- *(sparql)* Look up FILTER IN constants and stop overrunning GROUP BY early (#1978)([c4d522e](https://github.com/scbrown/quipu/commit/c4d522e4fdce3755e89b4a1f18604148dedad4b9))

## [0.19.27] - 2026-12-17

### Fixed

- *(search)* Build the shared vector copy from search shard snapshots (#1674)([5284790](https://github.com/scbrown/quipu/commit/52847905addf41eff1dde783c6ef54d5f8a5f7a1))
- *(search)* Reject positional arrays in strict neighborhood requests (#1664)([d6cf52a](https://github.com/scbrown/quipu/commit/d6cf52a520969ad93d33b01d8ccc4d51878f73fa))

### Miscellaneous

- Release v0.19.27 (#1682)([27d1cb6](https://github.com/scbrown/quipu/commit/27d1cb61136096ccac22961a0970e84023fc3e31))

### Perf

- *(episode)* Split reader preparation into measured sub-phases (#1678)([1191157](https://github.com/scbrown/quipu/commit/1191157b1b6d99780fa7f69a9fffac91967352f0))

### Style

- *(store)* Satisfy clippy in the debug-build gate test (#1677)([ff54fb5](https://github.com/scbrown/quipu/commit/ff54fb5544cf04c8b5365b80aa7ac9cfda849938))

## [0.19.26] - 2026-12-16

### Added

- *(owl)* Compute bounded schema closure with deterministic proofs (#1669)([d5043fd](https://github.com/scbrown/quipu/commit/d5043fd5e901731d8c42fb2dc07e25fa51a98cb5))

### Changed

- *(episode)* Preserve the store-backed evaluation entry point (#1668)([ade77c1](https://github.com/scbrown/quipu/commit/ade77c14122acd08f8eefecc568ba92a90ef8822))





### Testing

- *(writer-scope)* Verify grant replacement, withdrawal and renewal independently (#1666)([a975dd4](https://github.com/scbrown/quipu/commit/a975dd40a4512df73671b9dfc4022b9d6447a28e))
- *(search)* Distinguish outer alias exhaustion and overlapping walk limits (#1670)([d8c89b1](https://github.com/scbrown/quipu/commit/d8c89b16e5bf2a24d3e12274b92c5fa5f88e0967))

### Perf

- *(resolution)* Skip label eviction scans for fresh episode identities (#1673)([d0fe26b](https://github.com/scbrown/quipu/commit/d0fe26bc945e3704f9b26a251f4c3e47c98bacdc))
- *(store)* Prepare shadow receipt buffers before writer reservation (#1665)([2068e95](https://github.com/scbrown/quipu/commit/2068e957c8b29a609c34c6ebb1a1f0a14659b5b7))

## [0.19.25] - 2026-12-16

### Documentation

- *(metrics)* Explain episode phase coverage and latency checks (#1657)([ca745a4](https://github.com/scbrown/quipu/commit/ca745a4c83481faf0825f737b65b8e8696d7f5d1))

### Fixed

- *(test)* Convert SQLite receipt counts with a checked integer conversion (#1653)([c5aa905](https://github.com/scbrown/quipu/commit/c5aa905caa7116ed6196da4d410d6d526ffd0c4b))



### Reverted

- Perf(episode): prepare HTTP shape checks independently of resolution (#1651) (#1655)([91d9c3d](https://github.com/scbrown/quipu/commit/91d9c3dfd9307d652b791b9483bc0387b33c94bc))

### Testing

- *(mini)* Verify persisted provenance and item facts by graph and transaction (#1649)([48a816e](https://github.com/scbrown/quipu/commit/48a816ed376c2fe0d66bad437f929ffe1c15b157))

### Perf

- *(episode)* Prepare HTTP shape checks independently of resolution (#1651)([a8631ee](https://github.com/scbrown/quipu/commit/a8631eea5d539bcab02a6928bf643815a0b21924))

## [0.19.24] - 2026-12-13

### Added

- *(pilot)* Check enroll and retire principals against the scoped registry (#1627)([6e80ff1](https://github.com/scbrown/quipu/commit/6e80ff1cf8dbca61bcc0be7c86e59183803bc1c8))
- *(mini)* Atomic multi-graph writes for standalone (UNBOUND) minis (#1613)([2e3d357](https://github.com/scbrown/quipu/commit/2e3d357ecf310cf1fcc6dd8e39441891f465e5b4))
- *(search-outcome)* Observed query_result entry point for embedded callers (#1614)([7fa6c64](https://github.com/scbrown/quipu/commit/7fa6c64f74343054d33754e1fbf7a02e15ce331d))
- *(search)* Measure /search duration by planned shard count (#1635)([11cc439](https://github.com/scbrown/quipu/commit/11cc439de780d1ca857cd2984970d2eef037403f))
- *(feedback)* Land grouped Desire Path desires as per-host snapshots (#1642)([572b54e](https://github.com/scbrown/quipu/commit/572b54e764d556f1bb2f2c94311061ab509155de))
- *(server)* Log request lengths and response body sizes by request ID (#1639)([b703427](https://github.com/scbrown/quipu/commit/b7034273aa1554b502e1ac07271e4589784c71f9))



### Documentation

- *(shacl)* Plan SHACL 1.2 support from the measured baseline (#1628) (#1637)([f34624b](https://github.com/scbrown/quipu/commit/f34624b13584d6b14d8ab3afb6c6626558ed0acb))

### Fixed

- *(set-admit)* Complete a pre-migration legacy fence before admission digests (#1615)([b39a259](https://github.com/scbrown/quipu/commit/b39a259597bc190eb49b445c7faa3bd70095791f))
- *(shacl)* Preserve prefix scope when routing shape policies (#1623)([ca7366b](https://github.com/scbrown/quipu/commit/ca7366b2a7ab5ffe0206e50288aa712538637303))
- *(client_changeset)* Isolate Unix mini access from portable admission (#1617)([1a99df5](https://github.com/scbrown/quipu/commit/1a99df5036e28c6fc3211307cd3b2fd6fd032bc7))
- *(sparql)* Stabilize path budget build surfaces (#1599)([686f98c](https://github.com/scbrown/quipu/commit/686f98c36267ebe19897aa02eb8125d6b9f9511c))
- *(shacl12)* Compare blank-node reports with their fixture graphs (#1633)([d85d045](https://github.com/scbrown/quipu/commit/d85d0452a0ba07c5d410b098b2ce43456ef5935a))
- *(search)* Match compound type words and give entity labels more weight (#1634)([05df304](https://github.com/scbrown/quipu/commit/05df30436f995357646beddd9b2ec2fb1b6ddae5))

### Miscellaneous

- Merge current main (#1606)([eb2a1b3](https://github.com/scbrown/quipu/commit/eb2a1b3eb3d05645a03b96dc32b5af88980811d9))

### Reverted

- *(server)* Restore HTTP 408 for heavy-read admission timeouts (#1637) (#1640)([2e91bda](https://github.com/scbrown/quipu/commit/2e91bda4fca906c8dbda5a32f0d96eb09190c9a3))

### Testing

- *(shacl)* Compare focus-context outcomes without blank-node labels (#1622)([9862f2c](https://github.com/scbrown/quipu/commit/9862f2c7dc95974ef28c8452b797cff6e7f99fe2))
- *(history)* Verify each page uses the transaction index and respects graph scope (#1620)([c4205e6](https://github.com/scbrown/quipu/commit/c4205e69e2c065d6a2a0e60a9f31ce7155f5a661))
- *(sparql)* Prove search parity and bound text relations (#1598)([da83cd8](https://github.com/scbrown/quipu/commit/da83cd897aa10b37858b7b746622314e7bb94d98))
- *(resolution)* Drop the racy process-wide counter assertion from the outer-transaction test (#1630)([790ab22](https://github.com/scbrown/quipu/commit/790ab22b4bc2429c76861981a4c53b876b559180))

### Perf

- *(search)* Read scoped vector owners from the current index (#1624)([5ff3669](https://github.com/scbrown/quipu/commit/5ff3669a2da1e68b697bcb33e5a3d8bf58a3f4db))
- *(shacl)* Reuse immutable policy splits and write plans (#1604)([156559b](https://github.com/scbrown/quipu/commit/156559b47c0d78f2f87783e7782ddc7773a5c9c1))

### Style

- *(search)* Format the admission replay tests (#1625)([07fa152](https://github.com/scbrown/quipu/commit/07fa15242d27cc09f33551bb0638db6c816007d0))

## [0.19.23] - 2026-12-12





### Fixed

- *(store)* Page sealed graph preparation journals (#1610)([6f9b966](https://github.com/scbrown/quipu/commit/6f9b9665332fcbf91ab4d26448391c2bcda4eb29))
- *(search)* Verify indexed candidates against graph facts (#1607)([1aee775](https://github.com/scbrown/quipu/commit/1aee7752298bf3298e14d5c90cb990ce780f70f5))



### Testing

- *(projections)* Pin the project summary read-cost envelope (#1612)([56178c8](https://github.com/scbrown/quipu/commit/56178c8427f76d017011b9b46592cfc17d4ec264))

## [0.19.22] - 2026-12-11

### Added

- *(projections)* One-snapshot project summary action (#1601)([280b80c](https://github.com/scbrown/quipu/commit/280b80cc662d50c329a18c0e1ce0a4134c5f513d))

### Documentation

- *(skill)* Explain search scope, memory graphs and query shape (#1603)([12c49e3](https://github.com/scbrown/quipu/commit/12c49e305647fe5d6ea6cbd5846db26a43dc70c3))

### Fixed

- *(shacl)* Reconcile write-parity ledger and ratchet with explicit feature refusals (#1593)([b39148a](https://github.com/scbrown/quipu/commit/b39148a20409c94ce0c0b4a507b9694746782a60))
- *(sharing)* Exclude local vector cache state from reconstruction (#1555)([f24febb](https://github.com/scbrown/quipu/commit/f24febb5c1af04038601d7cadd091bc41b87779c))

### Miscellaneous

- Release v0.19.22 (#1608)([afbc93d](https://github.com/scbrown/quipu/commit/afbc93db1d786d14e9407bf190d32200ca888078))

### Testing

- *(shacl)* Verify served-shape episode validation costs (#1605)([08f648b](https://github.com/scbrown/quipu/commit/08f648b922d1306fe72569c56e3e34602f378c96))

## [0.19.21] - 2026-12-10

### Changed

- *(store)* Split transaction reads to satisfy source size gate (#1570)([2865181](https://github.com/scbrown/quipu/commit/286518191f329641f416c5590660f3e4517eab2f))

### Documentation

- *(shacl)* Refresh pinned measurement ledgers (#1592)([6aeaff4](https://github.com/scbrown/quipu/commit/6aeaff40073065f99580e2a6dc1c7545643be95f))

### Fixed

- *(sharing)* Classify mini refresh recovery tables as excluded (#1590)([d23060a](https://github.com/scbrown/quipu/commit/d23060afc6f0ed3558ffd4b8365ec14c545c01f8))
- *(sharing)* Admit the native Camayoc jobs name profile (#1594)([a0633f7](https://github.com/scbrown/quipu/commit/a0633f7b653d0e0a1a95471b209f70880ca1c022))

## [0.19.20] - 2026-12-10

### Fixed

- *(shacl)* Honor evidence retention in the subclass-target engine (#1566)([8a9586f](https://github.com/scbrown/quipu/commit/8a9586f96b4c815e5c13e9f4310772ac0449e235))

### Miscellaneous

- Release v0.19.20 (#1586)([662248a](https://github.com/scbrown/quipu/commit/662248a13b4569f6c0a8b769a8258ff73608f5aa))

### Perf

- *(store)* Write episode fact claims in one multi-row insert per pass (#1569)([0bc85f1](https://github.com/scbrown/quipu/commit/0bc85f150ba8442977167c49eaca43d17a2f2aed))
- *(sparql)* Decline seeded filters before graph affordability counts (#1552)([64512a9](https://github.com/scbrown/quipu/commit/64512a9bb61e8b90054f9efee703add15e7fec39))

## [0.19.19] - 2026-12-09





### Perf

- *(embedding)* Seek distinct values when building entity text (#1563)([ffb53aa](https://github.com/scbrown/quipu/commit/ffb53aaf1425d721fa195f83c1ab6c24e6bf4fdb))

## [0.19.18] - 2026-12-09

### Added

- *(mini)* Fork active state only; history reads go home or refuse clearly (#1578)([2d472b5](https://github.com/scbrown/quipu/commit/2d472b5eb514253d619f52fab24ac52c8485aeea))
- *(mini)* Copy writable members only; reference members read through home; drop a duplicate index (#1580)([9d86139](https://github.com/scbrown/quipu/commit/9d86139c0f748688245c52312683a5a86a599736))



### Fixed

- *(share)* Sanction standard SHACL meta-classes in pack content; unknown classes still quarantine (#1560)([8c04931](https://github.com/scbrown/quipu/commit/8c049319b554c4f6fa9700a5f2306f97cbcc2dbb))
- *(deps)* Pin rudof crates to 0.3.42 on crates.io and guard packaging in CI (#1562)([4ef369c](https://github.com/scbrown/quipu/commit/4ef369cbda320102c6a6caf0b9a95ba6fb3dd667))
- *(mini)* Keep the wrapped cause on rollback, place cross-member duplicate rows, and cut fork cost (#1573)([82b30b7](https://github.com/scbrown/quipu/commit/82b30b73802dda508639ded9f435b9f2ec878dfe))
- *(shacl)* Load post-state context per focus node from the shapes that apply to it (#1577)([2e1f817](https://github.com/scbrown/quipu/commit/2e1f8176607f8a86c6bf181fba8b88b6e3ba5ab4))

### Miscellaneous

- Release v0.19.16 (#1575)([82d0934](https://github.com/scbrown/quipu/commit/82d0934df916d54dd859cc6e6b4fcf81b27fb727))
- Release v0.19.17 (#1582)([f2a5423](https://github.com/scbrown/quipu/commit/f2a542364c3a7daa342ea928690b7df065b46975))

### Reverted

- *(shacl)* Undo bounded post-state focus context (#1561), slower in production (#1568)([1160a74](https://github.com/scbrown/quipu/commit/1160a748167281574b29adba70748003e72b05a4))

### Perf

- *(episode)* Group term, embedding and deferred-apply commits into savepoints (#1559)([d2741fb](https://github.com/scbrown/quipu/commit/d2741fbf67e063a89fd9c29368d5f5957a50cacb))
- *(shacl)* Keep post-state focus context bounded under sh:node reuse (#1561)([e27b309](https://github.com/scbrown/quipu/commit/e27b309e07cf0a6eb9fb2d91069e01f52fc27f2c))
- *(episode)* Refresh keyword documents in one commit and patch the label snapshot in place (#1565)([1d7edf7](https://github.com/scbrown/quipu/commit/1d7edf748c64fccaabe4edbced67a7cbe204d50f))
- *(freeze)* Build packs in their target term space and delete by set; production freeze in ~26 min (#1567)([f433ebc](https://github.com/scbrown/quipu/commit/f433ebce1d1d80a0ea1b2fa4581d4653def72afa))

## [0.19.15] - 2026-12-08

### Added

- *(storage)* Admit complete offline graph sets (#1510)([70b5daf](https://github.com/scbrown/quipu/commit/70b5dafe99bb66e485456b01eb9df61f9e927609))
- *(attest)* Support per-request gateway grants (#1514)([22719fc](https://github.com/scbrown/quipu/commit/22719fce054e7a0273e86048a4cfe16581247fdc))
- *(conformance)* Measure SHACL 1.2 validation paths (#1516)([3311d92](https://github.com/scbrown/quipu/commit/3311d92a3cbd4af4adb55f298e511cf0fa9d834e))
- *(store)* Reconcile retained graph sets during offline reverse (#1511)([bfcfc02](https://github.com/scbrown/quipu/commit/bfcfc02a663aa9807b85d884cc9d9065c566eb55))
- *(conformance)* Compare SHACL reports and execute node expressions (#1518)([5196d56](https://github.com/scbrown/quipu/commit/5196d56974f2164d5cd1581452f0b5aaa2a0b2cc))
- *(metrics)* Expose episode writer phase durations (#1525)([43051f5](https://github.com/scbrown/quipu/commit/43051f503d9a8a9005327a1ab4970d5471f60067))
- *(store)* Offline set cutover with atomic catalog publication (#1512)([f08ce03](https://github.com/scbrown/quipu/commit/f08ce037416891255641fae060c7a912b6235b35))
- *(search)* Expose bounded request phase histograms (#1528)([5805f07](https://github.com/scbrown/quipu/commit/5805f07ae3d15067bc6498f769effe145cc599da))
- *(deck)* Expose native receipt signature re-verification (#1535)([d7e62b8](https://github.com/scbrown/quipu/commit/d7e62b825b1d4a1ca8c1e2f9f0746570c057dda8))
- *(search)* Field selection and complete/truncated results for lexical search (#1533)([fd27e98](https://github.com/scbrown/quipu/commit/fd27e981866d5bfe07b804319f0db24e871bd823))
- *(mini)* Make base row budgets configurable (#1531)([119f73d](https://github.com/scbrown/quipu/commit/119f73d71e38bc87dd54170434a83ea6a70ba8e8))
- *(pilot)* Prepare declared empty graph-set members explicitly (#1537)([0565f1a](https://github.com/scbrown/quipu/commit/0565f1a6d17102c0e8eaf93e24e81625aa951874))
- *(mini)* Owner-scoped registration listing and recovery leases (#1542)([01a2c36](https://github.com/scbrown/quipu/commit/01a2c3695023f838bbcbad047b2a610fc24b9ba6))

### CI/CD

- *(release)* Fast required checks for release PRs; heavy builds on main, nightly and tag (#1541)([024899a](https://github.com/scbrown/quipu/commit/024899af79d3ffaab226e6adb38aa5aefab01cec))

### Fixed

- *(mini)* Refuse shape pin drift before merge planning (#1515)([fc0b4db](https://github.com/scbrown/quipu/commit/fc0b4db4020863669b88474dc841f686b833249f))
- *(shacl)* Pin rudof 0.3.40 and qualify validation compatibility (#1517)([e940d20](https://github.com/scbrown/quipu/commit/e940d208d1455e78bbac163fe03f07f63fa7128b))
- *(metrics)* Reclaim idle caller slots and identify overflow (#1519)([c51969c](https://github.com/scbrown/quipu/commit/c51969c80ddc30f262b5afbc25af8a56b626a7a5))
- *(wasm)* Avoid duplicating snapshot images in linear memory (#1522)([b26e04c](https://github.com/scbrown/quipu/commit/b26e04c56c8cc6fd6c1385c502797e60dbfc5918))
- *(shacl)* Refuse unsupported incremental graph dependencies (#1524)([725e863](https://github.com/scbrown/quipu/commit/725e8639efa6cec58791265b48b618b7f9fc4561))
- *(mini)* Reject live carried-shape drift during admission (#1526)([0972d8b](https://github.com/scbrown/quipu/commit/0972d8bb638084e1ae5ade275ad5b385428a89b3))
- *(ci)* Keep SHACL suite outside the Rust cache (#1527)([ace2a0e](https://github.com/scbrown/quipu/commit/ace2a0eae8cffdbb91ba6ea9d943227ed8e5ab4f))

### Miscellaneous

- Release v0.19.14 (#1545)([b301ba6](https://github.com/scbrown/quipu/commit/b301ba6f9abc7ff2a82b7bda29413e4c0089d0fe))

### Testing

- *(shacl)* Ratchet strict SHACL 1.2 suite passes in CI (#1523)([51c3846](https://github.com/scbrown/quipu/commit/51c38468092ee6695a218022f4c775e0d0728bc9))
- *(episode)* Profile writer phases with reused GitHub subjects (#1536)([67201d6](https://github.com/scbrown/quipu/commit/67201d6921e3bad2c4a0335fb626f956d333cf88))
- *(episode)* Measure complete GitHub delivery batches (#1538)([ad598e4](https://github.com/scbrown/quipu/commit/ad598e44b48d8e6aaba2c47b20333ccc63eae561))

### Perf

- *(resolution)* Accelerate short ASCII label matching (#1521)([bfe1770](https://github.com/scbrown/quipu/commit/bfe1770401b5a3c08023c107b9c85e660c7e19af))
- *(census)* Share native input without copying under writer guard (#1506)([d4fb772](https://github.com/scbrown/quipu/commit/d4fb772f631a5132b5716cc96d509469ede6b456))
- *(search)* Stream lexical rank before candidate hydration (#1539)([cf69b3f](https://github.com/scbrown/quipu/commit/cf69b3fa254d60202ae4982ff98ffe4151a7e76c))
- *(episode)* Avoid broad history scans and bound SHACL repair reads (#1540)([73e6ee1](https://github.com/scbrown/quipu/commit/73e6ee12bd3a159843bd07ec133e3b2bf547a340))
- *(search)* Score only graph members' vectors in scoped semantic search (#1548)([3c6c126](https://github.com/scbrown/quipu/commit/3c6c1260022540ccff52973f284e9729d4eb6cd3))
- *(episode)* Reuse the label cache in read snapshots and look up run descriptions by transaction (#1549)([0bacd81](https://github.com/scbrown/quipu/commit/0bacd811e42414291d34126e0ac72fd003d05fb9))
- *(search)* Probe graph membership per candidate and bound the broad keyword ranking tail (#1547)([c64992c](https://github.com/scbrown/quipu/commit/c64992caeaca95b5fa609a25e8db021c9786f430))
- *(search)* Opt-in compact current-vector mirror for semantic scans (default off) (#1551)([396da18](https://github.com/scbrown/quipu/commit/396da18984df5e7ae2fa3ef505d6b464a6a33ede))
- *(sparql)* Count each graph at most once per query for filter affordability (#1553)([b0bc191](https://github.com/scbrown/quipu/commit/b0bc1915a7e7eaabdfc82251f06a632a6688bb24))
- *(search)* Skip member reads for scopes that own most vectors (#1556)([1e5a720](https://github.com/scbrown/quipu/commit/1e5a7203a48cc7ae57a9e21a6d9f9909013b29e3))

### Wip

- *(task)* Preserve source progress (#1544)([9b08707](https://github.com/scbrown/quipu/commit/9b08707e59b5092d6c5104a5a2542a5ca790bdd6))

## [0.19.13] - 2026-12-04

Version 0.19.12 was merged at `5e8f5a6e` but never tagged or published;
its changes are included in this release.

### Added

- *(feed)* Member-scoped migration boundaries for change cursors (#1460)([1f24a82](https://github.com/scbrown/quipu/commit/1f24a8291f42a4b890704b53bc2ff211715d7cf4))
- *(pilot)* Prepare graph sets offline with recoverable intents (#1456)([8610797](https://github.com/scbrown/quipu/commit/8610797aa33c71223c8e59ec84deb2801f2cb4b7))
- *(store)* Require complete graph-set retirement proofs (#1462)([36f95c7](https://github.com/scbrown/quipu/commit/36f95c72ee1c071f8f48d7ac4e7aed62e6c156cd))
- *(search)* Search graph shards concurrently with partial coverage (#1468)([a9eeb75](https://github.com/scbrown/quipu/commit/a9eeb754a33ba50b23c0e2fdb4505c0305401df6))
- *(store)* Allocate writable graph stores in home term spaces (#1474)([47db75f](https://github.com/scbrown/quipu/commit/47db75ff88286a0d09bd44b38c3225bf1a2f96a9))
- *(store)* Mount graph stores as read-only home shards (#1476)([0f8ff8e](https://github.com/scbrown/quipu/commit/0f8ff8e47db2881fcdf33fe87f253112e619f431))
- *(mini)* Preview merges and apply portable decisions (#1488)([9f23f1b](https://github.com/scbrown/quipu/commit/9f23f1bc0e24ba65b4ea8973a06af941e543c511))
- *(census)* Capture bounded native writer provenance (#1501)([2d910e7](https://github.com/scbrown/quipu/commit/2d910e7c1680e55112d871a02d84f19c2bc937ea))
- *(query)* Add opt-in strict RDF term responses (#1502)([3f41e58](https://github.com/scbrown/quipu/commit/3f41e589b977d59b0d1dfe769a7a84dc1d4b043b))
- *(census)* Add bounded durable native receipt ledger (#1504)([d88a6ac](https://github.com/scbrown/quipu/commit/d88a6acfa5b925018bfa139623883cb4355362b7))

### CI/CD

- *(windows)* Build and smoke native release archives (#1463)([823f6fc](https://github.com/scbrown/quipu/commit/823f6fc0dd57fb88bffeb034c24d986c0e6c26c2))

### Documentation

- *(merge)* Define empty share application receipts (#1493)([0a44a5f](https://github.com/scbrown/quipu/commit/0a44a5f851e7b32ec2fa82afd5590272b082f863))

### Fixed

- *(mini)* Bind and verify carried transaction declarations at merge (#1459)([36fe93c](https://github.com/scbrown/quipu/commit/36fe93ce401d2222119f9f5ed4b245e3b0d6710b))
- *(query)* Preserve established prefix bindings across shape loads (#1464)([f4e12ae](https://github.com/scbrown/quipu/commit/f4e12aec33b251c240eab96c8959eb8b2827c046))
- *(search)* Prefer hybrid for automatic text queries (#1466)([71c43c6](https://github.com/scbrown/quipu/commit/71c43c6fa038c293ac4994b13fc4e669967b13c1))
- *(server)* Preserve read-only commons attachment boundaries (#1472)([60bd215](https://github.com/scbrown/quipu/commit/60bd215583ba96b2231c70d67570662072b33d3d))
- *(search)* Preserve answers when graph shards exceed deadlines (#1475)([9026bd0](https://github.com/scbrown/quipu/commit/9026bd0d131614ca821ba6cdde58b0f7c8c85230))
- *(search)* Preserve single-graph candidate depth during fan-out (#1478)([18da97d](https://github.com/scbrown/quipu/commit/18da97dcb775b034509665979d2999b06905b0ad))
- *(server)* Synchronize pooled readers across freeze and thaw (#1481)([a25f66e](https://github.com/scbrown/quipu/commit/a25f66e6b25749efd44afff52265435b3b2fdb6b))
- *(attestation)* Prune expired nonces in bounded periodic batches (#1480)([bed4106](https://github.com/scbrown/quipu/commit/bed4106efb4961d9afa2619a1b03b3fb1fe7b84b))
- *(embedding)* Include type and one-hop location labels (#1483)([5a09f8c](https://github.com/scbrown/quipu/commit/5a09f8ce31fb42dd8b7a45baaabdfd8422a88d68))
- *(embedding)* Bound text reads across provenance fanout (#1486)([5cd3c4e](https://github.com/scbrown/quipu/commit/5cd3c4e489ad13df423b634e9748acc894c1f2e2))
- *(query)* Observe composed reads and preserve error status (#1491)([c063f21](https://github.com/scbrown/quipu/commit/c063f21672a99c0ff4cfe21bc703c74bf358bd51))
- *(search)* Share label-first entity text across indexes (#1495)([cc1416e](https://github.com/scbrown/quipu/commit/cc1416ebbb354aa12bc69394941dd894324de53c))
- *(search)* Make entity keyword activation atomic and explicit (#1498)([0e45fb5](https://github.com/scbrown/quipu/commit/0e45fb55ed1b387c2cbd22e041f6c9a4b7806019))
- *(replication)* Isolate stream polling from query readers (#1499)([764ae8c](https://github.com/scbrown/quipu/commit/764ae8c80400ba7eb4cfac77341382a7cbcc537c))
- *(store)* Report owner retirement evidence in reverse receipts (#1500)([671c7f5](https://github.com/scbrown/quipu/commit/671c7f541263292edfb378e11712c4d6ef1eb2cf))

### Miscellaneous

- Release v0.19.12 (#1477)([5e8f5a6](https://github.com/scbrown/quipu/commit/5e8f5a6e00fa071895710ef66c39528c277c7155))

### Testing

- *(mini)* Prove private main-store orchestrator conformance (#1473)([0ba210d](https://github.com/scbrown/quipu/commit/0ba210d76e5b2fec62c3e3fd8df876a51803fd4f))
- *(replication)* Make writer contention test deterministic (#1494)([f66e8a8](https://github.com/scbrown/quipu/commit/f66e8a837f39028f7c1fc8e4236b7c75f21a5afa))
- *(census)* Retain failed qualification and design input copy reduction (#1505)([09b9efc](https://github.com/scbrown/quipu/commit/09b9efcfa260543be285e956dee619eb82627623))

### Perf

- *(search)* Use live indexes for graph membership (#1469)([0029e3f](https://github.com/scbrown/quipu/commit/0029e3f85b850d30007e6b2bca75824d636cb7ad))
- *(query)* Memoize stable prefix bindings instead of replaying shape history per response (#1471)([0cbca51](https://github.com/scbrown/quipu/commit/0cbca514900177432f8d00abb34ae6b781bb7867))
- *(search)* Avoid repeated FTS scans and expose shard timings (#1503)([e0447e0](https://github.com/scbrown/quipu/commit/e0447e016f47aee077c861ecaa7167b5e503d5ed))

## [0.19.11] - 2026-12-03

### Added

- *(metrics)* Attribute query outcomes and worker interrupts to declared agents (#1448)([c184343](https://github.com/scbrown/quipu/commit/c184343cff949847958e836bbb12c90bfe201974))
- *(search)* Support substring contracts over routed graph sets (#1442)([2c96433](https://github.com/scbrown/quipu/commit/2c964331c5d2ec7335fa1b3a76c70ef257c01fc4))
- *(history)* Qualify routed transactions and owner pins (#1446)([32afb92](https://github.com/scbrown/quipu/commit/32afb922bc566da6823bc4072845076d75f5b306))
- *(server)* Require store credentials for opt-in private reads (#1453)([a05aa21](https://github.com/scbrown/quipu/commit/a05aa21fc023a27f7351b9ee8f250a152b158906))

### Fixed

- *(server)* Composed reads bound owner files and authenticate the bearer (#1440)([31e5631](https://github.com/scbrown/quipu/commit/31e5631dd418260461121626ff42ca8032df078e))
- *(sparql)* Resolve routed-only object IRIs in composed reads (#1444)([b198efa](https://github.com/scbrown/quipu/commit/b198efa81ba78b0fbecabad755bd7d75433ffbe4))
- *(episode)* Resolve SHACL context in the destination graph (#1445)([75b660b](https://github.com/scbrown/quipu/commit/75b660be0aa9c415de51e89ead6aacf9bbf2e5fd))
- *(proposal)* Score schema risk from introduced impacts (#1447)([e29b529](https://github.com/scbrown/quipu/commit/e29b5299aedda89d7d5e372beca64704b6c2f8d4))
- *(composed)* Read ROOT at its last committed cut during a long ROOT publish (#1452)([3a4717b](https://github.com/scbrown/quipu/commit/3a4717b47e68522e03b99540c283001b645e0958))
- *(mini)* Expose bounded typed input refusal details (#1455)([a857c9f](https://github.com/scbrown/quipu/commit/a857c9fdfdf1845efc6bff8f4bb663882f2a4279))

## [0.19.10] - 2026-12-02

### Added

- *(server)* Compose central queries across routed graph sets (#1437)([dbeca72](https://github.com/scbrown/quipu/commit/dbeca728e7eb91876e337d6ee90a4e9e80855743))
- *(mini)* Add owner-bound lifecycle CLI (#1426)([c29534c](https://github.com/scbrown/quipu/commit/c29534cf1bc441481de750db354f20402ed802e1))
- *(mini)* Open recorded identity for local proposals (#1438)([d7717bc](https://github.com/scbrown/quipu/commit/d7717bc6971ecf95923bf11346f17400afe41ae3))



### Fixed

- *(governance)* Admit quiet-time hold operating points (#1436)([e95db3b](https://github.com/scbrown/quipu/commit/e95db3bf2c00423703621f41bad575b83ad3b91b))
- *(pilot)* Owner reads authenticate against their own read registry (#1434)([91f4a29](https://github.com/scbrown/quipu/commit/91f4a2950ac9762e1bf454d0756c4a6b76224a87))
- *(pilot)* An expired writer grant never refuses startup (#1435)([ef61c45](https://github.com/scbrown/quipu/commit/ef61c45feee7e1edb48647c19d95250cbfeebfff))

## [0.19.9] - 2026-12-02

### Added

- *(store)* Shapes load through the graph-set owner; a fenced file refuses registry writes (#1359)([24cf6bd](https://github.com/scbrown/quipu/commit/24cf6bd73dd6ed4a9dcf0b985de410d0a9048cf7))
- *(owner)* Let the pilot writer grant share the scoped-writer slot (#1408)([7afeb97](https://github.com/scbrown/quipu/commit/7afeb9764c3baa6c5d8b58ad5770c64f5849b66d))
- *(replica)* Add bounded native logical artifact receiver (#1421)([b57ee70](https://github.com/scbrown/quipu/commit/b57ee702d219a53d07feb69b12a84e1fb6100019))
- *(mini)* Atomic multi-graph MiniQuipu local write (#1414)([451f5e8](https://github.com/scbrown/quipu/commit/451f5e8fe7bfde03d79020bb232696f41c28c230))
- *(replication)* Emit bounded signed logical artifacts (#1422)([2e9b8a1](https://github.com/scbrown/quipu/commit/2e9b8a11430db0ef1d4b795264d067df9648698f))
- *(mini)* Add typed refusals, receipt reads and confined creation (#1423)([8b4660d](https://github.com/scbrown/quipu/commit/8b4660d0703da7366e6240d8943d17e91d2f3345))
- *(pilot)* Initialize read policies through native grant checks (#1429)([6d4fb7a](https://github.com/scbrown/quipu/commit/6d4fb7abb41fcd7334f80f718f91b08dcc8bda59))
- *(server)* Durable write IDs for routed /update (.5 H3) (#1380)([77cdb68](https://github.com/scbrown/quipu/commit/77cdb683c817d7217f12555d304edc6cc1634afb))
- *(search)* Configurable default graph list; hybrid and named-graph search on by default (#1431)([aee597d](https://github.com/scbrown/quipu/commit/aee597d0d8be7697267413cebbb23fb55e9d79bb))



### Fixed

- Ingest pilot: an expired startup writer grant no longer refuses startup. It is skipped uninstalled, so pilot writes are refused until a renewed enrollment packet is installed at a later start, and `quipu_pilot_writer_grant_{valid_until_seconds,expired,installed}` report it. Every other enrollment check still refuses. Before this, any restart after the grant lapsed crash-looped the server (aegis-4qv).
- *(shacl)* Enforce alternative cardinality across later writes (#1390)([ca58a88](https://github.com/scbrown/quipu/commit/ca58a88b50d9f7fb182ca3d7490a78cb9373114f))
- *(ci)* Exercise native pendant competency refusals (#1420)([7a210d2](https://github.com/scbrown/quipu/commit/7a210d215a22d11059c0371e602c17e1f2c11c43))
- *(pilot)* Hold enrolled owner scope for startup grants (#1424)([083aa3a](https://github.com/scbrown/quipu/commit/083aa3aa78f7621e134abb28a0a66ed1aeb0cdfe))
- *(pilot)* Stream file receipt hashes with bounded memory (#1428)([2cb1b91](https://github.com/scbrown/quipu/commit/2cb1b91a0794b7b31e56eee5a7fe4f1f50f0ee3b))
- *(search)* Stop the identifier gate refusing held knowledge (#1430)([f0be70b](https://github.com/scbrown/quipu/commit/f0be70b6c4855a1125a0ba0fd6189a3f21b82035))
- *(pilot)* Admit the group-readable scoped-writer registry and name refusals (#1432)([871007b](https://github.com/scbrown/quipu/commit/871007bd4f5c469a1da3151c44526ef9c8d71d56))



### Testing

- *(auth)* Recursively census router modules (#1393)([bed3a30](https://github.com/scbrown/quipu/commit/bed3a30c3a40a34aa7456484e9e261a7366c3e87))

## [0.19.8] - 2026-11-30

### Added

- *(resolution)* Count label-index lookups, warms and cache clears (#1377)([ed8ed4f](https://github.com/scbrown/quipu/commit/ed8ed4fc2e38b80c18dcd1b16132d25910cfab81))
- *(census)* Verify signed shadow evidence with native receipts and reads (#1409)([78eeb47](https://github.com/scbrown/quipu/commit/78eeb472c0e1e4382acffc495f492cb42648fb81))
- *(mini)* Public read-only identity-checked MiniQuipu open (#1415)([cce163d](https://github.com/scbrown/quipu/commit/cce163d5bf30f13666254bf513aa6036401df948))
- *(server)* Validate candidate configuration before startup (#1417)([6f3d480](https://github.com/scbrown/quipu/commit/6f3d480c0282c6348925e764e37a7a91df65d0e5))



### Fixed

- *(vectors)* Refuse temporal search beyond retained history (#1403)([24ab51b](https://github.com/scbrown/quipu/commit/24ab51b0552c405f1a65e46894bebc6cc14ce7fe))
- *(server)* Admit stats before pooled reader checkout (#1410)([ba2905b](https://github.com/scbrown/quipu/commit/ba2905bd4cfe247b548a229dacaeba0eb481ff33))
- *(client)* Bind grant issuance to current signer registry (#1416)([c704580](https://github.com/scbrown/quipu/commit/c70458075556241a0e7ebf51be540ef752d0e399))
- *(pendant)* Reject empty repository competency answers (#1419)([94ed1e3](https://github.com/scbrown/quipu/commit/94ed1e38224618b757ebaa5bf95a62494520922b))



### Reverted

- *(filter)* Undo #1391 read-model affordability COUNT change (#1406)([87f71f4](https://github.com/scbrown/quipu/commit/87f71f40204335eea5f911fbcee2e3703c1031a8))

### Testing

- *(store)* Wait for transient fixture latch contention (#1407)([532324f](https://github.com/scbrown/quipu/commit/532324fa80ba3fced4fe698be7ff3071eace36b5))

## [0.19.7] - 2026-11-29

### Added

- *(owner)* Admit scoped writers on durable owner knots (#1392)([fc47c02](https://github.com/scbrown/quipu/commit/fc47c02dea1b0b19fcc796c67f993e22122ef2f3))
- *(store)* Retire mini-Quipu with writer fencing and receipt verification (#1382)([bb92777](https://github.com/scbrown/quipu/commit/bb92777f73e5f5eccdc27f21d3925377218a4d3e))
- *(server)* Routed /update records store time and logs its observation (.5 H2a) (#1373)([2f256a0](https://github.com/scbrown/quipu/commit/2f256a060324a3d35f9d750b35cb6b0e7ff13d3f))
- *(owner)* Owner-enrolled pilot writer grant for the scoped producer (#1396)([6487941](https://github.com/scbrown/quipu/commit/648794182d574077d996571ceb75335bea793505))
- *(server)* Routed /update receipt carries a composition cut (.5 H2b) (#1374)([6c3c45d](https://github.com/scbrown/quipu/commit/6c3c45d06bc07cb8e3bf7e6d044d12dd2163ec08))
- *(server)* Authorized graph-set reads at /graph-sets/query, default off (#1375)([aaa859f](https://github.com/scbrown/quipu/commit/aaa859fc416e6cb23fba19428aaa930eb725603b))
- *(attest)* Admit one-shot gateway proposals under native scope (#1398)([1500ab9](https://github.com/scbrown/quipu/commit/1500ab9e8a104d28a3db522c2f453430844787ad))
- *(wasm)* Retain replica snapshots with checked reopen (#1397)([31ad37a](https://github.com/scbrown/quipu/commit/31ad37a601f3f673b8f2c200cff951df08629f7f))
- *(ci)* Change classes decide PR and merge-queue jobs ( Phase 2) (#1399)([3708798](https://github.com/scbrown/quipu/commit/370879831e95df8f4bfbff54c504f78f2f06f4dc))



### Documentation

- Point the stack table at the intigraph organization (#1384)([b427d3d](https://github.com/scbrown/quipu/commit/b427d3df36d0e46007411c263fb51f19c9067426))

### Fixed

- *(shacl)* Bound post-state focus context to the predicates the shapes read (#1385)([f36f4ae](https://github.com/scbrown/quipu/commit/f36f4aea3f9e2cd5ff0f4a9cfc546ea988f723fe))
- *(replicate)* Answer freshness challenges while a hinted commit holds the writer (#1369)([ae31e91](https://github.com/scbrown/quipu/commit/ae31e916da0f52a697d679525c9ea176f90ee4df))
- *(metrics)* Attribute terminal outcomes to callers (#1388)([01ae4db](https://github.com/scbrown/quipu/commit/01ae4db33b5cc597c54c35cc32ed035bf0b88715))
- *(merge)* Hold a one-side addition that exceeds sh:maxCount (R4) (#1356)([1baceb6](https://github.com/scbrown/quipu/commit/1baceb6a4aca8b9532a9328be14437dce8d0012a))
- *(server)* Correlate bounded knot refusal reason codes (#1402)([e674834](https://github.com/scbrown/quipu/commit/e6748342996344bad081a6af5ba36ddc01403f07))
- *(server)* Preserve uniform graph-set scope denials (#1400)([072d588](https://github.com/scbrown/quipu/commit/072d5880887a69e7a6b62cd08d47da96361e2b28))
- *(store)* Scope mini-Quipu decisions per member (#1389)([adb1ddd](https://github.com/scbrown/quipu/commit/adb1ddd8217978323c31949e253eda9cc3659d06))



### Testing

- Qualify external owner promotion on an enrolled pilot (#1394)([b698c8a](https://github.com/scbrown/quipu/commit/b698c8acc00bd6f5c2c9ed897bf4f4508155d032))
- *(store)* Guard participant PREPARE against member SHACL violations (#1386)([7c7fe0b](https://github.com/scbrown/quipu/commit/7c7fe0bae4068b81b187b2d7972ffe013601a178))

### Perf

- *(filter)* Run the read-model affordability COUNT once, not per row (#1391)([f5768bc](https://github.com/scbrown/quipu/commit/f5768bc9e4f5279e4fba5619341477257312357a))

## [0.19.6] - 2026-11-27

### Added

- Graph-set catalog, router, enrolled open, default-off [quipu.graph_sets] and two-file gate (#1310)([d3c1ebe](https://github.com/scbrown/quipu/commit/d3c1ebe29736ee80b154efc0e90cb1bdde17c1da))
- *(provenance)* Cap declared header values at the contract and persist the attested session (#1319)([bc4232d](https://github.com/scbrown/quipu/commit/bc4232d8e95fa41d801d440fb4ba4a777bdf2e9c))
- *(server)* Enabled [quipu.graph_sets] opens every owner through S1 (#1311)([25df71a](https://github.com/scbrown/quipu/commit/25df71acb293327bc3e825ce5bb0fdbec2322225))
- *(provenance)* Read-side provenance object on /transactions and /entity_history (#1321)([64aa294](https://github.com/scbrown/quipu/commit/64aa294a3ee5e7a429d961a331dab859c43c6a97))
- *(share)* Scrub host and session from outward shares (#1328)([fe32bc9](https://github.com/scbrown/quipu/commit/fe32bc9d22469665268da812f414f122316a1908))
- *(store)* Mini-Quipu M1 fork registry entry, refusals X1-X5 (#1315)([0683b84](https://github.com/scbrown/quipu/commit/0683b84c5c468f03d86aea04dec0cabfbd78dddd))
- *(provenance)* Redact host and session for readers without the grant (#1323)([a39911e](https://github.com/scbrown/quipu/commit/a39911eec3a15780ceb654f1e612f56bc8782490))
- *(merge)* Carry write provenance through merge_core (#1326)([92ebdd6](https://github.com/scbrown/quipu/commit/92ebdd68ea4c479ba09e35e98ac444a44f16997e))
- *(store)* Owner enrollment library API over the S3 witness (#1332)([aaa012a](https://github.com/scbrown/quipu/commit/aaa012abef75b1ec8766ba70a55571a774e559e3))
- *(pilot)* Quipu pilot operator CLI (fence, slice export/import, cutover, catalog) (#1331)([798c2c5](https://github.com/scbrown/quipu/commit/798c2c5ea35530e1883bc907a960e5d111c4006e))
- *(server)* Bounded /embed_refresh re-embeds stale existing vectors (#1329)([efbab8f](https://github.com/scbrown/quipu/commit/efbab8fa771be62cd89d485b67845bfd147c7b25))
- *(store)* Phase 2 composed reader over read-only ATTACH (#1336)([a30de80](https://github.com/scbrown/quipu/commit/a30de80348d0ce1575aa910cbd04a066202e99ef))
- *(pilot)* Quipu pilot enroll wraps enroll_pilot_owner (#1335)([34635b3](https://github.com/scbrown/quipu/commit/34635b37dbde67155a814c0da315e5b6d6910502))
- *(server)* Shed busy reads early with 429 + Retry-After and a background priority class (#1260)([9460ce5](https://github.com/scbrown/quipu/commit/9460ce5265a5da55e69c392bc118c6adf3c8d684))
- *(ci)* Declared change-class map, classifier, aggregate gate and lane helper (#1340)([5f4e5e8](https://github.com/scbrown/quipu/commit/5f4e5e8a975ecef9fd85443ef5efa111216339e9))
- *(store)* Participant commit across graph-set files (.5 Phase 3) (#1341)([6ac2409](https://github.com/scbrown/quipu/commit/6ac2409ae2a742dea81401fecde434b1ee3616b3))
- *(pilot)* Fenced reverse reconciliation API + quipu pilot reverse (#1338)([43690c0](https://github.com/scbrown/quipu/commit/43690c093de566dac5ae485786dd8cdd77640dae))
- *(store)* SIGKILL crash rows and bounded cross-graph type dependencies (.5 Phase 3 S2) (#1342)([9909403](https://github.com/scbrown/quipu/commit/9909403002c72ea9c7b8c7bb25c9b1f40296aaad))
- *(store)* Composed-reader publication cut for participant batches (.5 Phase 3 S3) (#1343)([76ee2e9](https://github.com/scbrown/quipu/commit/76ee2e93a9fe1b4fbeae73928cf8cdaa785a4bf5))
- *(store)* Mini-Quipu M2 materialize and local writes, refusals X6, X8 (#1316)([87d8a43](https://github.com/scbrown/quipu/commit/87d8a4396186b9ae23a61e333a022aea1bf485b5))
- *(replicate)* Time each freshness challenge by stage (#1345)([261dd34](https://github.com/scbrown/quipu/commit/261dd343c929d8727edbc60d8ee4aff611945bdc))
- *(metrics)* Bounded declared-operation /query counter for push-read attribution (#1347)([407079c](https://github.com/scbrown/quipu/commit/407079cd7cb75d230e089368b2ad47862655baab))
- *(shapes)* Classify accepted fluents-v1 as load, propose v2 tightenings (#1352)([5573b6c](https://github.com/scbrown/quipu/commit/5573b6c819630ad06cbd679959ca942b75e62c71))
- *(pilot)* Import-slice --into G retargets a ROOT slice into the fenced routed graph (#1346)([dfd9efc](https://github.com/scbrown/quipu/commit/dfd9efcc4532bfdd4cb78fb8d1c8e1f09bf881c5))
- *(pilot)* Mount routed reads at /owner/query from production startup (#1348)([78a9d47](https://github.com/scbrown/quipu/commit/78a9d470f96f031c753d314c704a432940932b14))
- *(store)* Dependency pins and inverse invalidation for participant batches (.5 Phase 3 S4) (#1350)([108bfc5](https://github.com/scbrown/quipu/commit/108bfc5dabe9a9a70f93d446868c0346883a6fde))
- *(store)* Mini-Quipu M3 merge back as fork promote through merge_core (#1318)([5adcbf6](https://github.com/scbrown/quipu/commit/5adcbf6be1222cce58dd965160ab98a315f46947))
- *(store)* SHACL-derived type dependencies for participant batches (.5 Phase 3 slice B) (#1358)([a72d9ff](https://github.com/scbrown/quipu/commit/a72d9ffebe5013d4d6e8766e0e055d014260f4fc))
- *(store)* Versioned composition-cut token and foreign cursor refusal (.5 B4) (#1339)([ecda977](https://github.com/scbrown/quipu/commit/ecda97754b53d03c1c0e2eb8de8186a88a72c476))
- *(store)* Later mini merges plan against the mini's merged head (#1363)([db9ed7d](https://github.com/scbrown/quipu/commit/db9ed7db7f66e0983a7030463211275078146d4d))
- *(store)* Mini-Quipu M4, merges carry the writer's provenance (#1364)([203548c](https://github.com/scbrown/quipu/commit/203548c908ac9d0c1513b7cc7e6a1c3ac2d5e022))
- *(server)* Route /update to an enrolled graph-set owner, default off (.5 H1) (#1368)([8d2a8d6](https://github.com/scbrown/quipu/commit/8d2a8d633f0785e7b1c806acbd701e100957e3d3))
- *(store)* Retire the pilot owner witness to legacy ROOT (#1370)([d725b74](https://github.com/scbrown/quipu/commit/d725b74cb1cc205dcf7e467f97ed01e321f9986f))



### Documentation

- *(readme)* One header image, current and planned capabilities (#1309)([dc44018](https://github.com/scbrown/quipu/commit/dc44018013bcc575e017b0d2e245923a9bdd573c))

### Fixed

- *(sparql)* Property paths follow term aliases across attached stores (#1324)([6bd0b68](https://github.com/scbrown/quipu/commit/6bd0b68b5cff6322b058d4f59a61b77e64ccf9bf))
- *(sparql)* Keep the idx_vaet value seek under as_of_tx (#1334)([7dca0de](https://github.com/scbrown/quipu/commit/7dca0de8d3b6127a23b702e91ff91c4fbad9c629))
- *(query)* The graph param reads ROOT by its well-known IRI (#1344)([20eee46](https://github.com/scbrown/quipu/commit/20eee4647bad2639ba86a2010205e9774ff834ec))
- *(search)* Index current vector rows and admit keyword-only context by rank and terms (#1325)([0298950](https://github.com/scbrown/quipu/commit/02989504e20b5c58fbdc8fc38843a6ae6ae751db))
- *(pilot)* Enroll refuses a non-https witness endpoint startup would refuse (#1349)([46d6a3b](https://github.com/scbrown/quipu/commit/46d6a3bcf2a84a0e2743276fe72eef46d7c73843))
- *(inferred)* Companion sourceKind tag writes the w3id term (#1353)([36b3090](https://github.com/scbrown/quipu/commit/36b3090c7631c703bed204576b2633d8993cd5b4))
- *(server)* Size shed Retry-After by pool capacity, not free permits (#1367)([e3d2f52](https://github.com/scbrown/quipu/commit/e3d2f5293ddee91f7b549e99f4d11fdf2f3963b8))
- *(sparql)* Keep constant-subject BGPs off the whole-graph read model (#1372)([0e20dba](https://github.com/scbrown/quipu/commit/0e20dbae8e4417f23d46255e9bdef5604236bfc2))



### Testing

- *(ownership)* Retry transient flock contention in exclusive-latch race test (#1327)([8c51e95](https://github.com/scbrown/quipu/commit/8c51e9597acd9627de8a058d778e986b3163d037))
- *(embedding)* Unchanged-text write adds no vector row (#1337)([17293bc](https://github.com/scbrown/quipu/commit/17293bc4d549e654aee5585ab9ee0d845eb02ed7))

### Perf

- *(resolution)* Read workers catch the label cache up from the tx delta (#1362)([0140eab](https://github.com/scbrown/quipu/commit/0140eab48be592fa70c080a43966fb3f69c169c4))

## [0.19.5] - 2026-11-25

### Added

- *(store)* Add atomic graph-set owners and strict composed reads (#1298)([3f63fc9](https://github.com/scbrown/quipu/commit/3f63fc9ce88f5bed699910d7df8a9ff61cb267af))
- *(server)* Add bounded composed pilot query transport (#1299)([9f09e45](https://github.com/scbrown/quipu/commit/9f09e4542fe277bae2b268f414f2b5dbbf331e29))
- *(store)* Borrow the legacy writer as a read-only pilot participant (#1300)([2ddd467](https://github.com/scbrown/quipu/commit/2ddd467073168285ec9d2186e0e7e242f3d11143))
- *(server)* StoreHandle is the pilot's borrowed legacy writer fence (#1301)([614f729](https://github.com/scbrown/quipu/commit/614f729cf9823969a154b45cfcdf66d698329c72))
- *(server)* Default-OFF [quipu.ingest_pilot] startup mounts the per-graph owner (#1302)([57a2839](https://github.com/scbrown/quipu/commit/57a28398001794fe78d837c96c7ff230f7b4d3c7))
- *(bench)* Share-path adapter and runner for the use-case oracle (#1305)([c7f4aec](https://github.com/scbrown/quipu/commit/c7f4aec546aea688f74835541742070c035401d5))
- *(bench)* Judge Arm A against declared intent, not the shapes (#1306)([7ab9aeb](https://github.com/scbrown/quipu/commit/7ab9aebf7e9123cf7f4e373a08ffb13021a5f6f7))

### Fixed

- *(bench)* Let the replay and shape_e harnesses run on current main (#1304)([49d8b1c](https://github.com/scbrown/quipu/commit/49d8b1ce225d971895c34ed1b624911b214f0bf6))

## [0.19.4] - 2026-11-24

### Added

- *(catalog)* Plan bounded same-file graph sets (#1296)([0f270f4](https://github.com/scbrown/quipu/commit/0f270f4ccd15b1a9a57facf9353cac4c4ceaf912))



### Fixed

- *(shacl)* Budget distinct triples in entity contexts (#1291)([9cbea8e](https://github.com/scbrown/quipu/commit/9cbea8e5512ba644b114f31fd74b369a9f33fb32))
- Keep diagnostic bounds out of receiver admission (#1292)([886a4ea](https://github.com/scbrown/quipu/commit/886a4ea114ea54ae38cd933647b90bff410b0ee3))
- Bound fluent value reads by value and graph (#1293)([8c51939](https://github.com/scbrown/quipu/commit/8c519398878c67c366fb1ac101cf2a7cd9e8ece5))

### Miscellaneous

- Release v0.19.4 (#1294)([86584fb](https://github.com/scbrown/quipu/commit/86584fbd6898de04f5d6ac6d2143e8e42d9b46e7))

### Testing

- *(store)* Exercise enrolled query parity in ownership CI (#1295)([f09092d](https://github.com/scbrown/quipu/commit/f09092d57ecf073c0933b34d4b263465053e3dd2))

## [0.19.3] - 2026-11-24

### Fixed

- *(server)* Gate Unix pilot transport on Unix (#1289)([6c02349](https://github.com/scbrown/quipu/commit/6c023491d26f5f8d002b324e6108e728f9e7aa0f))

## [0.19.2] - 2026-11-24

### Added

- *(graph)* Expose authenticated owner writer-instance read (#1277)([d5d8c2d](https://github.com/scbrown/quipu/commit/d5d8c2df2260a87e6fc7f7834ff6d938b7d34abe))
- Emit shared quiet progress proofs for changes streams (#1281)([d90e221](https://github.com/scbrown/quipu/commit/d90e221b2d62892526d5f04ea47e44b433bb2eb7))
- *(store)* Add default-off graph pilot dispatch and qualify lexical fencing (#1282)([d6077b7](https://github.com/scbrown/quipu/commit/d6077b78c736593881872c826f7f0797c30d26af))
- *(store)* Add bounded owner admission and durable completion (#1284)([840e0d4](https://github.com/scbrown/quipu/commit/840e0d4c0cffcbdc9e659b9a117d02ee8d5fc205))
- *(server)* Add default-off enrolled startup and strict read composition (#1285)([a2e3694](https://github.com/scbrown/quipu/commit/a2e369473dabc296a6efc7f14ce93a75cf4915ba))

### Documentation

- Add shared workshop hero to README (#1278)([6cdf6e5](https://github.com/scbrown/quipu/commit/6cdf6e54c41a7972ff50df1d0163448d22209a02))

### Fixed

- *(search)* Preserve same-transaction description comments (#1280)([d51b579](https://github.com/scbrown/quipu/commit/d51b579b50a05fd652f6c78edc812c7d26ac2c60))
- *(server)* Generic client-declared request labels; no client vocabulary in quipu (#1264)([93847e2](https://github.com/scbrown/quipu/commit/93847e2d8ef30a66e0b29e26ea993da9687f6a51))
- *(server)* Identify slow writer lock acquisition sites (#1283)([f9480a3](https://github.com/scbrown/quipu/commit/f9480a3a9149856f07b71b18d987a2684486ca15))



### Testing

- *(store)* Qualify enrolled startup composed evaluator (#1286)([3f9468a](https://github.com/scbrown/quipu/commit/3f9468a1ff389ede541dda54c9dbc60cb3dc8b1c))

## [0.19.1] - 2026-11-22

### Added

- *(metrics)* Serve the counters-only search aggregate at scrape time (#1268)([a97d2f8](https://github.com/scbrown/quipu/commit/a97d2f8c1a74510dd2830f9fddb639157d2a3e7c))
- *(shapes)* Admit directives with a traceability review deadline (#1269)([1fc72ba](https://github.com/scbrown/quipu/commit/1fc72ba6a57132d063bb38af9ded2521595fcbcb))
- *(query)* Coalesce identical overlapping in-process reads (#1270)([d694f00](https://github.com/scbrown/quipu/commit/d694f00dd64c4c68b39d41c96eef108681affb93))
- *(metrics)* Measure completed writer holds for knot and promotion (#1272)([d2a5fb7](https://github.com/scbrown/quipu/commit/d2a5fb7d26af9d6f9aecea4ec04a604ebfeb19aa))
- *(namespaces)* Expose conditional owner-local removal and restoration (#1275)([5483ea6](https://github.com/scbrown/quipu/commit/5483ea64580c27a7c4d43bd1b200773d9df12355))

### Fixed

- *(query)* Share composed-store reads with per-source fences (#1273)([027c424](https://github.com/scbrown/quipu/commit/027c424146e735697dae94f18f6b88944f99aca5))
- *(shapes)* Admit shared structural views without owner metadata (#1274)([48ff74e](https://github.com/scbrown/quipu/commit/48ff74ee5ee52cf966b7f550b5de6c3ca8902446))
- *(metrics)* Expose baselines for first query failures (#1276)([8472a74](https://github.com/scbrown/quipu/commit/8472a74faa0b246e75079968e277581fd72880cb))



### Perf

- *(sparql)* Let a whole-subject follower ride a fixed-relation star (#1267)([da767e8](https://github.com/scbrown/quipu/commit/da767e826a34e01fa7c71fa9a419b65c6d4eeb44))

## [0.19.0] - 2026-11-20

### Added

- *(scoped-writer)* Admit /fluent/observations as fluent_append on a granted graph (#1255)([aaa9542](https://github.com/scbrown/quipu/commit/aaa9542f2aa4e114e9d04f09094b3d7099a51d05))
- *(scoped-writer)* Re-land /fluent/observations as fluent_append on a granted graph (#1265)([ac37d5e](https://github.com/scbrown/quipu/commit/ac37d5e3f13b87a99ae4dcc19621e7c9e20e6b82))

### Changed

- [**breaking**] Remove memory-files primitive (#1231)([2d0d4d2](https://github.com/scbrown/quipu/commit/2d0d4d2c3fa33a4a5f2c9c1552bec455685ad23a))



### Fixed

- *(proposal-plan)* Bound the named-graph scan per graph (#1253)([7874861](https://github.com/scbrown/quipu/commit/7874861918ad6f84ac61c7dc51f3c876e0fc2085))
- *(share)* Stop publishing former-name aliases in the repository pendant (#1254)([ac95f4c](https://github.com/scbrown/quipu/commit/ac95f4ccc050ef97a49117a6162ba1cf6c4f8583))
- *(query)* Report a request budget spent queueing as RequestTimeout, not "exceeded 0ms (ran 0ms)" (#1256)([90bc2c3](https://github.com/scbrown/quipu/commit/90bc2c3899ed4c417e9ba13aaf0e181f939dd04c))
- *(shapes)* Read served canonical shapes and census with full IRIs (#1263)([f30a915](https://github.com/scbrown/quipu/commit/f30a915a10f5b01840a1829367d35381682e8f7c))



### Reverted

- *(scoped-writer)* Undo /fluent/observations fluent_append (#1255) (#1259)([9b99136](https://github.com/scbrown/quipu/commit/9b99136db04197fec6316d23f78cd83f97d9a552))

### Perf

- *(sparql)* Drive a same-subject star from its smallest fixed relation (#1262)([c3854b2](https://github.com/scbrown/quipu/commit/c3854b29fac0e1c505cab6c018769b975899db62))
- *(fluent)* Bind and read fluents from indexed slices, not a whole-graph reserialize (#1258)([8e797eb](https://github.com/scbrown/quipu/commit/8e797ebb17a7cadfeb9bc35a066c91d4c023bd9f))

## [0.18.2] - 2026-11-18

### Added

- *(fluent)* Add remote CLI observation adapter (#1237)([52e09e3](https://github.com/scbrown/quipu/commit/52e09e3642824e6a0ad40700b05151641e5b5c11))

### Fixed

- *(build)* Fall back to a checksum-addressed ONNX mirror when upstream is gone (#1246)([d06d717](https://github.com/scbrown/quipu/commit/d06d717200160dc94d1b768417fb9d42e997b5ec))
- *(asof)* Sign the as-of manifest with the writer's identity (#1247)([2900014](https://github.com/scbrown/quipu/commit/2900014308b1a752bfa2484447bf510d010cc3f7))
- *(sparql)* Linear CONSTRUCT dedupe and hashed MINUS (repository share >600s) (#1248)([88f498a](https://github.com/scbrown/quipu/commit/88f498a6a685163e309116d81510b03e57d6b8e7))

### Miscellaneous

- *(conformance)* Commit outcome-only ledgers (drop generated_at, duration_ms) (#1244)([91c5b7c](https://github.com/scbrown/quipu/commit/91c5b7ce183c57e2e38768fd8a2b39074e3103a0))

## [0.18.1] - 2026-11-15

### Added

- *(namespaces)* Add owner-local conditional inverse core (#1213)([5983f4e](https://github.com/scbrown/quipu/commit/5983f4eb29773761bc0cdbd852d82e1870a040ac))
- *(observability)* Observe auth phases for signed health and identity requests (#1215)([83fe6d1](https://github.com/scbrown/quipu/commit/83fe6d1b0a511e4a28d6e99677a64cb5566eaee4))
- *(projections)* Certify an aggregate's model compatibility in one snapshot (#1187)([df443f6](https://github.com/scbrown/quipu/commit/df443f6481416517ac09bb03be487b890e0578a9))
- *(release)* Version breaking changes and read-only correction plans (#1234)([777e974](https://github.com/scbrown/quipu/commit/777e974dbf897eda3077586f142daa43e6f4b95c))
- *(share)* Require exact recipient profile before import (#1228)([5e225a2](https://github.com/scbrown/quipu/commit/5e225a230ae1140dafa222ce71746f87a2a4f0e5))
- *(memory)* Bound connection budgets and RDF serialization (#1223)([cd2523d](https://github.com/scbrown/quipu/commit/cd2523d29b528af17bf816c81f2dd743ea8cd590))
- *(cli)* Produce public daily SLO history (#1227)([a21ab30](https://github.com/scbrown/quipu/commit/a21ab30c7f1c8da20a9da656474ac21811edafc0))
- *(store)* Add graph owner catalog admission (#1224)([744ce71](https://github.com/scbrown/quipu/commit/744ce7134786101b580ac447fa786cdf86ac7777))
- *(knot)* Retain durable admission and atomic completion evidence (#1202)([1a343d4](https://github.com/scbrown/quipu/commit/1a343d4100d1ad5a79704cb0784a6fad90b8ca0d))
- *(review)* Attach before and after pendant graph views (#1212)([7719ede](https://github.com/scbrown/quipu/commit/7719ede6fb762266c067b88feadad5b139334078))
- *(fluent)* Add authenticated HTTP observation adapter (#1236)([e44c612](https://github.com/scbrown/quipu/commit/e44c6127213b405a63d50111a7817c8c8d50a054))
- *(store)* Add leased graph owners and strict-cut reads (#1225)([1435aef](https://github.com/scbrown/quipu/commit/1435aef8949e91c0e87e7fee49b48242bd4bda6b))
- *(merge)* Add independent oracle and benchmark adapters (#1189)([9647618](https://github.com/scbrown/quipu/commit/9647618d9119d9e984dbc8f1a3f829110e88e642))
- *(store)* Per-graph ingest pilot primitives: owners, legacy fence, router, parity (#1190)([13e8ca1](https://github.com/scbrown/quipu/commit/13e8ca17e36babd34c87d9e8caf4bd316bcfa22b))

### CI/CD

- Prove deployment skip prefixes before consumer adoption (#1164)([72b4f30](https://github.com/scbrown/quipu/commit/72b4f30d4e5c507e719132808b470dc09266ffab))

### Changed

- *(server)* Extract governance startup policy to restore size invariant (#1241)([f59787a](https://github.com/scbrown/quipu/commit/f59787ab21a551cbdf517f5a48ba8490b16252c2))

### Documentation

- *(examples)* A two-sided pendant merge, end to end (#1216)([b996981](https://github.com/scbrown/quipu/commit/b996981dd21f14b1db9b527cc400a93aa00317c4))

### Fixed

- *(store)* Preserve graph creators across event retention (#1210)([e60a2ed](https://github.com/scbrown/quipu/commit/e60a2ed8037968d803f6d4f34536941cf6387bfe))
- *(governance)* Resolve recorded verdict witnesses across signature spellings (#1214)([521b87e](https://github.com/scbrown/quipu/commit/521b87ebeac6eca308ecc3f9a2173ce93e8de503))
- *(search)* Say which backends are live on HTTP /search (#1185)([1cc4d58](https://github.com/scbrown/quipu/commit/1cc4d58be744900f93e0bdc957079aef5c24e176))
- *(pack)* Clean temporary writer lease before graph-owner adoption (#1218)([90b3988](https://github.com/scbrown/quipu/commit/90b39880ebb9efb4b058e530ac283e4c8d3c05c9))
- *(shacl)* Adopt rudof 0.3.36 path-error propagation (#1153)([cad71e3](https://github.com/scbrown/quipu/commit/cad71e39f59c945c8cc9be81d6a4f2ce0ab3b178))
- *(search)* Admit content-ranked hybrid context (#1207)([147b745](https://github.com/scbrown/quipu/commit/147b74554a72504f96a508c9731af36d0c3667d0))
- *(bindings)* Share native database writer ownership with server (#1120)([3d47a0a](https://github.com/scbrown/quipu/commit/3d47a0a7629f8b03d2894f6864291036c4ccff10))
- *(shapes)* Admit the exact typed process rulebook membership (#1238)([e715342](https://github.com/scbrown/quipu/commit/e715342b312f1832eaee7e1bfe08cd2b0664b91c))
- *(ci)* Skip comments on outside contributor pull requests (#1230)([012c405](https://github.com/scbrown/quipu/commit/012c405311f86294dadd8a61cddf6aff74fa02c9))
- *(server)* Suppress retention workers in configured read-only mode (#1076)([b461cd7](https://github.com/scbrown/quipu/commit/b461cd78aa519c840c7b19106bbada60b14204d1))
- *(knowledge)* Derive release-byte hashes for high-churn source records (#1240)([a25abd9](https://github.com/scbrown/quipu/commit/a25abd996c85fc075e7d2db26148fa5576e2606c))

### Miscellaneous

- Add flake for nix build (#1194)([7d3ba5d](https://github.com/scbrown/quipu/commit/7d3ba5d4a62e62e65f50197efd53bdf065046216))

## [0.18.0] - 2026-11-13

### Added

- *(reconcile)* [**breaking**] Code entities under [quipu].code_base, code vocabulary under base_ns (gju5 S3c) (#1014)([a16f8cf](https://github.com/scbrown/quipu/commit/a16f8cffff710a3af8190cfa5a7c7868c43d3e0f))
- *(owl)* /ontology load can defer materialization off the writer lock (#1047)([44a403f](https://github.com/scbrown/quipu/commit/44a403f51645585bc6e5ae9c0cf82abda85bc2e9))
- *(history)* Qualify retained MAIN history and transaction declarations (#1027)([4391747](https://github.com/scbrown/quipu/commit/4391747653c30a45991e6e19e901b6fd78cf5f8a))
- *(merge)* One merge write core, slice S1: the spec's time, sequencing and reports (#1003)([c389f7d](https://github.com/scbrown/quipu/commit/c389f7dab21d4a10d85fb393fde339a4d2ba9348))
- *(query)* Expose bounded opt-in execution profiles (#1031)([5db2513](https://github.com/scbrown/quipu/commit/5db25139fecbe3a302a31cdc62fc598636d62096))
- *(search)* Make search usable without a configured model (#1054)([3dde5f4](https://github.com/scbrown/quipu/commit/3dde5f41020d01ffea045ce50c43286e42f4fb31))
- *(ownership)* Model abandonment of reserved handoffs (#1059)([eeefcdd](https://github.com/scbrown/quipu/commit/eeefcdd354febff7a0c99b4c2a141233e3934795))
- *(merge)* Fork promote on the merge core, slice S2 (#1007)([3e69d9c](https://github.com/scbrown/quipu/commit/3e69d9cf73e32ae84edbdfd1c51d2c945f357259))
- *(replication)* Add signed logical-store bootstrap and journal applier (#931)([5293179](https://github.com/scbrown/quipu/commit/5293179dd9c686cbad480cef845b979eaef7e300))
- *(competency)* Add offline pendant lint and deterministic compilation (#1017)([9a1f3c0](https://github.com/scbrown/quipu/commit/9a1f3c05e266f48c2523b56bca974b15f93e043f))
- *(enrollment)* Add dormant inventory binding checks (#1062)([10ef05b](https://github.com/scbrown/quipu/commit/10ef05bda2e5047dfd4b330988e7c06366780a5c))
- *(census)* Add bounded retained-history and native shadow observations (#1065)([b0e8a30](https://github.com/scbrown/quipu/commit/b0e8a304e09190db0a38d447ddf8a064a6bd43fa))
- *(runtime)* Ship full defaults with a pinned ONNX runtime (#1074)([a082677](https://github.com/scbrown/quipu/commit/a082677d2097736b22948eee3f946e21f2c7b4ba))
- *(observability)* Break down post-state admission CHECK time (#1080)([1820f0e](https://github.com/scbrown/quipu/commit/1820f0e8b33872d9f1f725ad47406d4e5faab2e0))
- Scope memory credentials to owner and deployment (#1084)([fc6ee2e](https://github.com/scbrown/quipu/commit/fc6ee2ec4d0d060aba1d1479ab4cac6406263c70))
- *(merge)* Prepare bounded declared-base reads for single-writer merges (#1083)([d269d83](https://github.com/scbrown/quipu/commit/d269d830351e32ab850cc1747f7f6dc55ce982fd))
- *(export)* Stage coherent RDF chunks from retained cuts (#1068)([8d46bc1](https://github.com/scbrown/quipu/commit/8d46bc13c6850897b99229c78eb6258804fe41ed))
- *(shapes)* Add version-pinned master mapping lifecycle (#1060)([f387c3c](https://github.com/scbrown/quipu/commit/f387c3c7766a22df8279891311c1990a2e31ecf1))
- *(command)* Admit bounded command disk impact summaries (#1066)([017f527](https://github.com/scbrown/quipu/commit/017f5273a529992d7082f0f564609ac609d75609))
- *(server)* Preserve heavy read cap with reader processes (#1093)([1792a7a](https://github.com/scbrown/quipu/commit/1792a7a6771583876522cff6fa0dfa0f31e7b6ce))
- *(auth)* Enforce exact graph scope for machine HTTP writers (#1097)([adb765e](https://github.com/scbrown/quipu/commit/adb765e368ac8daee9f9332182c612c823c3c545))
- Model a bounded in-memory ownership witness (#1105)([9144f0c](https://github.com/scbrown/quipu/commit/9144f0c6b1acb975742765ab334b5fbc51781657))
- *(validation)* Observe actual validator execution under reserved writes (#1108)([1fb136c](https://github.com/scbrown/quipu/commit/1fb136c86e3d7ea445441d1beacbaac113335cf3))
- *(merge)* Stage bounded default-off shadow observations (#1111)([168e0df](https://github.com/scbrown/quipu/commit/168e0df2117ed4287b240314f94fb09f2a8d3cb3))
- *(auth)* Add narrowly scoped entity reference mint grants (#1118)([2a06990](https://github.com/scbrown/quipu/commit/2a0699048aaa2181c728d0691251ea06d871cbcb))
- *(merge)* Add interactive pendant Git mergetool (#1115)([5a0007d](https://github.com/scbrown/quipu/commit/5a0007d12b4a6415adfd1429e807036d14dce2d7))
- *(episode)* Preserve explicit entity and class addresses (#1114)([a955e12](https://github.com/scbrown/quipu/commit/a955e126ab4d93bb86c38817d65d6a53175aa308))
- *(client)* Bind signed resolver evidence to actual validator observations (#1117)([69b299e](https://github.com/scbrown/quipu/commit/69b299eb9d468e57f4e18cf24734b46921db357c))
- *(merge)* Plan risk before native automatic persistence (#1122)([70e7b23](https://github.com/scbrown/quipu/commit/70e7b2348748b5ed11c84e27535f8655de8021af))
- *(merge)* Merge declared DataBooks on the shared Git core (#1119)([576537d](https://github.com/scbrown/quipu/commit/576537d8a887b899b77b84075d900fc12610fda1))
- *(client)* Admit ROOT changesets under exact local grants (#1132)([effd3c4](https://github.com/scbrown/quipu/commit/effd3c419a43f988aba77ed3c37e0ad7795f7c56))
- *(store)* Fence native graph owners against cooperating Store writers (aegis-4qv)([2aab097](https://github.com/scbrown/quipu/commit/2aab097310ff29120cb53bacf92d78b60c93d318))
- *(store)* Capture bounded strict snapshots across native graph owners (aegis-4qv)([18d6d6e](https://github.com/scbrown/quipu/commit/18d6d6e12d22305cbd56ae5a2193ea5cc32241dc))
- Request-scoped strict new-entity admission (#1147)([db455df](https://github.com/scbrown/quipu/commit/db455df82380c3c0ad8d3d9c7920d725302fca3a))
- *(share)* Carry and verify competency contracts (#1160)([ce86ba4](https://github.com/scbrown/quipu/commit/ce86ba4cc1b5bf0bcf98a67c2de8a6e1f075946b))
- *(store)* Hold ownership fences through commit completion (#1165)([3880a29](https://github.com/scbrown/quipu/commit/3880a2981f3df7e6bd27c1758f54ca703a44d77e))
- *(store)* Add unarmed zero-SQL census observer boundary (#1161)([b32228b](https://github.com/scbrown/quipu/commit/b32228bd0c4431db29fb417943c42ef91ab180e4))
- *(ownership)* Object-storage witness backend and authenticated enrolled startup (W2+S1) (#1177)([af18288](https://github.com/scbrown/quipu/commit/af1828867d5e9f9fbbd2c741a3758e509843f9c0))
- *(fluent)* Add native observations and governed configuration carriage (#1136)([718bda8](https://github.com/scbrown/quipu/commit/718bda8c6382987f245031d87801b7cad298c19a))
- *(graph)* Expose local owner CLI for scoped writer enrollment (#1163)([f398233](https://github.com/scbrown/quipu/commit/f3982337b2211a28b8cf465faebad23ca51b28ee))
- *(feed)* Change-stream filters by predicate, subject and membership (#1193)([6c519be](https://github.com/scbrown/quipu/commit/6c519be5c25dcb0d70fcbf2017a9c9482901bd8e))

### CI/CD

- *(conformance)* Require stable expected outcomes without ledger churn (#1208)([28ad788](https://github.com/scbrown/quipu/commit/28ad788f71730a0869c39ca4d5cddf4a421b8e13))

### Documentation

- *(readme)* Trim the landing page before the blog post goes out (#1051)([2779180](https://github.com/scbrown/quipu/commit/277918020f4734c29582fb8e34722c59f510c8dc))
- *(schema)* Version the fluent contract without activation (#1073)([1985552](https://github.com/scbrown/quipu/commit/19855520be9da50f36e874d4b37f312a352c56ff))
- *(paper-merge)* State the evaluated conflict rule and commit Arm A evidence (#1178)([f7759c5](https://github.com/scbrown/quipu/commit/f7759c5bc82f2a3ccadf16d8997dc123aaa730ac))

### Fixed

- Invoke Tambo and update current stack names (#1036)([6d87ed0](https://github.com/scbrown/quipu/commit/6d87ed07db91b0d412da6239ff7432fb457f071c))
- *(share)* Admit measured repository archives within 96 MiB (#1045)([a1776af](https://github.com/scbrown/quipu/commit/a1776af11755906d2a341a665709b4003d7a18f0))
- *(security)* Recognize squashed history source witness (#1055)([a302d90](https://github.com/scbrown/quipu/commit/a302d90d5bfc5feaa666adc71005201e7bbf7499))
- *(owl)* Preview and retract bounded materialization claim windows (#1056)([6db4f65](https://github.com/scbrown/quipu/commit/6db4f650c14aa94712459e1c6ba3eb67d8b3a422))
- *(server)* Isolate primary replication authority from internal readers (#1072)([733b02f](https://github.com/scbrown/quipu/commit/733b02f0e78888f2b8aeb5e8ab0b3783d0d12b94))
- *(owl)* Bound snapshot capture to the complete semantic footprint (#1086)([dcf112e](https://github.com/scbrown/quipu/commit/dcf112e0447ffafe654dca72dbe4ad68fa6eb114))
- *(server)* Expose bounded knot write completion receipts (#1050)([7a2789f](https://github.com/scbrown/quipu/commit/7a2789fac06b9dc3a1968ce7a85b900cc2c9b5e4))
- *(search)* Return lexical results on fresh stores (#1069)([6280e2b](https://github.com/scbrown/quipu/commit/6280e2bc593b28c0bc34750d0471b05dc2272080))
- *(sparql)* Retain active graph bindings across subqueries (#1079)([08fe4f2](https://github.com/scbrown/quipu/commit/08fe4f200b50e2cab6a256d4c8165812797524dc))
- *(cli)* Export cold snapshots read-only (#1029)([fd00093](https://github.com/scbrown/quipu/commit/fd000930627a043be6c8669fe103a019a959efc8))
- *(server)* Preserve admitted signed identity across reader workers (#1103)([6f0202e](https://github.com/scbrown/quipu/commit/6f0202eb57162b1db7e34161fff77155371bf682))
- *(merge)* Unify profiled planning and pending resume across adapters (#1082)([61eba8b](https://github.com/scbrown/quipu/commit/61eba8bf8b17e2d80463ec769f4cc83346d89c91))
- *(onnx)* Verify consumed default model buffers before initialization (#1109)([c545419](https://github.com/scbrown/quipu/commit/c545419fb77b87c699b63958cf87ec71a5802ebc))
- *(resolution)* Require adjudication for typed strict-mode matches (#1107)([f49d388](https://github.com/scbrown/quipu/commit/f49d388851d536ec4f2688f7f100688c3c4a5eb5))
- *(merge)* Bind pending merge guards to explicit slot scopes (#1112)([c2e3a34](https://github.com/scbrown/quipu/commit/c2e3a34979ba4d34144363e01b2350ab623231af))
- Isolate OWL private page work and attribute writer stages (#1095)([f2aa506](https://github.com/scbrown/quipu/commit/f2aa50698952df037b945385b5d4d47d5856d068))
- *(server)* Retain the primary when reader startup fails (#1124)([6411b3e](https://github.com/scbrown/quipu/commit/6411b3ed322edc9022791bdef2cee3ed1851a8dd))
- Select configured namespaces for rules and development fixtures (#1129)([91f6d07](https://github.com/scbrown/quipu/commit/91f6d0775d24a350e63284ee71346636269ee496))
- *(auth)* Harden scoped read authorization and route coverage (#1135)([d3cdf64](https://github.com/scbrown/quipu/commit/d3cdf6483ac25068d141ed69d42a04885f6401b6))
- *(fluents)* Use the stable w3id vocabulary (#1139)([08cf330](https://github.com/scbrown/quipu/commit/08cf3305de893adbf04e553aabdce9878cd52095))
- *(diagnostics)* Explain query and vocabulary refusals (#1138)([015e3df](https://github.com/scbrown/quipu/commit/015e3df6d6e6f8b4b4ac8408224af1e700f54544))
- *(diagnostics)* Restore refusal guidance and rollback release coverage (#1142)([d854c08](https://github.com/scbrown/quipu/commit/d854c0897597dfb6c9f0e42ba6ba55084274c41e))
- *(shacl)* Validate affected paths against stored post-state (#1148)([64bfd10](https://github.com/scbrown/quipu/commit/64bfd10929371bd4e8c2252b3f16791f66354ed7))
- *(store)* Canonicalize aliases interned after open (#1128)([cd86223](https://github.com/scbrown/quipu/commit/cd86223bd2afdce9ce616cdaa90825b6d23ab3ab))
- *(reasoner)* Keep companion deltas in their premise scope (#1170)([2289024](https://github.com/scbrown/quipu/commit/228902471bc0f987ac09a6b3bafb63b12dd20700))
- *(shacl)* Test together-only documents as atomic writes (#1145)([4b03a37](https://github.com/scbrown/quipu/commit/4b03a372a5e6f50934414a210faf23fc5ada03d1))
- *(search)* Cap the term-coverage requirement for long questions (#1175)([6b8cacc](https://github.com/scbrown/quipu/commit/6b8cacc9a130e0937816760f6a580f71d164a497))
- *(cli)* Refuse unavailable explicitly requested embedding (#1146)([3fb37c6](https://github.com/scbrown/quipu/commit/3fb37c6d6d4273367d3259282c51062e4528a042))
- *(startup)* Backfill legacy registry digests after transport readiness (#1151)([fbd3439](https://github.com/scbrown/quipu/commit/fbd34396ea7288aa22fbc5ad8e2d2d5ee69b799c))
- *(observability)* Distinguish live triples from assertion rows (#1167)([b00f56b](https://github.com/scbrown/quipu/commit/b00f56b3c87f7964696a18fd0327717babc7b4e4))
- *(ci)* Verify pendant merges for merge-queue groups (#1183)([e62b8c9](https://github.com/scbrown/quipu/commit/e62b8c9d2b1871eb6df2255de037507be4f75a57))
- Satisfy Rust 1.100 Clippy while preserving lazy defaults (#1196)([38a7a94](https://github.com/scbrown/quipu/commit/38a7a9456a0ac85a8b31040f9f928f591c28415d))
- Satisfy current Clippy in feed member snapshot (#1201)([bc8d91f](https://github.com/scbrown/quipu/commit/bc8d91fb46b87ab54c8aad32d5987c5dfc402300))
- *(conformance)* Publish verified release reports and stage docs (#1209)([bdb34e9](https://github.com/scbrown/quipu/commit/bdb34e932bf0d151db57f9a093136e50f3490b02))
- *(search)* Prepare existing facts during model installation (#1200)([322ff28](https://github.com/scbrown/quipu/commit/322ff288197a6f94578eda395c1c6abfe9ed03e5))
- *(ownership)* Require opaque startup admission for ownership pins (#1197)([36a7fb2](https://github.com/scbrown/quipu/commit/36a7fb234debb9e13219e66dcc8e41f01fe41894))

### Miscellaneous

- Add glama.json for the Glama MCP directory listing (#1081)([adfe890](https://github.com/scbrown/quipu/commit/adfe890556ae3d59c0fa5340a754513aac75df08))
- *(conformance)* Re-derive ledgers at dcf112e0 (#1087)([297c89f](https://github.com/scbrown/quipu/commit/297c89fb98692e52e8558552317b8201e618caba))
- *(conformance)* Re-derive ledgers at adb765e3 (#1101)([2fecc8e](https://github.com/scbrown/quipu/commit/2fecc8e05aa8a06f6b7156acdc7dedf1d3a1a826))
- *(conformance)* Re-derive ledgers at 6f0202eb (#1104)([cd542bd](https://github.com/scbrown/quipu/commit/cd542bda00b4babb29bb4bcf9591b9ce8cf96756))
- *(conformance)* Re-derive ledgers at 9144f0c6 (#1106)([5a466f9](https://github.com/scbrown/quipu/commit/5a466f961e8d57233e1d45a3be797a9924b176a8))
- *(conformance)* Re-derive ledgers at 61eba8bf (#1110)([0d0761f](https://github.com/scbrown/quipu/commit/0d0761f849b284ae4417ebea29d50572602fab76))
- *(conformance)* Re-derive ledgers at c2e3a349 (#1116)([ecf3925](https://github.com/scbrown/quipu/commit/ecf3925f06e865eddaf76d013b5d43371f238a5a))
- *(conformance)* Re-derive ledgers at cd86223b (#1168)([8dd5315](https://github.com/scbrown/quipu/commit/8dd5315b7910c37820f3ed19f140457f8b0d6d23))

### Reverted

- *(diagnostics)* Roll back query refusal guidance during an upstream build download outage (#1138)([3368582](https://github.com/scbrown/quipu/commit/33685822feacbd5f9ce012d469dcdd761dc796ec))
- *(shacl)* Undo affected-path post-state validation (#1148) (#1157)([4af7162](https://github.com/scbrown/quipu/commit/4af7162bd02f1637f7ef7258b64033a678347889))

### Testing

- *(reasoner)* Guard reactive event timestamps (#1037)([ecd16b2](https://github.com/scbrown/quipu/commit/ecd16b2899d5ac2c5731a16f444b13cd59b0a37f))
- Make legacy search backfill fixture clock independent (#1064)([d52acf0](https://github.com/scbrown/quipu/commit/d52acf0315dd36141716674c218c3e6c08e13632))
- Keep ontology fixture writable after base integration (#1089)([a140ffd](https://github.com/scbrown/quipu/commit/a140ffd755afdb1ef40bfc828b08f3ea2a379dd7))
- *(census)* Reconcile receipt-backed fixture outbox (#1127)([9a29abe](https://github.com/scbrown/quipu/commit/9a29abe790d1388cce35857b8499530d3a86124b))
- *(merge)* Qualify reserved writer admission boundary (#1131)([7d9969e](https://github.com/scbrown/quipu/commit/7d9969e2c5df3f30b31eb71a1f4fc21ee849a76f))

### Owl

- Resume complete materialization with durable proposal pages (#1088)([c375b66](https://github.com/scbrown/quipu/commit/c375b66c209fbecd5bf3a9352484dd08dddd2b62))

### Perf

- *(sparql)* Lazily scan explicitly limited typed leaves (#1152)([6f7b96d](https://github.com/scbrown/quipu/commit/6f7b96d8ac2caf2076af66e505545ba3f8e14a48))
- *(store)* Use bound attribute index for incoming targets (#1149)([2b6e4e6](https://github.com/scbrown/quipu/commit/2b6e4e62d82ca672109ead2e5d69716805cb035d))
- *(graphs)* Seek RML provenance by index, not a transaction scan (#1191)([3aa0266](https://github.com/scbrown/quipu/commit/3aa02664c46479dda6add24f5eef0d060d522593))
- *(sparql)* Compile streaming COUNT FILTER and BIND expressions (#1205)([d649bcd](https://github.com/scbrown/quipu/commit/d649bcd1bb356175b97804b30e3f3e4609cd267f))

## [0.17.0] - 2026-11-05

### Added

- *(share)* Import reads the internal destination stamp itself (#954)([d707ec6](https://github.com/scbrown/quipu/commit/d707ec62fe105f3296143321e681aec8daa46f28))
- *(embedding)* Exclude configured predicates from embedding text (#975)([2ef3afc](https://github.com/scbrown/quipu/commit/2ef3afc738364de8235ced79eb0778c6c3bba8b5))
- *(store)* Protected ownership journal file adapter (P1, s24.8) (#972)([16688e6](https://github.com/scbrown/quipu/commit/16688e633d46d06508a23b63b7e42a909a9b46a6))
- *(proposal)* Blast-radius plan and risk gate before accepting a schema change (#962)([78a6e3c](https://github.com/scbrown/quipu/commit/78a6e3cb00e0d66504c299678198f91868f034cc))
- *(shapes)* AccessGrant and AccessGrantEvent records and an active-grants query (#969)([8068110](https://github.com/scbrown/quipu/commit/8068110a5454b13107534bc7783398f67d4fca24))
- *(share)* Publish pendant entities under w3id.org/intigraph names (#970)([a6306a5](https://github.com/scbrown/quipu/commit/a6306a5536d8842ebed3c0549f4e9abcad3420cd))
- *(align)* Export mapping sets as standard SSSOM TSV and RDF (#968)([a6034a5](https://github.com/scbrown/quipu/commit/a6034a5f535dc3fef376bbe0ce7e4f0033b30251))
- *(events)* [**breaking**] Retain 30 days of event log by default (#987)([853f6fd](https://github.com/scbrown/quipu/commit/853f6fdf081cbdf57ea3c73b969d5c211b400cea))
- *(vocabulary)* Select golden-path term IRIs separately from base_ns (#994)([678f687](https://github.com/scbrown/quipu/commit/678f687ef02cae46a38dd24fa9e6f0367e9c960e))
- *(databook)* Export a graph as a DataBook and import one back (#964)([9751c7a](https://github.com/scbrown/quipu/commit/9751c7a749870ecd18d2dfc2d090d9c018a38351))
- *(store)* Generation pin re-reads the protected journal at every commit (P1, s24.8) (#973)([9711015](https://github.com/scbrown/quipu/commit/9711015d56b6a94b62fc523cb88c60a7acbb92a8))
- *(vectors)* Prune superseded embeddings after a retention window (#982)([ddb6fb0](https://github.com/scbrown/quipu/commit/ddb6fb0926e27a8a1b9af42419744534cf814843))
- *(resolver)* Publish content-bound prospective contract and joint vectors (#1030)([3b6cf9e](https://github.com/scbrown/quipu/commit/3b6cf9e554cef7c99ca363ad0a97fd7007797f44))
- *(metrics)* Count refused writes in metrics and stats (#1005)([9f8566f](https://github.com/scbrown/quipu/commit/9f8566f4bd99e2be937b36c4d32c75c35a7a42e3))
- *(store)* Add opt-in SQLite HA read eligibility profile (#1025)([82fa933](https://github.com/scbrown/quipu/commit/82fa9338b8bcc1c60a2ec041251b8ef40388aef7))
- *(search)* Add opt-in text-free cross-process outcome counters (#1020)([72f1947](https://github.com/scbrown/quipu/commit/72f1947fd52894a2d80f210b50a1e35994d646aa))



### Changed

- *(signing)* Consume the published shared signing crate (#942)([cf03e65](https://github.com/scbrown/quipu/commit/cf03e657b39ca284633285c070c3d83969ff336a))
- *(vocabulary)* Load the term map as data; guard src/ against stack vocabulary (#1000)([f275c3b](https://github.com/scbrown/quipu/commit/f275c3b04ec62bb1a00f56a7c83e9223ada96394))

### Documentation

- *(governance)* Historical registry reads, enrolled-workflow gating, probe zero-test guard (#976)([e20bcba](https://github.com/scbrown/quipu/commit/e20bcbac8940714db21a2bda8355d96b3cd2afab))
- *(readme)* Restore badges, show a fact changing the graph, no demo warnings (#990)([dafe8bf](https://github.com/scbrown/quipu/commit/dafe8bfedddfa01adf39cbc96e0d2f7e2a82e50f))
- Link README agent setup to published guide (#993)([904dfa1](https://github.com/scbrown/quipu/commit/904dfa16226b315c1ede0c7de96d6e04fc736b80))

### Fixed

- *(store)* Refuse enrolled startup before migrations and retain writer revocation (#947)([8eaf183](https://github.com/scbrown/quipu/commit/8eaf1831cad75ec0ba3f9e13c7223feac8f9886e))
- *(docs)* Require agent references in pendants and describe CLI flags (#965)([f772562](https://github.com/scbrown/quipu/commit/f772562d5c6b4bcc18f02d829e30257477da483e))
- *(governance)* Require root-endorsed transition keys (#963)([4b2ea31](https://github.com/scbrown/quipu/commit/4b2ea3114c9207cf35853eb7854b56847005e2aa))
- *(provenance)* Credit a verified signer's agent and session (#979)([b1bbba0](https://github.com/scbrown/quipu/commit/b1bbba0b071675ac53ab4debf70816485ecea742))
- *(shacl)* Refuse SHACL-SPARQL shapes instead of loading and ignoring them (#967)([1487c81](https://github.com/scbrown/quipu/commit/1487c81700e69e5653f0561e236b9d518b6edba9))
- *(server)* Compute /stats off the writer, one recompute at a time (#989)([cb48a5c](https://github.com/scbrown/quipu/commit/cb48a5ce65152a572eadfe6547628c9f53684920))
- *(server)* Rate-limit /stats aggregate recompute to once per 300 s (#1006)([5d2fe61](https://github.com/scbrown/quipu/commit/5d2fe613acd7cd2c172b23e3af8b2a5bddd612bf))
- *(server)* Count /stats triples by streaming, not materialising every row (#1013)([ed9797c](https://github.com/scbrown/quipu/commit/ed9797c2626b0c1ede4ff5fb38ccfb55e7c4afc6))
- *(shacl)* One shape can no longer make every write fail (#1009)([b3d6707](https://github.com/scbrown/quipu/commit/b3d670721a10c1af1a065f718771710b54569b0f))
- *(admission)* Bound declared owner-row reads before shared admission (#868)([ea7f417](https://github.com/scbrown/quipu/commit/ea7f417a1ea40af84987b9f680dea889e3e765ca))

### Miscellaneous

- *(naming)* Retire the deprecated 'qpack' name from user-facing text (#998)([21547f5](https://github.com/scbrown/quipu/commit/21547f5a206dfc81788e7f70eef92f7f06051890))
- *(gitleaks)* List the reviewed CI-only TerminusDB password false positive (#1021)([9a23c3b](https://github.com/scbrown/quipu/commit/9a23c3b63e11a7879c6aa72ccbe5d70a7636ad81))
- *(conformance)* Re-derive ledgers at 07c6a9bb (#1028)([43dc5df](https://github.com/scbrown/quipu/commit/43dc5df861b3c962d34dd49a19b9f8131316fba5))

### Testing

- *(shacl)* Cover inverse members in alternative write paths (#1033)([fb9bd6a](https://github.com/scbrown/quipu/commit/fb9bd6a28b4d2b53e9cc4eb0157792f32bb5d511))

### Perf

- *(explore)* Restore the build-validated default store (#955)([46a26ac](https://github.com/scbrown/quipu/commit/46a26acddee30c6f23e0033bab79ef1e47468f8f))
- *(sparql)* Stream board aggregates in one pass (4-5x faster, 7x less memory) (#980)([e28ec31](https://github.com/scbrown/quipu/commit/e28ec311d18734bed1bee986734cc010c2c00172))
- *(sparql)* Streaming-count operands without copies and group keys without formatting (#984)([e8d17f4](https://github.com/scbrown/quipu/commit/e8d17f4e3513eaf1b4f1340be407a569678863de))
- *(search)* Score borrowed SQLite vector blobs (#1012)([af7bae6](https://github.com/scbrown/quipu/commit/af7bae62dadfe63b8d343644b7ca3d30b98e561a))
- *(sparql)* [**breaking**] Hash binding rows with foldhash (public Bindings type change) (#985)([bd4cbde](https://github.com/scbrown/quipu/commit/bd4cbde25894fe5938db00fd18756f520eebfdf6))

## [0.16.6] - 2026-10-30

### Added

- *(clients)* Typed SPARQL query builder for Python and JS (#907)([3439064](https://github.com/scbrown/quipu/commit/3439064a9d8194f1446ec5bf743433174261db11))
- *(prime)* Align quipu prime to the stack prime contract (#909)([c694ae7](https://github.com/scbrown/quipu/commit/c694ae7655f4a785314a2a1c07a1c42231c04f23))
- *(governance)* Split gate rulings into aegis:GateApproval; free aegis:Decision for memory (#911)([5e9b1bb](https://github.com/scbrown/quipu/commit/5e9b1bb90ea17f3a733f8873475c6e1cfc2ac345))
- *(store)* Stage explicit ownership with inactive legacy defaults (#876)([8b8bf82](https://github.com/scbrown/quipu/commit/8b8bf8272d4c412cb7c7f4426b628cdde48ac858))
- *(search)* Record semantic retrieval outcomes and replay durable journals (#917)([6ba582d](https://github.com/scbrown/quipu/commit/6ba582d19e405a977d7bda5ac1f5c09702993bb9))
- *(proposal)* Schema-change proposals carry data migrations, with dry run (#896)([11764d3](https://github.com/scbrown/quipu/commit/11764d3a54720662c4d520c87b0ba88be18688c9))
- *(auth)* Isolate replication transport credentials from writers (#928)([66319f8](https://github.com/scbrown/quipu/commit/66319f82d314423ad10b6cfa5fa54759e2844f26))
- *(replication)* Pin signed bootstrap and transaction bodies (#930)([3943cd3](https://github.com/scbrown/quipu/commit/3943cd305e8d271a7ed481493ba22a307fa675a8))
- *(ownership)* Model source retirement and strict authority records (#939)([320f524](https://github.com/scbrown/quipu/commit/320f52457a309ea8b11372532f2c8aa9b8bc134c))



### Fixed

- *(shacl)* Every retract path runs the deletion gate (#908)([bfdcf31](https://github.com/scbrown/quipu/commit/bfdcf31796fee7f0a092a6d1633671d1552e7a36))
- *(shacl)* Deletion gate judges a node that points to a typed blank node (#912)([78485ae](https://github.com/scbrown/quipu/commit/78485ae2a25425be9b79bd6a69bc2bc16ed42a1a))
- *(signing)* Verdict verification trusts only registrations chained to the trust root (#913)([4d82727](https://github.com/scbrown/quipu/commit/4d82727f4bac43b719b58a8606e3b4ac83a256dd))
- *(sparql)* Recognize built-in casts in filtered BGP planning (#932)([cae3d13](https://github.com/scbrown/quipu/commit/cae3d13620a38c6a7292f143a370c8d37abb00d9))
- *(replication)* Preserve retraction valid-time closes (#926)([11f1159](https://github.com/scbrown/quipu/commit/11f11593759af43c6ca6f0dffbb7f18e2c182a3e))
- *(entity-ref)* Preserve allocated key identities (#933)([2134930](https://github.com/scbrown/quipu/commit/21349300281dadfbf40c78257b46eccc1498f6f2))



### Testing

- *(store)* Qualify ownership rebootstrap and subsequent tail (#921)([8770ac1](https://github.com/scbrown/quipu/commit/8770ac1f573695bec277ff274d1660e02b27a83b))

### Perf

- *(sparql)* Bring owner/status discovery under the 2s target (#925)([ad2cc88](https://github.com/scbrown/quipu/commit/ad2cc8878f1e52439fb04ede96eb8a8d684ecdfc))

## [0.16.5] - 2026-10-28

### Added

- *(import)* TerminusDB import - schema to SHACL, instance to one episode, log replay (#890)([c13aa83](https://github.com/scbrown/quipu/commit/c13aa833acbf5c0d0d962e6d8a0c67cd7159cc66))
- *(entity-ref)* Key-field IRI minting, settled against stable entity references (G9) (#891)([4f345cf](https://github.com/scbrown/quipu/commit/4f345cfc939766b2b4d5c783bcb83035e603022b))
- *(cli)* Quipu prime prints the agent primer and a bounded store summary (#892)([9315e0b](https://github.com/scbrown/quipu/commit/9315e0b3728ca318ce86ddebfe6b275788866969))
- *(cli)* Generated man pages and shell completions (#895)([41a0572](https://github.com/scbrown/quipu/commit/41a057222c7edee30781fd8d14d0d82f581a44f3))
- Quipu-changeset v1 format, GET /diff and idempotent POST /patch (#894)([54b1784](https://github.com/scbrown/quipu/commit/54b17844ab1eecb7316934e1c9a540125303776d))
- *(docs)* Generated CLI and MCP indexes and a CI drift gate (#897)([73d6452](https://github.com/scbrown/quipu/commit/73d645228534363a2ed1ecb06eb13b9bb8bb993b))
- *(python)* Quipu-kg local library over the shared engine facade (#893)([d38abc6](https://github.com/scbrown/quipu/commit/d38abc6edefacb37cdd0cb79732bfc24b9734b88))
- *(merge)* One reconcile path: merge show/resolve, fork promote decisions, standard layout ( 1/3) (#899)([83c555e](https://github.com/scbrown/quipu/commit/83c555ea5f0d7bd7b126399b49e4976c4462bced))





### Fixed

- *(store)* Snapshot replace retracts the old label of a renamed node (#881)([e6aca8b](https://github.com/scbrown/quipu/commit/e6aca8be96cd4ca674aaf83c2d6c0dac1970dc81))
- *(sparql)* Propagate indeterminate dateTime errors through !=, ! and NOT IN (#882)([3209115](https://github.com/scbrown/quipu/commit/320911584accef69b8b530bdefc9d4632153514d))
- *(knot)* A snapshot key on an append write owns its facts (#883)([22a5833](https://github.com/scbrown/quipu/commit/22a58330f2e655a68d87e9bfe0326b33a5e8de02))
- *(sparql)* ORDER BY sorts temporals by value, totally (#884)([4f829da](https://github.com/scbrown/quipu/commit/4f829daf6c5e11ba0fe78c82194f75c9bdaacb64))
- *(forks)* Promote by three-way merge over the fork's base (P0 data integrity) (#888)([4a7c565](https://github.com/scbrown/quipu/commit/4a7c565c21c9cb91fbe3097686709d603a3fb402))



### Bench

- Agent-run branches demo and benchmark, with a TerminusDB arm (#898)([a0b5e3d](https://github.com/scbrown/quipu/commit/a0b5e3d12ca8d14f05ad07279101027e53fe8e03))

### Perf

- *(sparql)* Reuse per-row scan statements in board aggregates (#885)([ef94a93](https://github.com/scbrown/quipu/commit/ef94a93578835e793b261dd6f3c2928ced6515f0))

## [0.16.4] - 2026-10-27

### Added

- *(cli)* Expose local attested-write signer operations (#862)([b305795](https://github.com/scbrown/quipu/commit/b3057958ab0a6e581d593b9a65e4f7c30d182cdf))
- *(replica)* GET /replica/ready says whether a follower may serve in its primary's place (#854)([c015325](https://github.com/scbrown/quipu/commit/c01532521c073e95ac492d1674be02fbcad96b91))
- *(reads)* Enforce owner-local grants with bounded scoped views (#867)([2f3805a](https://github.com/scbrown/quipu/commit/2f3805af0efe3ceed4a3af49ec8c44e6542fdb49))



### Fixed

- *(relay)* Authenticate upstream streams and challenges from a private file (#864)([f40f53f](https://github.com/scbrown/quipu/commit/f40f53f49217e84724daf30420c5cb49fedd9c2d))
- *(sparql)* Pin a read snapshot for each query (#873)([8b4e383](https://github.com/scbrown/quipu/commit/8b4e383586147d344a8e20997903ad8166ff2c6f))

### Miscellaneous

- *(conformance)* Re-derive ledgers at 268641e4 (#863)([0d0b769](https://github.com/scbrown/quipu/commit/0d0b769d7311304583de2815c8f35b8e480b1991))
- *(conformance)* Re-derive ledgers at b3057958 (#866)([ed28f6e](https://github.com/scbrown/quipu/commit/ed28f6e51d68a4a1717ca322b8557e7fc7615a67))
- *(conformance)* Re-derive ledgers at c0153252 (#869)([7247da4](https://github.com/scbrown/quipu/commit/7247da4aa08e596d8563ea29dc090a3d36f6facb))
- *(conformance)* Re-derive ledgers at 2f3805af (#870)([e4ede32](https://github.com/scbrown/quipu/commit/e4ede323402cfcb0068d613d95d3fc4acd5f712e))
- *(conformance)* Re-derive ledgers at b70d1e4d (#877)([79bda9b](https://github.com/scbrown/quipu/commit/79bda9b3838ad5a9d077bb45483d8f4dc2177330))

### Testing

- *(sparql)* Separate volatile NOW from plan parity (#875)([b70d1e4](https://github.com/scbrown/quipu/commit/b70d1e4dafc53d9c196d192ea03bc4b5a688f3fc))

## [0.16.3] - 2026-10-25

### Added

- *(feed)* GET /feed/ws, the change and event feeds over one WebSocket (xdvg.2 step 3) (#826)([a7c5c9e](https://github.com/scbrown/quipu/commit/a7c5c9ecea44d4f1b119bf14e6b119c4daebc4e8))
- *(replicate)* The scoped replication stream and its freshness challenge (#817)([9f24238](https://github.com/scbrown/quipu/commit/9f242389690bc707d21b9854469ad6fc86edaa91))
- *(server)* Serve attested writes over HTTP, off by default (#845)([4cd9e48](https://github.com/scbrown/quipu/commit/4cd9e48d913e0312553de18114e585dbfc686d4a))
- *(follow)* Quipu follow keeps a read-only follower current; replicas state staleness (#843)([0e80184](https://github.com/scbrown/quipu/commit/0e801841214b01432a44f2a9a57a38f714fb6841))
- *(relay)* A replica serves its children, one upstream stream per relay (s24.2 S4) (#828)([4ebcec3](https://github.com/scbrown/quipu/commit/4ebcec322332e51b7d484bbb40e1454e84dcc47e))

### Documentation

- Restore Quipu README diagrams and first success (#856)([e4c5301](https://github.com/scbrown/quipu/commit/e4c5301a89b562d13518de5ad0d5c1560cc8f622))

### Fixed

- *(capture)* Require derived structured provenance in guidance (#850)([ffeba5d](https://github.com/scbrown/quipu/commit/ffeba5de5080fabde50aebf70ded764733367c69))
- *(shacl)* Scope referenced types to explicit application datasets (#857)([cc33128](https://github.com/scbrown/quipu/commit/cc33128f442b608da087973a9814ce4274323e4d))



### Testing

- *(perf)* Gate the Brief closes and gate-edge panels (#842)([f8ec77e](https://github.com/scbrown/quipu/commit/f8ec77e4fbb8ceaf44ec0c6fbe3fb8a266128ed7))

### Perf

- *(sparql)* Probe only the survivors an ORDER BY LIMIT can return (#838)([5b04818](https://github.com/scbrown/quipu/commit/5b04818d9ca2df4f0aa822d6b7ab275f9f1b0590))
- *(sparql)* Decline a filtered BGP before counting its driver (#840)([351c15c](https://github.com/scbrown/quipu/commit/351c15c7b0fcc47d5834fdcae1c01a1d8235b494))
- *(resolution)* Bounded exact Jaro and lazy IRI lookup, about 5x faster episode resolution with identical hints (#849)([bd94a6c](https://github.com/scbrown/quipu/commit/bd94a6cf6de23f0000694c1c236c030acb6a6b2c))
- *(sparql)* Batch owners denser than one window instead of probing each (#852)([ce63a43](https://github.com/scbrown/quipu/commit/ce63a4356dfb2e4449fc190e9ccb840d6ff05c02))

## [0.16.2] - 2026-10-25

### Added

- *(promote)* Dry-run a subject move and warn before it retracts target facts (#747)([b3b70f1](https://github.com/scbrown/quipu/commit/b3b70f1f255fb89aa86ea618cebce6d64c0765d7))
- *(projections)* Until, two-dimension day buckets, a rows cursor, presence columns (#800)([186565a](https://github.com/scbrown/quipu/commit/186565af20cf0fba623e9f177420b350a10df639))
- *(events)* Semantic events for registered named graphs, with a graph filter (#784)([8379cc9](https://github.com/scbrown/quipu/commit/8379cc9eac3dc481eac2690ffc4218063db9b1df))
- *(changes)* Name the source store and log epoch on every page (#789)([3b1cf19](https://github.com/scbrown/quipu/commit/3b1cf1980af2b1357f5c5b4d2d8efc984c4428fa))
- *(deck)* Operator CLI to configure, enroll, enable and revoke (#794)([6666c1e](https://github.com/scbrown/quipu/commit/6666c1e85836a7073ea94a437803883b50b4e537))
- *(applier)* The shared applier, slice 1: a replica from the shipped feed (#796)([4b2372a](https://github.com/scbrown/quipu/commit/4b2372a05d1481cc2201b8b2a5edbfbcd97aeaf6))
- *(asof-share)* Cut a replica bootstrap at one transaction (#805)([2733fef](https://github.com/scbrown/quipu/commit/2733fefb4ea835b95dd16306e0e53018901dac3f))
- *(bindings)* A replica through the binding facade and the browser Database (#798)([d68a89a](https://github.com/scbrown/quipu/commit/d68a89a35b9a64eed057b9f5a126df032c80b00c))
- *(applier)* Slice 2, a replica bootstrapped from an as-of share (#803)([bb9254c](https://github.com/scbrown/quipu/commit/bb9254c249fccc64ca3f2168a870f00c4f8430f5))
- *(store)* Attested writes, a generic default-off signed-write primitive (#819)([7c9a80d](https://github.com/scbrown/quipu/commit/7c9a80d54c3ac457e78f40f53a126261f3b5a26a))
- *(attestation)* One canonical signed-request check and an opaque VerifiedWrite (#820)([9fc5294](https://github.com/scbrown/quipu/commit/9fc5294126fb086be413777317fde52910122a4d))
- *(feed)* One shared reader behind the change stream (event-push §2) (#821)([da5a150](https://github.com/scbrown/quipu/commit/da5a150b1d4173c144311bb1ec480a016600f03c))
- *(asof-share)* Carry frozen graphs; frozen rows carry the freeze tx (s24.1.1) (#831)([44d11a0](https://github.com/scbrown/quipu/commit/44d11a0a8540b13e5a2e874c281e161f7acf95d4))
- *(attest)* Per-session require-v2 refuses a binding's v1 writes (#824)([ac5b7e1](https://github.com/scbrown/quipu/commit/ac5b7e11885f7d9a4cd46fbd52a1300d53103ae7))
- *(applier)* Slice 3a, stream sessions, signed coverage and the freshness challenge (#816)([72d2e29](https://github.com/scbrown/quipu/commit/72d2e2992dd3fdadfdd27aecbce37f273a6cd1f9))

### Documentation

- Synchronize the canonical stack overview (#773)([d7ccd4a](https://github.com/scbrown/quipu/commit/d7ccd4a2e123132e854c5be4292bc27fca22a105))
- *(delivery)* Document emitter support from the shared catalog (#825)([8e95a04](https://github.com/scbrown/quipu/commit/8e95a042142f9791df6d2a6a4d4198758eaf6855))

### Fixed

- *(mcp)* Publish the image and registry entry under intigraph (#774)([af45220](https://github.com/scbrown/quipu/commit/af452206a37997f31c4d6141b09aab45c717ca33))
- *(read-model)* Reuse a recent "too big" affordability count (#781)([bdd3b6e](https://github.com/scbrown/quipu/commit/bdd3b6e2334fb07b409eec530f7bf3d441fac51d))
- *(changes)* Carry valid time and byte bodies so a feed replica equals its source (#780)([b8ebe7e](https://github.com/scbrown/quipu/commit/b8ebe7e365ae07665c4f55a033e01c99b88132d7))
- *(owl)* Write a retract row when a functional value is superseded (#787)([472faae](https://github.com/scbrown/quipu/commit/472faae212c932bcba5fa1ef543093dfa19c3caf))
- *(stream)* Send an oversized transaction as parts instead of ending the stream (#788)([ff81361](https://github.com/scbrown/quipu/commit/ff81361f186081f5d6a52fb78d95dd2174a47503))
- *(freeze)* Mint a new log epoch when freeze or thaw changes served history (#785)([e3ea365](https://github.com/scbrown/quipu/commit/e3ea3658626bcacc1502f7d494e406b599817840))
- *(shapes)* Ship deployment classification with each source revision (#786)([2058b2d](https://github.com/scbrown/quipu/commit/2058b2d792b23a26e39ed983b9e992d295447366))
- *(api)* Include truncation metadata in named-query responses (#832)([5fd4710](https://github.com/scbrown/quipu/commit/5fd471013b35e1281a4a8269b875afbb04caed5b))
- *(query)* A failed query keeps its shape in the request log (#834)([d63e3f0](https://github.com/scbrown/quipu/commit/d63e3f07d1366267658fa398abd506590bfe03c3))



### Testing

- *(attestation)* Write-v2 receiver controls end to end (#823)([d6c403c](https://github.com/scbrown/quipu/commit/d6c403c2d16f31aacf4e9aa37e2b1ca1d6874fee))

### Perf

- *(changes)* Page a graph-filtered feed in commit order (#776)([ec08d9f](https://github.com/scbrown/quipu/commit/ec08d9fd89c40beb3858e4576162548e8954593b))
- *(read-model)* Bind-join a pattern when the rows so far are fewer than its facts (#782)([8d62e33](https://github.com/scbrown/quipu/commit/8d62e3325dddf52332ea395a865482a8016c7fd1))

## [0.16.1] - 2026-10-23

### Added

- *(promote)* Move a staged share's subjects into a target named graph (#744)([c845885](https://github.com/scbrown/quipu/commit/c845885b2cda5aa35ba91dafc0ec4206388dcabf))
- *(store)* Write-maintained current-state projections (#734)([4ecff41](https://github.com/scbrown/quipu/commit/4ecff41b74b5ea062a3585c5298510e99bfa6e6b))
- Ship repository-owned pointer knowledge corpus (#695)([5fb93a0](https://github.com/scbrown/quipu/commit/5fb93a0fcf78def453d6094c8cde864743de82bc))
- *(projections)* Filter aggregates by column values (#753)([f37ad16](https://github.com/scbrown/quipu/commit/f37ad16a655fde8ece165c67c6e2d2dd8d67b1fb))
- *(projections)* List rows and answer several graphs from one snapshot (#757)([1371837](https://github.com/scbrown/quipu/commit/13718374aa84ce7e0e1d39e124a01402c1795e25))
- *(metrics)* Record writer store time and write-gate phase timing (#756)([05815c7](https://github.com/scbrown/quipu/commit/05815c72ca7e8ac02c548e1b5307cc73eb94c0e1))
- Stable entity namespaces and audience-bound sharing (#693)([66acca0](https://github.com/scbrown/quipu/commit/66acca03dda7cbe8e636804a9efa44dfa1a35d3a))



### Documentation

- Separate installation removal examples and agent setup (#721)([ff77bdb](https://github.com/scbrown/quipu/commit/ff77bdb96156e48dd30ff586132eb978fe00180e))
- Repoint user-facing Quipu links to intigraph (#761)([5cf9521](https://github.com/scbrown/quipu/commit/5cf95213fcd515fe9ffa792f26915d968725e098))

### Fixed

- *(shacl)* Make split_shapes_by_policy literal-aware ( C7) (#726)([d66142d](https://github.com/scbrown/quipu/commit/d66142d417a185597415010b4669e998bea27c6c))
- *(import)* Resolve off the writer, once per share, under a deadline (#736)([a7560dd](https://github.com/scbrown/quipu/commit/a7560dddbf1e1412ab9cf4b85d2c174cabab99a6))
- *(shacl)* Repair stored properties for sh:targetObjectsOf focuses ( C1) (#727)([4f3f549](https://github.com/scbrown/quipu/commit/4f3f5493d347d97e9a0470faa8c5c1c087d68da6))
- *(shapes)* Scope repository documents and isolate count debt (#725)([0375612](https://github.com/scbrown/quipu/commit/037561264849f8179ddcc2d90e26186b5967d1a7))
- *(sparql)* Compare xsd:dateTime, date and time by value in FILTER (#740)([67584f7](https://github.com/scbrown/quipu/commit/67584f7f707f5c715d997fb0a924374afc1f068a))
- *(store)* Keep a composed graph's local copy after a GRAPH ?g query (#750)([276d015](https://github.com/scbrown/quipu/commit/276d01504da4b9733c7c1d296d1797e58dc6519a))
- *(shacl)* Admit exact pre-existing debt on reused nodes; judge required-path deletes (#751)([e997b5b](https://github.com/scbrown/quipu/commit/e997b5bb8eeee7dd5b0694616c9acf62a65d0423))
- *(shacl)* Validate a write to a graph with no history in batch (#743)([deb439d](https://github.com/scbrown/quipu/commit/deb439dd2faa5e5faf7e022c6ba49a9e0818491b))
- *(shacl)* Attribute validation messages to their source shapes (#746)([0766ee9](https://github.com/scbrown/quipu/commit/0766ee9eb80787cfbb32cf9e497631c1446c2409))
- *(shacl)* Refuse recursive shape graphs (#731)([280b90f](https://github.com/scbrown/quipu/commit/280b90f065d5a341fb11e575e1f9ac0f7267e5d3))
- *(cli)* Make help and usage errors store-free (successor to #714) (#729)([2f4b416](https://github.com/scbrown/quipu/commit/2f4b4160bd57959de83b06071ce56322fe072c70))



### Testing

- *(perf)* Ratchet string filters under mixed load (#738)([2dd887d](https://github.com/scbrown/quipu/commit/2dd887d849f842814b403bfdcbe8c5d1447db677))

### Perf

- *(sparql)* Drive a filtered BGP from the pattern its FILTER can judge (#733)([45b2333](https://github.com/scbrown/quipu/commit/45b2333e6f8a8d637e58916cb9e0fa07321560ea))
- *(sparql)* Keep unattached fast paths for queries that read no attached graph (#748)([86a25be](https://github.com/scbrown/quipu/commit/86a25beede2e5e963e27550eabc2f62f58ff39c4))
- *(store)* Index current facts by graph and entity (#754)([27ff700](https://github.com/scbrown/quipu/commit/27ff700d531dd379a02f30eade6287e9f03771f6))

## [0.16.0] - 2026-10-22

### Added

- Add bounded registered graph metadata lookup (#689)([ccbf48b](https://github.com/scbrown/quipu/commit/ccbf48b4ef4ec8558305fdee4932d63c14258b8e))
- *(embedding)* Index native writes and imports by default (#691)([1fdea50](https://github.com/scbrown/quipu/commit/1fdea5029b9eab7e259c50a27b458dbdd5c37b28))
- *(server)* Serve the decision deck over HTTP, off by default (#701)([9e24565](https://github.com/scbrown/quipu/commit/9e24565f426a7ec902c11a897b2dbe55b1d43f6a))
- *(acquisition)* Metadata-only eligibility observation (#704)([0638e63](https://github.com/scbrown/quipu/commit/0638e6381063132d94f5f5ab18763b56c575aafa))
- *(replica)* Compare portable provider closure receipts (#703)([20638f8](https://github.com/scbrown/quipu/commit/20638f8a439cd92ad83ac798e4ae906b56483d39))
- *(install)* Add verified installer and concise stack guide (#696)([f3e82cb](https://github.com/scbrown/quipu/commit/f3e82cb139998b84c2b5766c7bae4add0067fbf5))
- *(server)* Default-off per-query SQLite statement totals (#702)([436a7d4](https://github.com/scbrown/quipu/commit/436a7d415e63a98d6f588deb403c16652fd79887))
- *(metrics)* Expose in-flight requests and oldest write age (#609)([c010923](https://github.com/scbrown/quipu/commit/c01092389851f01053aeac2041167661366cbecf))
- Require enrolled session keys with narrow onboarding reads (#687)([963fc16](https://github.com/scbrown/quipu/commit/963fc163b6f208c183830981a04419de752bde82))
- *(server)* Re-land session-key auth (#687) with declared identity checked only when keys are required (#712)([9b78ab2](https://github.com/scbrown/quipu/commit/9b78ab21bbd9b66da785694a95a8c23f59f4fcc9))
- *(acquisition)* Bounded physical scope measurement (#705)([462268c](https://github.com/scbrown/quipu/commit/462268cc605a096eacbe1feb93690c41627ae481))
- *(skills)* Define opt-in pinned catalogue shapes (#717)([c98f18a](https://github.com/scbrown/quipu/commit/c98f18a4c37c4fb4baf66bef1d9600cfd4e9a5a0))
- *(shacl)* [**breaking**] Validate writes against loaded shapes by default (#720)([9a2c879](https://github.com/scbrown/quipu/commit/9a2c8792071f17d7420cb0c91ec1c931a599b547))
- Render graph snapshots into owned local files (#559)([6dcba68](https://github.com/scbrown/quipu/commit/6dcba683af649e774e52bf1fd39133545efc6503))

### CI/CD

- *(shacl)* Required write-path conformance gate with a ratchet ledger (#707)([4ad5297](https://github.com/scbrown/quipu/commit/4ad5297c5acd45dca65c42d4899a7c5b5c4897d2))

### Documentation

- *(share)* [**breaking**] Document the public sharing API migration (#718)([2a13c38](https://github.com/scbrown/quipu/commit/2a13c38cd82d0b3653c8d835905f82074fb15115))
- Embed the repository pendant diagram in the README (#722)([89387d1](https://github.com/scbrown/quipu/commit/89387d1b9adc4d5d570ff748558ae0577ac4f84e))
- Clarify Bobbin and Yupana stack descriptions (#724)([f7707dc](https://github.com/scbrown/quipu/commit/f7707dc07dfe7cf4c99cc40a280281833062a2d4))
- Restore the centered README logo (#730)([9e79e98](https://github.com/scbrown/quipu/commit/9e79e98a1f268eaae5c4e932af82fe3c0fd337b4))
- *(paper-merge)* Remove Dolt Memory study (#728)([a7ad384](https://github.com/scbrown/quipu/commit/a7ad384e1129b3df79c55b6f9ce7cab6be09b4bf))

### Fixed

- *(server)* Retain finite native read operation declarations (#688)([201076a](https://github.com/scbrown/quipu/commit/201076aac71becdb429ce74539f21ec689a891d5))
- *(graph)* Exclude inferred companions before registration (#708)([630c980](https://github.com/scbrown/quipu/commit/630c9804719d0dd0bae169b9f8193b7aa23ffd2a))
- *(shacl)* Enforce maxCount across staged writes (#697)([0e89d72](https://github.com/scbrown/quipu/commit/0e89d729e254430806853ade78f9a7287de9e921))
- *(shacl)* Validate stored values when targets become applicable (#715)([063b48e](https://github.com/scbrown/quipu/commit/063b48e3507125de1dd4fc036cfbee11fafd1ec1))
- *(store)* Enforce SHACL admission for SET replacements (#699)([55e08b7](https://github.com/scbrown/quipu/commit/55e08b73181af575e5366aaf423e1da26f332bf7))
- *(shacl)* Judge value sets across writes, including through sh:node (supersedes #713) (#723)([9d55d37](https://github.com/scbrown/quipu/commit/9d55d37660cc685bbacfec15195a763e1911bb8f))
- *(shacl)* Own only the value-set verdicts a write can change (#732)([3f98f4e](https://github.com/scbrown/quipu/commit/3f98f4efb0f015aa59e35d100a6c80edb5ad7660))



### Reverted

- *(auth)* Restore the previous signed-write contract (#687)([730824e](https://github.com/scbrown/quipu/commit/730824e85297f7824c99ccdd0f36ecb0852f1962))

### Testing

- *(merge)* Add seeded load matrix for shipped reconnect paths (#694)([545cfa2](https://github.com/scbrown/quipu/commit/545cfa2350a6ef40877abbce8a89ab661b93192e))

### Perf

- *(sparql)* Probe a plain-BGP OPTIONAL once per left row (#698)([d86a48a](https://github.com/scbrown/quipu/commit/d86a48a9b6db8e8227c8d725a2754bc138a9b272))
- *(sparql)* Hydrate OPTIONALs only for the rows an ORDER BY LIMIT returns (#700)([6d15af4](https://github.com/scbrown/quipu/commit/6d15af4088450f4ca5e8329f762f6844d4c1e7c2))

## [0.15.0] - 2026-10-20

### Added

- *(compose)* A stable CURRENT pointer per repository for pendant autoload (#562)([36f4404](https://github.com/scbrown/quipu/commit/36f4404e224f345e8bccf002a7270d407af034f2))
- *(share)* Pendant pointer entries in the share manifest (#566)([7d7ecd3](https://github.com/scbrown/quipu/commit/7d7ecd3f4b6fa4017533fa7db0c6738e2c7e6ffb))
- *(search)* Keyword graph scope without named_graphs (#576)([a8fba15](https://github.com/scbrown/quipu/commit/a8fba15fd59cdf3fa9afa46b67147bab20dbda8e))
- *(mcp)* Expose portable graph workflows through native MCP (#570)([9e30f5d](https://github.com/scbrown/quipu/commit/9e30f5d2fc5f4f02529108cfcd95e252e171cd87))
- *(metrics)* Count /query by declared X-Quipu-Agent (#571)([6da4e98](https://github.com/scbrown/quipu/commit/6da4e9840952dda1f294b6955e5f6875305f73e8))
- *(server)* Reserve an opt-in reader for bounded point queries (#586)([4cac484](https://github.com/scbrown/quipu/commit/4cac48482d1c1e3601eefefab2163f5ada283bce))
- *(server)* Correlate query work with request logs (#590)([9c75c7a](https://github.com/scbrown/quipu/commit/9c75c7a2f48a447dbacbb21c4d05154876951a3d))
- *(server)* Add opt-in admission timing to query logs (#597)([94d4807](https://github.com/scbrown/quipu/commit/94d4807e7ac66a07d8a0119e8c49720113d3b6b6))
- *(cli)* `quipu validate --format json` emits the full result multiset (#596)([8170851](https://github.com/scbrown/quipu/commit/8170851c27eeb405ee1637704ca65634ae4c2c6c))
- *(cli)* Propose accept|reject names the approver instead of cli-user (#608)([65db3e3](https://github.com/scbrown/quipu/commit/65db3e3c49f4e16b188b7c6b1e895f1428187cac))
- Distinguish insufficient search context from ranked candidates (#620)([739c5f9](https://github.com/scbrown/quipu/commit/739c5f9d608c55233e423d5a32ded3529b1e6cc5))
- *(server)* Add writer-free read-only replica serving (#603)([ee35d83](https://github.com/scbrown/quipu/commit/ee35d837897bbfe75061234bad725427d851a37c))
- *(skills)* Build verified briefs inside hosted artifacts (#630)([b7068fd](https://github.com/scbrown/quipu/commit/b7068fdf6772d88e0f45dcdd63f156ef86abd1e4))
- *(pendant)* Add scoped CURRENT tombstone revocation (#627)([abb9e5a](https://github.com/scbrown/quipu/commit/abb9e5a1aa6b44dd43c9652a6cd0747e54a4fa2e))
- *(shapes)* Govern canonical Daily Brief rows (#656)([05c916c](https://github.com/scbrown/quipu/commit/05c916c8c385101f7a9210954805e906c82b4bf3))
- *(pointers)* Resolve pinned packs lazily on native and wasm (#661)([ac5cae1](https://github.com/scbrown/quipu/commit/ac5cae1c12fb8aea33ac82f49b8b93965fc0ca13))
- *(store)* Add default-off native Decision Deck writer (#663)([577eb1f](https://github.com/scbrown/quipu/commit/577eb1fe30a19a1a6bcd8ae1ff1da6aa9563a552))
- *(server)* Retain bounded caller command attribution in request logs (#649)([d3ac17c](https://github.com/scbrown/quipu/commit/d3ac17c6e3f705a0bbb7846cc94b18bcdb0727d7))
- *(graph)* Stable labeled communities and explorer companions (#632)([4382118](https://github.com/scbrown/quipu/commit/4382118d48f8ac74944d4810e3cce9b3a9698253))
- *(server)* Add opt-in read processes with one memory budget (#641)([0eaf25f](https://github.com/scbrown/quipu/commit/0eaf25f8e0fe6fe8b0164cf76e3a90dba8000e70))
- *(shapes)* Govern episode provenance activities (#674)([c097698](https://github.com/scbrown/quipu/commit/c097698abae04507e7c0c4102ea17752fcc5f724))
- *(server)* Add an unarmed one-shot query specimen capture (#648)([a2def46](https://github.com/scbrown/quipu/commit/a2def46f3896e9a0dba9f5f83e8bc82d5b43c638))
- *(profiles)* Add pinned static HTTP candidate (#675)([6e7d40c](https://github.com/scbrown/quipu/commit/6e7d40c23a46df4663dd852766a6693a16c6323b))
- *(rules)* Add explicit-support answers and retained judgments (#676)([5e5967a](https://github.com/scbrown/quipu/commit/5e5967a907fc1d89cddc926e364a3c88b05d17ca))
- *(sparql)* Spill full sorts and bound LIMIT keys (#639)([bd12b84](https://github.com/scbrown/quipu/commit/bd12b84eea1249663327e8071f9d8376fea7ecb8))
- *(pointers)* Admit endpoint SERVICE through Caboodle trust (#664)([900e103](https://github.com/scbrown/quipu/commit/900e1030ad4245c60c4bbc0ca315a397d3b269df))
- *(memory)* Add versioned file transport with bound owner writes (#678)([2703c81](https://github.com/scbrown/quipu/commit/2703c818217452e4a27d19d5787f7184e2b01b41))
- *(rules)* Isolate governed historical evaluation (#672)([5879d2a](https://github.com/scbrown/quipu/commit/5879d2a2777e39b2fe2fd56637510a448019f2ef))
- *(search)* [**breaking**] Search registered graphs with stored defaults and exclusions (#677)([a7510ca](https://github.com/scbrown/quipu/commit/a7510ca8ea23605b395f164b8bd56dd3de7c26ac))
- *(wasm)* Expose governed writes and entity history (#680)([533c969](https://github.com/scbrown/quipu/commit/533c96938232987f5706cc54af99a8ae0c821f29))
- *(bindings)* Add a shared governed memory engine (#682)([de6b675](https://github.com/scbrown/quipu/commit/de6b675a1aa33f499de943c8d317020f20324723))
- *(shapes)* Audit propagation through existing CI entrypoint (#681)([b02bef0](https://github.com/scbrown/quipu/commit/b02bef04aed7f100ab8a27b049eb8ec009e2a750))



### Documentation

- Replace the README cast with an agent + live graph demo (#558)([69f13ef](https://github.com/scbrown/quipu/commit/69f13ef3ad0834f72b5c66b6bb4568574190d6e3))
- Include shantytown in the shared Quipu stack (#564)([ee4e253](https://github.com/scbrown/quipu/commit/ee4e2538890324490d5ea2df122aeb270cdf8baf))
- Install from the signed apt repository (#645)([979f528](https://github.com/scbrown/quipu/commit/979f52884e2d73620223fe3ce262e2945774984b))
- *(readme)* Run-anywhere and sharing sections with diagrams (#638)([0a20f0a](https://github.com/scbrown/quipu/commit/0a20f0a1363e2fa628b19e6c256c6c4060067566))

### Fixed

- *(sparql)* Stop silent standard-result truncation and order IRIs lexically (#563)([1e7950c](https://github.com/scbrown/quipu/commit/1e7950cf9490485a4c2d56ef8c77eb6df581c083))
- *(episode)* Resolve /episode off the writer, revalidate under it (#569)([f13fc1b](https://github.com/scbrown/quipu/commit/f13fc1bf1dc938a703a85e7f6bac2519392d5fbe))
- *(shacl)* Target data graph subclasses without materializing types (#578)([b6032dd](https://github.com/scbrown/quipu/commit/b6032dd117050198ccc6b1f1d44271cb9f69ab65))
- *(conformance)* An update case whose server never becomes ready is a case error (#591)([5a83391](https://github.com/scbrown/quipu/commit/5a83391893fdb8c5ed350c3eeed2bc9a9debc7bc))
- *(ci)* Rederive conformance for code-changing reverts (#619)([e2c022f](https://github.com/scbrown/quipu/commit/e2c022f9949280aec97bc415193b8303a1a8410a))
- *(server)* Bound episode resolution concurrency and batch deadlines (#626)([be9f52b](https://github.com/scbrown/quipu/commit/be9f52b40b5801450a1c323cb8eecb92b3bf96ca))
- *(hook)* Require authenticated session capture guidance (#624)([cb03508](https://github.com/scbrown/quipu/commit/cb0350800ebf8f5dffae1a8ac994159ea552762f))
- *(server)* Permit browser usage attribution headers (#659)([0cb0694](https://github.com/scbrown/quipu/commit/0cb06945e5f43104cbd4dd7a6301426ab243bc24))
- *(merge)* Bind reviewed decisions to their slots (#658)([4cecbb9](https://github.com/scbrown/quipu/commit/4cecbb9dabf3d2f5195bf659b401cffa564e70fd))
- Distinguish non-pack fixtures during pendant history replay (#631)([e4085cb](https://github.com/scbrown/quipu/commit/e4085cbab8121af6132b5ec590f040923be93036))
- *(graph)* Revert community persistence pending shape catalogue integration (#673)([9731954](https://github.com/scbrown/quipu/commit/9731954385ad3969a5d8d24ec0a0e8eff9e4398b))
- *(snapshot)* Cancel accepted promotions before commit (#644)([8abccbc](https://github.com/scbrown/quipu/commit/8abccbcaa370683ddcda9a5d99a75268226e9e12))

### Miscellaneous

- *(conformance)* Re-derive ledgers at 36f4404e (#567)([5fd07d2](https://github.com/scbrown/quipu/commit/5fd07d21dfbec0f29fce54af86ae4fb8f02739a0))
- *(conformance)* Re-derive ledgers at f13fc1bf (#575)([93956f0](https://github.com/scbrown/quipu/commit/93956f03edc1c6e01d776c39909a3e364f0a83de))
- *(conformance)* Re-derive ledgers at 6da4e984 (#585)([26e791e](https://github.com/scbrown/quipu/commit/26e791ec2cad0077073d6e37a6d6cae2cb859c16))
- *(conformance)* Re-derive ledgers at 8170851c (#600)([4d1dcfe](https://github.com/scbrown/quipu/commit/4d1dcfe79d74b5c309a45800c8b3cc0a749c79d1))
- *(conformance)* Re-derive ledgers at b7253fd2 (#604)([459b598](https://github.com/scbrown/quipu/commit/459b598602d9ff3bbd69fb9c41382ef35faf7d40))
- *(conformance)* Re-derive ledgers at fc6d989e (#610)([453845a](https://github.com/scbrown/quipu/commit/453845adccd9a6c3ce56950a21ffa3feb8420a1f))
- *(fixtures)* Neutralize two internal host names in fixtures, tests and docs (#607)([76363d9](https://github.com/scbrown/quipu/commit/76363d92e7febef6f278e65ed20f805c1900e0d0))
- *(conformance)* Re-derive ledgers at 613c0734 (#671)([3468596](https://github.com/scbrown/quipu/commit/3468596470cae5a51eb07377fb6efade78b3ccb0))

### Reverted

- *(sparql)* Roll back alias snapshot optimization (#618)([19d2765](https://github.com/scbrown/quipu/commit/19d2765ebda0618744a900e88318380d2d84bd97))

### Perf

- *(sparql)* Evaluate OPTIONAL with a keyed probe instead of an L x R scan (#577)([8676935](https://github.com/scbrown/quipu/commit/8676935f431ec5db54d3ead4f66bfc307b56f1a0))
- Add explicit substring projection for bounded full-field search (#584)([257f502](https://github.com/scbrown/quipu/commit/257f502a43b17f5a7e728b6760fbd9ced39e8f90))
- *(sparql)* Lazily deduplicate explicitly limited triple scans (#593)([1a0fc25](https://github.com/scbrown/quipu/commit/1a0fc2544599ab207c8db52e1715163b3c1185a5))
- *(sparql)* Bind nested guards to existing join variables (#602)([b7253fd](https://github.com/scbrown/quipu/commit/b7253fd247abcafe3900ca7206fbf30480e6a854))
- *(sparql)* Batch dense owner status guards (#606)([fc6d989](https://github.com/scbrown/quipu/commit/fc6d989ef102527126c3dd85a4cbe834d3589694))
- *(sparql)* Bound repeated alias snapshot work (#612)([91aae71](https://github.com/scbrown/quipu/commit/91aae714475b4eed4be43b91da0930c5a89accc2))
- *(sparql)* Bound fixed-graph presence subqueries (#654)([8700bad](https://github.com/scbrown/quipu/commit/8700bad3965615da8a18a029a83df65602087682))
- *(sparql)* Deduplicate reference aggregates in linear time (#669)([613c073](https://github.com/scbrown/quipu/commit/613c07346c5aa0f3a03cacf14bc41609750384cd))
- *(resolve)* Cache labels with committed generation checks (#634)([f1de444](https://github.com/scbrown/quipu/commit/f1de444fbd3151f39161abe4544b94d7f1b69f42))
- *(sparql)* Prune graph name filters before evaluation (#635)([f673997](https://github.com/scbrown/quipu/commit/f6739976ba3433ee8bb0530f55aa3fa209351e88))

## [0.14.1] - 2026-10-15

### Fixed

- *(batch)* Land reviewed #550 #551 #552 #553 #555 (#557)([f22e463](https://github.com/scbrown/quipu/commit/f22e46343b5501325a2e80e4bb23bc3bac7f575a))

### Miscellaneous

- *(conformance)* Re-derive ledgers at 900cfae9 (#556)([d491b66](https://github.com/scbrown/quipu/commit/d491b666b19ac786dda6807b3fe5f9a325061417))

## [0.14.0] - 2026-10-14

### Added

- *(batch)* Land reviewed #532 #533 #534 #535 #537 #527 #513 #526 #542 (#544)([3392682](https://github.com/scbrown/quipu/commit/3392682256648f3ec088dd768b270a0097089a7a))
- *(explore)* Redesign workbench and carry reviewed public receiver policy (#483)([f5cd1bb](https://github.com/scbrown/quipu/commit/f5cd1bb38381696bc57b265380339607fb94f4e9))

### Documentation

- Share the canonical stack overview (#549)([0f23ef3](https://github.com/scbrown/quipu/commit/0f23ef3be3cc6ed32d62dacd4cf7c0986fc803bb))

### Fixed

- *(episode)* Stop resolution when the request budget expires (#536)([b465744](https://github.com/scbrown/quipu/commit/b4657449f9d2dbecee1a7260ef3d1ee300d7f17b))
- *(share)* Stamp pendant layouts and repair naming drift (#531)([97e8484](https://github.com/scbrown/quipu/commit/97e84848ab4977739280e4ce3f9f683e437733ba))

### Miscellaneous

- *(conformance)* Re-derive ledgers at ec3b707d (#530)([16df215](https://github.com/scbrown/quipu/commit/16df215ad1acc220c661a8e76c14a6867a679acf))
- *(conformance)* Re-derive ledgers at 97e84848 (#543)([0b0a1ad](https://github.com/scbrown/quipu/commit/0b0a1adbce4e5e4a8f0dbac1aa97e27a60b4cdba))
- *(conformance)* Re-derive ledgers at 33926822 (#545)([f49f728](https://github.com/scbrown/quipu/commit/f49f72849cc76df25fb4e3374cc2a7562e91a23e))
- *(conformance)* Re-derive ledgers at 9193dffa (#548)([809021a](https://github.com/scbrown/quipu/commit/809021afaeb9c7ad0e994a2a574789e1b4a71110))

### Perf

- *(batch)* Land reviewed #538 and #546 (#547)([9193dff](https://github.com/scbrown/quipu/commit/9193dffabc634422e63e0fcd39405f9167c87e6e))

## [0.13.0] - 2026-10-13

### Added

- *(install)* Provide qp as a supported Quipu command alias (#521)([ffa37b8](https://github.com/scbrown/quipu/commit/ffa37b8c155e491b58235a6847cdc81f22a7df05))
- *(wasm)* Enable SHACL, reasoning and lazy semantic search (#506)([34f85cf](https://github.com/scbrown/quipu/commit/34f85cf8433ea2e62e38c90478bb9a784778879e))

### Documentation

- Repair current install examples and rendered book links (#517)([738dad0](https://github.com/scbrown/quipu/commit/738dad0f534cf52a76ccd657032c1899e86e4a6a))
- *(research)* Add schema evolution and real-Dolt Memory merge studies (#528)([73e9ec7](https://github.com/scbrown/quipu/commit/73e9ec7cb52929ffbac720277761fb573efed663))

### Fixed

- *(query)* Narrow selective named-graph joins before scanning closed subjects (#508)([224f7ee](https://github.com/scbrown/quipu/commit/224f7eecc92b5a838245fa1aadc6b994496dfa57))
- *(reasoner)* Scope reactive callbacks to the committed graph (#509)([45bea07](https://github.com/scbrown/quipu/commit/45bea073064d4eb6ba61d8a0432d98a575d41570))
- *(sparql)* Retain selective joins with composed archives (#514)([c8c9d5b](https://github.com/scbrown/quipu/commit/c8c9d5b61dc0f868c8fe9d70695dabd272109ae0))
- Refuse ambiguous root graph requests (#524)([2222740](https://github.com/scbrown/quipu/commit/222274080ee90e10723d4995a9f14172ced582dd))

### Miscellaneous

- *(conformance)* Re-derive ledgers at 45bea073 (#512)([fe0face](https://github.com/scbrown/quipu/commit/fe0facebadc17247e1b711508a3e9a9fcfeb4848))
- *(conformance)* Re-derive ledgers at c8c9d5b6 (#516)([5a05e73](https://github.com/scbrown/quipu/commit/5a05e73dd9673e75a25a26f3ec3f0435e4924a1f))

### Perf

- *(sparql)* Avoid repeated dictionary binding in composed queries (#519)([4451889](https://github.com/scbrown/quipu/commit/44518894b37d14ae770b7754c0b6bee365562b3a))

## [0.12.1] - 2026-10-10

### Added

- *(stream)* Stream durable event and named-graph transaction feeds (#501)([abc4486](https://github.com/scbrown/quipu/commit/abc448626dcc33d313f3de9b4864c3b1bc12cb71))
- *(share)* Add fail-closed pack review reports and workflow (#502)([ee174b2](https://github.com/scbrown/quipu/commit/ee174b23476be30015e23a1f35c1c5c681dc3aff))
- *(import)* Record quarantine review lifecycle events (#480)([106a50d](https://github.com/scbrown/quipu/commit/106a50d714a3ccd354685dc459c8c69d3aa47078))



### Changed

- *(share)* Use pendant names and retain legacy pack reads (#503)([1ffd453](https://github.com/scbrown/quipu/commit/1ffd453b57e2657b83e9d88572063fa76e1243a7))





### Miscellaneous

- *(conformance)* Re-derive ledgers at dfc5da2b (#497)([f670536](https://github.com/scbrown/quipu/commit/f6705365e3b17f1d913c39adc556127b8c91d116))
- Release v0.12.1 (#500)([d7f8caf](https://github.com/scbrown/quipu/commit/d7f8cafef6840116b0f4a5152c9de5bd30b054c2))

## [0.12.0] - 2026-10-10

### Added

- *(search)* Graph-anchored search behind a default-off flag (#438)([badedd4](https://github.com/scbrown/quipu/commit/badedd41f369877b5dfcc1c599499adc5739cd64))
- *(merge)* Resolve conflicts with an emitted decisions file (#435)([ed911ec](https://github.com/scbrown/quipu/commit/ed911ec0550e7e9bd0a3f0369eeeffee0c1da799))
- *(metrics)* Count committed writes by declared provenance (#447)([d80817d](https://github.com/scbrown/quipu/commit/d80817d606519eded43003da52de916f092ce50b))
- *(hooks)* Quipu owns its session-capture hook: hook session-capture + hooks bundle|install|uninstall|status (#448)([03e0185](https://github.com/scbrown/quipu/commit/03e018575a57cb180d5b476b422cd20fcf6f1f88))
- *(search)* Transactional SQLite FTS5 keyword index (#449)([adc448c](https://github.com/scbrown/quipu/commit/adc448cd9ddf53ab9f6c82ed185b0c9b422e6581))
- *(shapes)* TextRule exemptions: exemptRepo, exemptLineMarker, and declare exemptPathRegex (#274)([a2bbd72](https://github.com/scbrown/quipu/commit/a2bbd727a512b08a93f10e27429c20a662333e2b))
- *(audit)* Detect committed changes that bypass path enforcement (#397)([6023a92](https://github.com/scbrown/quipu/commit/6023a920c79dde56f67949229fc4ec7e4196b941))
- *(sparql)* XSD casts, so xsd:integer(?x) and friends answer (#307)([f26f751](https://github.com/scbrown/quipu/commit/f26f751c2fe3d046bdf42c1a7b76d572cc7fa42c))
- *(search)* Opt-in graph scope for semantic and keyword search (#452)([398b553](https://github.com/scbrown/quipu/commit/398b55305e464dd338379fbefb00521517da8058))
- *(search)* Opt-in hybrid fusion with explain and snippets (#462)([3e7d6ec](https://github.com/scbrown/quipu/commit/3e7d6ec49de9442054a1d73a0cb75d8147ce63a6))
- *(shapes)* Define the verdict transaction link contract (#310)([81b3608](https://github.com/scbrown/quipu/commit/81b3608a501f455a2c5077b9c8904e998fa12850))
- *(governance)* Seal the whole decision with an RDFC-1.0 digest and a single-use nonce (#345)([3e2a6ae](https://github.com/scbrown/quipu/commit/3e2a6ae2c846cc53b929428b4aad157fa8ed232c))
- *(share)* Commit the project graph under .quipu/graph; one-command load (#360)([7b8958b](https://github.com/scbrown/quipu/commit/7b8958b716f3ac5ec692c67ae7adb9ec4583964a))
- *(attest)* Quipu-write-v2 binds the receiving store as audience (#388)([9a93c54](https://github.com/scbrown/quipu/commit/9a93c54d8d71d638f79eb63ed12a9fb55bc1482d))
- *(search)* Compose anchored semantic keyword and hybrid ranking (#468)([91555e8](https://github.com/scbrown/quipu/commit/91555e8c09b7bd1a6567af4f87b7dda159f67c89))
- *(query)* Traverse from bounded fused search seeds (#482)([1d32c0d](https://github.com/scbrown/quipu/commit/1d32c0df13fba9c9a3ee3c35675d32d437c88587))
- *(governance)* Denial quarantine — refusals re-derive as of their transaction (GS6) (#312)([6a0e83c](https://github.com/scbrown/quipu/commit/6a0e83c97be486cb8efd6a3fac565cd2908e71a2))
- *(governance)* Human trust root; registry amendments need an enrolled human key (S3) (#350)([39cb4e3](https://github.com/scbrown/quipu/commit/39cb4e3416246928200c419a59ef77a98374a751))
- *(audit)* Replay committed policies without duplicate merge findings (#399)([d4f0ce6](https://github.com/scbrown/quipu/commit/d4f0ce67041d32a3c01236942081617e4f85a98a))
- *(metrics)* Expose bounded caller latency histograms and finer buckets (#401)([47a6ea3](https://github.com/scbrown/quipu/commit/47a6ea3540aa6e965082507ffd629286530db140))
- *(server)* Trace phases and thread IO for slow searches (#458)([808f228](https://github.com/scbrown/quipu/commit/808f22836790a8831324d0e045e3a1a967bf90ec))
- *(search)* Add explicit structured query and JSON filters (#473)([f0de59f](https://github.com/scbrown/quipu/commit/f0de59f3ec9da7becb2853214a5da8cbc8580f58))
- *(transport)* Add bounded dictionary Turtle graph transport (#490)([e644f10](https://github.com/scbrown/quipu/commit/e644f10bf3e2dd6f84e6aed1fefc8fd3800f307b))
- *(bench)* Add agent census benchmark across models tasks and seeds (#383)([ecda091](https://github.com/scbrown/quipu/commit/ecda091b04e76ef7b86793bd22895f212aa8ab23))

### CI/CD

- Gate string-filter query performance on a 2.1M-triple fixture (#467)([fd3a029](https://github.com/scbrown/quipu/commit/fd3a029a69d7e569dab9fb07261ae2bb1a36d995))

### Documentation

- Make share -> import -> promote the obvious bulk-load path (#436)([467ed2e](https://github.com/scbrown/quipu/commit/467ed2ebc03eba3803a0455ab4968c94d71312f5))
- README conformance line matches the report; drop "zero dependencies" (#440)([161ce06](https://github.com/scbrown/quipu/commit/161ce061d40f4112ae689abdd96f734200567a9b))
- *(auth)* Explain credential issuance and client token provisioning (#308)([e08e9b4](https://github.com/scbrown/quipu/commit/e08e9b4e5d987546dc8c77df1ed380c83998d8d9))
- Disclose literal identity loss and preservation contract (#313)([bdda63b](https://github.com/scbrown/quipu/commit/bdda63b28bf8dc3c8c51cc620b1e6676f092d04f))
- *(paper)* Report negative Jev alias-resolution findings (#327)([2344938](https://github.com/scbrown/quipu/commit/234493859007103e3ae3322798f0562f0933f9b3))
- Describe current installs, native MCP and inference behavior (#439)([68199f1](https://github.com/scbrown/quipu/commit/68199f1ba82c405c6939d107701aa8d99896c89f))
- *(conformance)* Name non-passing SPARQL 1.0 cases (#469)([7c10e26](https://github.com/scbrown/quipu/commit/7c10e26fc87ea5b4406d1d9767a9444b54d31970))
- *(conformance)* Record measured MIN term discrepancy with disclosure (#492)([9002821](https://github.com/scbrown/quipu/commit/9002821cab5c6285520c6fb0146efe99e262bca2))
- *(conformance)* Publish actual current-source derivation and repair heading spacing (#494)([b353bc2](https://github.com/scbrown/quipu/commit/b353bc2eb733966aa692bd6f0d33691d19720eee))

### Fixed

- *(export)* Refuse unrecognised fields instead of exporting ROOT (#334)([8571911](https://github.com/scbrown/quipu/commit/8571911b33e078af107491d7d994951ec3a42f6d))
- *(server)* Use jemalloc as quipu-server's allocator (#446)([214680a](https://github.com/scbrown/quipu/commit/214680aff54c0ad30f7d146229e76e51e3e53312))
- *(update)* Instantiate a constant DELETE/INSERT template once, not per solution (#455)([1aa8de7](https://github.com/scbrown/quipu/commit/1aa8de71c9b083e315120953d64aae8d15948097))
- *(update)* Enforce the vocabulary gate and SHACL on what a SPARQL update asserts, as /knot does (#422)([483cab8](https://github.com/scbrown/quipu/commit/483cab892acce6b06cb0f69b71d2ad137b78f5d8))
- *(update)* Bound the whole-store copy an unsliceable update needs (#460)([a0c9b71](https://github.com/scbrown/quipu/commit/a0c9b714c523591d272081e2731c7d9fa6365083))
- *(metrics)* Attribute authentication refusals and clarify provisioning (#457)([4bfed20](https://github.com/scbrown/quipu/commit/4bfed20aa28a9a0d1f3ee69c2653442bf09cbfa4))
- *(owl)* Derive scheduled closure outside the writer lock (#297)([d8b6757](https://github.com/scbrown/quipu/commit/d8b6757c379c31840aef1105bcd9cb0e2b8122a6))
- *(observability)* Record request peers and provenance gaps (#484)([addcc33](https://github.com/scbrown/quipu/commit/addcc3376a90c9f5a10db0d5fe5dde4a88f96152))
- *(governance)* Read a hardware verdict's signCount strictly before its own tx (#393)([e2c88b0](https://github.com/scbrown/quipu/commit/e2c88b020985197f8f779a25e6c443a5cb990d9c))
- *(mcp)* Decided_by is required on accept/reject; the schema claimed a default (#442)([762ac78](https://github.com/scbrown/quipu/commit/762ac788c15841c2888498a161d47fbb9de939c1))
- Stream exact count groups and narrow plain-property absence projection (#470)([5e11f03](https://github.com/scbrown/quipu/commit/5e11f03afa8c048c36af7807b5011018201171f0))
- Test policy pending post-state and document SHACL validation scope (#472)([e35669d](https://github.com/scbrown/quipu/commit/e35669de77d8ccf1595542b3c8de91480f177a74))
- *(pack)* Prepare compatibility for receiver import review state (#479)([ef5556f](https://github.com/scbrown/quipu/commit/ef5556f24b5aa361e71761014bbdd616fb115a43))
- *(shacl)* Separate snapshot admission from strict validation (#481)([f03f7c1](https://github.com/scbrown/quipu/commit/f03f7c146281cd372eacff37a0600ba1b68313f8))
- *(server)* Distinguish unrun queued writes from query timeouts (#474)([e843a75](https://github.com/scbrown/quipu/commit/e843a75ed9441c705d604f40f6ff56c95b87815f))
- *(server)* Account for abandoned HTTP request futures (#477)([3772179](https://github.com/scbrown/quipu/commit/37721793fad383fdb9cd35fb57aa7c424173810c))
- *(rdf)* Preserve literal lexical identity across legacy encodings (#320)([91233c4](https://github.com/scbrown/quipu/commit/91233c4bd893721f24cf245b4cd587510f437e4f))
- *(search)* Rank scoped SQLite candidates before top-K (#488)([575d035](https://github.com/scbrown/quipu/commit/575d035ddfe0c9b4ceb61c3d7cd72059eb13c294))
- *(sparql)* CONSTRUCT template blank nodes are fresh per solution (#309)([e8a82b2](https://github.com/scbrown/quipu/commit/e8a82b2980d1bed5049fede3dd8011873da2ab8c))
- *(provenance)* Govern episode references to existing work items (#329)([a404b89](https://github.com/scbrown/quipu/commit/a404b89698dbf5e0273ff5d3ca80932519364126))
- Repair main release, conformance and governance checks (#491)([dfa6663](https://github.com/scbrown/quipu/commit/dfa66635fd4ed6d5641292d5b7f79ed225b038e6))
- *(governance)* Preserve trust-root deduplication in Clippy-clean condition (#493)([f4e9834](https://github.com/scbrown/quipu/commit/f4e9834a25aa4b49fa4fbb1e689f23d80ae90d7b))

### Miscellaneous

- *(conformance)* Re-derive ledgers at 27699d22 (#437)([b1ba34b](https://github.com/scbrown/quipu/commit/b1ba34b53c1412b8f5f80e3ecceab432d1e93506))
- *(conformance)* Re-derive ledgers at 2842f09a (#443)([25cdb77](https://github.com/scbrown/quipu/commit/25cdb77c9e9fcb4d7f8793cb4d5a1640c0bc15e9))
- *(conformance)* Re-derive ledgers at 214680af (#451)([f2523a0](https://github.com/scbrown/quipu/commit/f2523a0f67405b578bfb78d010f75c9b88c96936))
- *(conformance)* Re-derive ledgers at 03e01857 (#453)([dd625a8](https://github.com/scbrown/quipu/commit/dd625a84c9236892be95f8f4040905342e60968d))
- *(conformance)* Re-derive ledgers at adc448cd (#454)([b81f3da](https://github.com/scbrown/quipu/commit/b81f3dacf636fc365d471bd11cb42b99b405e247))
- *(conformance)* Re-derive ledgers at 1aa8de71 (#456)([c901b2b](https://github.com/scbrown/quipu/commit/c901b2b55f90e1fd392d3dc86c1a50c4fbd7abb6))
- *(conformance)* Re-derive ledgers at 4bfed20a (#466)([83cdb96](https://github.com/scbrown/quipu/commit/83cdb961a3dbb69549d21be855c3cd66f42f5631))
- *(conformance)* Re-derive ledgers at d8b6757c (#486)([50ae3a7](https://github.com/scbrown/quipu/commit/50ae3a7c19389d1b472327005154791ad037be1f))
- *(conformance)* Re-derive ledgers at 6023a920 (#487)([6ec26c8](https://github.com/scbrown/quipu/commit/6ec26c807cb080bf5fdef2bcca2fb9267b4dfa05))

### Testing

- *(sparql)* Preserve typed join order and grouped metadata counts (#478)([4a588eb](https://github.com/scbrown/quipu/commit/4a588eba576da0ed452ff21e3222f57aa1c344f8))
- *(auth)* Scan compact graph handler in route census (#496)([dfc5da2](https://github.com/scbrown/quipu/commit/dfc5da2b16a767b2a749ee42973e546222d75b18))

### Perf

- *(sparql)* Push string FILTERs into the scan; cache compiled REGEX (#433)([2842f09](https://github.com/scbrown/quipu/commit/2842f09af7cd2f362302ae47ca559acb808a4773))
- *(sparql)* Group rows by moving them, with O(1) group lookup (#459)([a926db3](https://github.com/scbrown/quipu/commit/a926db3a5c2c4c6d41a0152b84d8d09a3bbebea1))

## [0.11.1] - 2026-10-07

### Added

- *(update)* Report asserted/retracted counts and tx ids from /update (#411)([34458cc](https://github.com/scbrown/quipu/commit/34458ccf17739b4673ab283adc7b2862487dfacd))
- *(update)* Record the caller's declared actor and source on /update writes (#413)([674f370](https://github.com/scbrown/quipu/commit/674f3700aa476c36f276ffcd8a686618e7bb5b56))
- *(episode)* Let a node type name a class in the public Quechua namespace (#412)([c9d9ca2](https://github.com/scbrown/quipu/commit/c9d9ca2fa27f7f8f9e5c53ce8ad524aefdfc45f5))
- *(shapes)* Govern legacy Bead as a deprecated subclass of WorkItem (#423)([9e12ee1](https://github.com/scbrown/quipu/commit/9e12ee1a43979c2ef7bb9d19028f5f84eb258646))



### Fixed

- *(rdf)* Scope blank nodes by document and destination graph (#321)([9a816b9](https://github.com/scbrown/quipu/commit/9a816b9829436892111ef19299ced93d8f4859ef))
- *(reasoner)* Preserve unsupported promotions as demotion evidence (#311)([dd0bbee](https://github.com/scbrown/quipu/commit/dd0bbeeb605c80d9cb0983ad5f0e55189894f997))
- *(shapes)* Validate compact type census responses (#421)([2f951ef](https://github.com/scbrown/quipu/commit/2f951ef7e6960d8d0bb38f94af77bf27343ce174))
- *(sparql)* Bound request structure and parse on a large stack (#418)([8322e44](https://github.com/scbrown/quipu/commit/8322e446a92f479a16a6b4aafd95686043a10666))
- *(datasets)* Allow urn:quipu:graph:root as a member, refuse unresolvable members at create (#420)([e0b5da7](https://github.com/scbrown/quipu/commit/e0b5da7214eca4a65809b237a47dd29999534dfe))
- *(episode)* Make graph-scoped re-posts idempotent and retract stale activity facts in their graph (#416)([1de6425](https://github.com/scbrown/quipu/commit/1de6425e3e23afc90252bc44349574537b0be911))
- *(update)* Apply all DELETEs before all INSERTs, per SPARQL 1.1 (#432)([b385b0a](https://github.com/scbrown/quipu/commit/b385b0ac33ba50e327acac356bd54042287a8262))

### Miscellaneous

- *(conformance)* Re-derive ledgers at 3b628a6a (#405)([323dda6](https://github.com/scbrown/quipu/commit/323dda62d88ba2e87ba5a39ee6e939b51f9f4479))
- *(conformance)* Re-derive ledgers at 9a816b98 (#408)([b867711](https://github.com/scbrown/quipu/commit/b867711779fcf95e5986ab92b018eb14e5e04268))
- *(conformance)* Re-derive ledgers at 09c9f323 (#409)([795ee1f](https://github.com/scbrown/quipu/commit/795ee1f718557796b4e03dcf975c45f6c9a4c4b2))
- *(conformance)* Re-derive ledgers at dd0bbeeb (#410)([b7e1528](https://github.com/scbrown/quipu/commit/b7e15285f8fd2ad4c6fb539af9c75adb129618c1))
- *(conformance)* Re-derive ledgers at 674f3700 (#415)([acbc745](https://github.com/scbrown/quipu/commit/acbc745d3c31e8371f5e92880af29e7612e7c29e))
- *(conformance)* Re-derive ledgers at ba9a8e73 (#419)([93513fe](https://github.com/scbrown/quipu/commit/93513fe7b86256caa912a9a9808856dd4723889f))
- *(conformance)* Re-derive ledgers at 8322e446 (#424)([aac003c](https://github.com/scbrown/quipu/commit/aac003c546103c7001b5e603ec051268e4e1100c))
- *(conformance)* Re-derive ledgers at 1de6425e (#427)([624e5a4](https://github.com/scbrown/quipu/commit/624e5a4532ab496711ef70d2248474344f924b20))
- *(conformance)* Re-derive ledgers at cdaa25a0 (#428)([6cebecf](https://github.com/scbrown/quipu/commit/6cebecff62e5cc9ae6b3474d7ab3547d38ceb4f1))
- *(license)* Relicense from MIT to Apache-2.0 (express patent grant) (#273)([66f7b06](https://github.com/scbrown/quipu/commit/66f7b061110e6e2f1c110516eb0a8197b3455d95))
- *(conformance)* Re-derive ledgers at 66f7b061 (#430)([27cd97f](https://github.com/scbrown/quipu/commit/27cd97f6d7951c475ee7c68613629e52969f625e))
- *(conformance)* Re-derive ledgers at 5030080d (#431)([97ef02e](https://github.com/scbrown/quipu/commit/97ef02e266c78fe29217fff2000a377af952dbdd))
- *(conformance)* Re-derive ledgers at b385b0ac (#434)([3da8279](https://github.com/scbrown/quipu/commit/3da82798aa9d3e822dab82107d30c9184049a848))

### Testing

- *(ratchet)* Allow hostnames and crew names in the public tree (#275)([f88fa22](https://github.com/scbrown/quipu/commit/f88fa221472ff4c79c60e65fb74008ecdc910e53))

### Perf

- *(semweb)* Reduce cold Spotlight allocation and latency (#407)([09c9f32](https://github.com/scbrown/quipu/commit/09c9f323cec3a4b51facb5fa385efd2d8f5d4348))
- *(update)* Slice a variable predicate on a constant subject instead of copying the store (#417)([ba9a8e7](https://github.com/scbrown/quipu/commit/ba9a8e73f6612013ed866e9ebaa8a06b3f051e45))
- *(server)* Serve the change feed from the read pool, not the writer (#278)([cdaa25a](https://github.com/scbrown/quipu/commit/cdaa25a0c281156113e32cb9ca116ffba8bec5c3))
- *(sparql)* Bind-join small VALUES tables into BGP operands (#429)([5030080](https://github.com/scbrown/quipu/commit/5030080d1f324333d9935fc35286c3d509281085))

## [0.11.0] - 2026-10-03

### Fixed

- *(sparql)* Push FILTER(?v = <iri>) into the BGP it wraps (#394)([c8dd255](https://github.com/scbrown/quipu/commit/c8dd255f4261c18293f875bf43d4b10924df93df))
- *(shacl)* Warning-severity results never block; DirectiveTraceabilityShape is a Warning (#395)([16ea564](https://github.com/scbrown/quipu/commit/16ea564ae0113d474ea07b3f0e3f901e4cdd7719))
- *(ci)* Cover Cargo changes in conformance triggers and provenance (#403)([f7b0b08](https://github.com/scbrown/quipu/commit/f7b0b0882ef2aadeed4d4d88372dbac8233e7f50))

## [0.10.0] - 2026-10-02

### Added

- *(metrics)* Expose HTTP arrivals independently of response completion (#314)([a097e0e](https://github.com/scbrown/quipu/commit/a097e0e892599fd5733d1af13573708a23a5ed48))
- *(conformance)* Score the W3C SPARQL 1.0 query tests (#305)([8fd4d49](https://github.com/scbrown/quipu/commit/8fd4d49e5cbc797933ba8051c9d420058b0f5964))
- *(shapes)* Admit SystemdTimer in the triggered_by range (#339)([75d0ccd](https://github.com/scbrown/quipu/commit/75d0ccd27829ab319f9e3c785e45a1551e630778))
- *(governance)* Quipu gate shadow, with the write gate's evaluator extracted into one shared core (#315)([f1aa56b](https://github.com/scbrown/quipu/commit/f1aa56bc26c250ca77d633062c72fa827c53f5a0))
- *(shapes)* Aegis:leadFor pairs a lead with one keeper, 1:1 (#354)([dc5680b](https://github.com/scbrown/quipu/commit/dc5680b9434f9a28d9434a96d7852602b9ccceed))
- *(signing)* Verify WebAuthn and SSHSIG sk-ed25519 verdict signatures (off by default) (#343)([b80e07a](https://github.com/scbrown/quipu/commit/b80e07a2af7a482ba935cfdbe642a683a6b43765))
- *(share)* Qpack git merge driver + mandatory merge check (#346)([f8ae832](https://github.com/scbrown/quipu/commit/f8ae83272ce9254729ef67e1f596ddf4758c9d5e))
- *(governance)* Verify signatures as of when the store recorded them (signing-plane S1) (#344)([7fce4e4](https://github.com/scbrown/quipu/commit/7fce4e416f3756cecd3265f796c17c625cb6f696))
- *(shapes)* Aegis:FileCollection, a folder on an export summarised (#356)([4209f06](https://github.com/scbrown/quipu/commit/4209f06d4fcb92d00d2a3a41c3282ec7520c932e))
- *(conformance)* Measure the W3C SPARQL 1.2 query tests (#361)([93b4cb0](https://github.com/scbrown/quipu/commit/93b4cb090eba01ee7d229bea166ec0723f8bfcf7))
- *(auth)* Signed writes: a session attestation authenticates a write with no bearer (#363)([9ccbf70](https://github.com/scbrown/quipu/commit/9ccbf70ba358361f0301b9a04330b78c52700575))
- *(attest)* An operator can revoke a binding and see its write scope (#366)([6ee187f](https://github.com/scbrown/quipu/commit/6ee187f8ba560e82b50dd0c88ad4d8c6ebaf4d7f))
- *(share)* Qpacks carry stored queries (queries.ttl, manifest-sealed) (#351)([2896ea9](https://github.com/scbrown/quipu/commit/2896ea98be12bb1b543e0d2361b675ca353d1585))
- *(share)* Quipu share diff + git textconv for readable pack diffs (#376)([bcc4311](https://github.com/scbrown/quipu/commit/bcc43115b3490918051c3ee4cdd4be7acc2a5517))
- *(metrics)* Split write volume by code path and outcome (#369)([36d8cd0](https://github.com/scbrown/quipu/commit/36d8cd05028e1e3a77c0c860e2161aec34257258))
- *(governance)* Accept Quechua vocabulary in provenance, group and authority readers (#322)([d49c0d1](https://github.com/scbrown/quipu/commit/d49c0d1234a531f4cb8b17dd217fe1a5ece56c12))
- *(share)* Staged imports install stored queries on promote, not at import (#380)([f98b179](https://github.com/scbrown/quipu/commit/f98b179f836be1ed461234cf8862a86027ffecc4))
- *(shapes)* DirectiveTraceabilityShape (emit) and label floor, superseding #277 (#386)([fac3540](https://github.com/scbrown/quipu/commit/fac3540fa1283aeb62db8477dc41bbbdd327220f))

### CI/CD

- *(conformance)* Report a stale ledger stamp and re-derive automatically (#358)([c2b1fc7](https://github.com/scbrown/quipu/commit/c2b1fc733d28aba61aea1618d51f7f6fd91b4d08))

### Fixed

- *(embedding)* Skip entities whose current vector has identical text (#333)([8f05173](https://github.com/scbrown/quipu/commit/8f051732d73cece676e2ff1fcb22810a80a49a95))
- *(mcp)* Bump rmcp to 0.13 for the OneshotTransport lost-wakeup fix (#337)([591ad94](https://github.com/scbrown/quipu/commit/591ad94f8f2d8e1b5a2347c3a4f80d77eda32071))
- *(sparql)* `=` compares numbers by value across datatypes (#304)([d845233](https://github.com/scbrown/quipu/commit/d84523329007defc451593c360527c6b3772fea2))
- *(episode)* Keep an existing node label when a node is named by its IRI slug (#341)([c46802a](https://github.com/scbrown/quipu/commit/c46802a0a74c108429d8f279794173864a10e5ee))
- *(sparql)* Promote arithmetic operand types as SPARQL specifies (#306)([26e8088](https://github.com/scbrown/quipu/commit/26e808871bf931b08b7b2c64c5088caa9aef04ca))
- *(update)* Register the named graphs /update writes, so later updates see them (#355)([c887407](https://github.com/scbrown/quipu/commit/c8874071884456b4fa596acb26379feed63618f7))
- *(pack)* Verify packs without writing to them (#353)([393f1d7](https://github.com/scbrown/quipu/commit/393f1d77b0c4a42e2f5fb934a0510e771c5bf7a8))
- *(sparql)* Push a bound subject or predicate into the next pattern's SQL (#367)([a3b6edf](https://github.com/scbrown/quipu/commit/a3b6edf37df0f41cc30dba18898302ea20289b7b))
- *(server)* Text /search no longer queues on the writer for the embed provider (#368)([d673c55](https://github.com/scbrown/quipu/commit/d673c55a13b1cfb1337bc80b0bee48a1c26ee8ef))
- *(sparql)* Property paths keep matches that end on a literal (#373)([73c5527](https://github.com/scbrown/quipu/commit/73c552700092fd22bc7ed10b7da5a33f42038b6e))

### Miscellaneous

- *(conformance)* Re-derive ledgers on main at 26e80887 (#347)([8f5cb28](https://github.com/scbrown/quipu/commit/8f5cb2890eb58e47865e26118e3fffc218f8ca5f))
- *(conformance)* Re-derive ledgers at c2b1fc73 (#362)([24cf02b](https://github.com/scbrown/quipu/commit/24cf02bafce407bb4b82d5bec61e93ecab7a58c5))
- *(conformance)* Re-derive ledgers at 7fce4e41 (#364)([66d33ba](https://github.com/scbrown/quipu/commit/66d33bae12181dfacb678e1be4a77ff7457c3b93))
- *(conformance)* Re-derive ledgers at 9ccbf70b (#365)([c9d8e6a](https://github.com/scbrown/quipu/commit/c9d8e6a5a1458061e45ec1509fb21892825bd20c))
- *(conformance)* Re-derive ledgers at a3b6edf3 (#370)([9de7071](https://github.com/scbrown/quipu/commit/9de70710e6caddc109fd5168448da0f8bf8eeeee))
- *(conformance)* Re-derive ledgers at d673c55a (#372)([490f621](https://github.com/scbrown/quipu/commit/490f621392da65ef3ea8206d60a36ccbe412db8b))
- *(conformance)* Re-derive ledgers at 6ee187f8 (#375)([6b08285](https://github.com/scbrown/quipu/commit/6b082857a145561d0e208dc2a62121d23fc333d8))
- *(conformance)* Re-derive ledgers at 73c55270 (#377)([77d1965](https://github.com/scbrown/quipu/commit/77d19650e146bda51a5e3c82fd923b4ee1b7ed3c))
- *(conformance)* Re-derive ledgers at 2896ea98 (#381)([47307e1](https://github.com/scbrown/quipu/commit/47307e1bb1d71ed00126d34b76fc91e3c3333cb2))
- *(conformance)* Re-derive ledgers at bcc43115 (#384)([cdd4874](https://github.com/scbrown/quipu/commit/cdd48748e8f0784f37b105ba46f21b17a15ca131))
- *(conformance)* Re-derive ledgers at 36d8cd05 (#387)([c10a853](https://github.com/scbrown/quipu/commit/c10a853f68039f4727aeeef8734bbbd1d503580f))
- *(conformance)* Re-derive ledgers at f98b179f (#390)([f51291b](https://github.com/scbrown/quipu/commit/f51291b8279ae2536b64e45e5cd18c9ca4f8e29e))
- *(beads)* Ignore br's local merge state (#379)([0c1dacf](https://github.com/scbrown/quipu/commit/0c1dacf412784a7185e1c07bd926d8c54531988c))
- *(conformance)* Re-derive ledgers at 8a60b54e (#391)([de3ce64](https://github.com/scbrown/quipu/commit/de3ce64122d7852142ac1f81b5e8d047e57a3a87))
- *(conformance)* Re-derive ledgers at fac3540f (#392)([0946be0](https://github.com/scbrown/quipu/commit/0946be055ee0ad2925519e5a3fc39cb881d90f7c))

### Testing

- *(sparql)* SameTerm(1, 1.0) is false beside 1 = 1.0 in BIND (#340)([5940fe5](https://github.com/scbrown/quipu/commit/5940fe57ef27f613376853a9bb9d701d37610092))
- *(lattice)* Publish property-test evidence with a widening-meet control (#382)([8a60b54](https://github.com/scbrown/quipu/commit/8a60b54e5de70808a9c46b07f60a056336c2b5ea))

### Perf

- *(update)* Evaluate SPARQL updates over the touched slice, not the whole store (#342)([f68248e](https://github.com/scbrown/quipu/commit/f68248e723558961778595f2170039c9e69c604c))

## [0.9.1] - 2026-09-29

### Added

- *(bench)* Put the competitor table on the generated conformance page([a07247d](https://github.com/scbrown/quipu/commit/a07247de05b5bfd844336d8c2945ad6b72437d3c))
- *(conformance)* Publish RDF syntax on the page; RDF 1.2 pinned as not supported([055ee2c](https://github.com/scbrown/quipu/commit/055ee2cfcf7554de2d70db31354aef3e0e006b52))
- *(schema)* Govern reactions and event-identified firings([d7985e8](https://github.com/scbrown/quipu/commit/d7985e8f2d1a174b295128dd73b8eac42df6667d))
- *(shapes)* Govern positive and negative text rule examples([f962814](https://github.com/scbrown/quipu/commit/f962814f960348ac7d681ed9acf9617e0489dc1a))
- *(shapes)* Tighten CredentialShape and add VerificationShape for the credential inventory([a6b9ca2](https://github.com/scbrown/quipu/commit/a6b9ca2159c946d693332d5cdaf4963616b2ac8d))
- *(search)* Add opt-in content ranking for operational knowledge search (#324)([3827071](https://github.com/scbrown/quipu/commit/3827071e8212cf2d3427801bf03110db7bc0ba76))

### Documentation

- *(conformance)* Say the SPARQL 1.0 suite is not run([60f4e9b](https://github.com/scbrown/quipu/commit/60f4e9b6b5a2451f6363a9da3ab4ea1bcbe3f40b))
- *(conformance)* Refresh conformance evidence for FILTER error integration([9892916](https://github.com/scbrown/quipu/commit/98929162f105303ee3a04a5652f9f8c6a8ca6369))
- *(conformance)* Refresh companion identity integration ledgers([5c25524](https://github.com/scbrown/quipu/commit/5c25524bd9f88f9e503a4b009c2870d6f0e725a9))

### Fixed

- *(cli)* Expose companion server build identity without opening a store([4912860](https://github.com/scbrown/quipu/commit/4912860b7469bc9bb790c89d9aa3b187d42551b2))
- *(sparql)* A FILTER type error drops the row, not the query([a4409ad](https://github.com/scbrown/quipu/commit/a4409ad66372daf6acabe1abbd50c93facc2a0a0))
- *(store)* Preserve independent source claims during cleanup([1241696](https://github.com/scbrown/quipu/commit/1241696efa875d4d534f1c2a4aecb261656a5a7f))
- *(sparql)* Evaluate sameTerm inside FILTER([f1cb968](https://github.com/scbrown/quipu/commit/f1cb9684cb0924fa6f145290802e80d714319b98))
- *(store)* Project co-owned claims consistently across readers([34414b3](https://github.com/scbrown/quipu/commit/34414b31025a466d871c1ac5dea4c5a30e34134c))
- *(schema)* Integrate reaction records with ontology invariants([45371ee](https://github.com/scbrown/quipu/commit/45371ee6a519be30fea62d2cc0f0214d6b41e5e5))
- *(shapes)* VerificationShape adds only result/verifiedAt; camayoc-core already owns label/sourceKind/falsifier([280c75d](https://github.com/scbrown/quipu/commit/280c75dbc3cd52e6bb917e12a8ad07931df2ee80))
- *(shapes)* VerificationShape restates the rdfs:label floor (invariant I2)([81112a6](https://github.com/scbrown/quipu/commit/81112a62f52097edbbb2faf202d536be4aa6270d))
- *(ontology)* Place aegis:Verification in the BFO split as a continuant([bbe6c31](https://github.com/scbrown/quipu/commit/bbe6c318730b99eff0c3b7e1ca0eacdd15c99803))
- *(release)* Document #324 and re-derive ledgers on main (#332)([48bc3ef](https://github.com/scbrown/quipu/commit/48bc3ef1508fa6e90b81fa3d6f24b18cc509ed20))
- *(mcp)* Create the --db directory before starting the stdio server (#319)([182aab1](https://github.com/scbrown/quipu/commit/182aab1999640c4bf39a57184859957a220f9bbc))

### Miscellaneous

- *(conformance)* Re-derived ledgers at 60f4e9b6([e751be5](https://github.com/scbrown/quipu/commit/e751be5f5d93b2c716d665d73bb3623068527626))
- *(conformance)* Re-derived ledgers at 244302c5([730b802](https://github.com/scbrown/quipu/commit/730b802a25977ddfe25dccf55aba63596117b74e))

### Testing

- Refresh conformance provenance for version identity([3731e7d](https://github.com/scbrown/quipu/commit/3731e7d7eb11b40bc6dfb327669a2750ebd3e441))
- Refresh conformance after count-index integration([5baeeab](https://github.com/scbrown/quipu/commit/5baeeab730b1a2c447a0a91f19960be4b3a7349c))
- Refresh conformance after packaging integration([029730f](https://github.com/scbrown/quipu/commit/029730fb685e263f1bf57b64219b4d59c7bd11e3))
- *(sparql)* Pin what sameTerm can and cannot tell apart([d6aee87](https://github.com/scbrown/quipu/commit/d6aee87f944bc60b44136bc8e497576d07e734d2))
- *(conformance)* Record source ownership regression ledgers([fd1d255](https://github.com/scbrown/quipu/commit/fd1d25576a1cdb4df5c14b0dfc63a2137114f5ee))
- *(shapes)* Credential inventory fields are optional and constrained when present([05a2a95](https://github.com/scbrown/quipu/commit/05a2a95ad68838d5ae1eb86d97bbae09fb2b8739))
- *(search)* Add isolated judged retrieval evaluation runner (#326)([abd356c](https://github.com/scbrown/quipu/commit/abd356ce5a82fd3d338834aa7da8ecde267856a5))



### Perf

- *(store)* Plan source-scoped retraction from the source, not the whole graph([05e0eb8](https://github.com/scbrown/quipu/commit/05e0eb87f309326f81a6560d59f0887671b96084))
- *(store)* Keep the retraction order exact with an explicit f.v tie-break([c86ce79](https://github.com/scbrown/quipu/commit/c86ce79703e40b12ef147d6cfe062ad624a383d5))

### Results

- Re-derived conformance ledgers at 055ee2c (run 36156989710); no outcome changes([d824167](https://github.com/scbrown/quipu/commit/d824167f0885c5a9b0fd9d1115e5c3d1ad26bd86))
- Re-derived conformance ledgers at a71b5b1 (run 36157852270); no outcome changes([53c8e28](https://github.com/scbrown/quipu/commit/53c8e285e0dfab6a42ae716a1d6d7c2cb7c05426))
- Re-derived conformance ledgers at 6501dbf (run 36189689131); no outcome changes([aa59b59](https://github.com/scbrown/quipu/commit/aa59b5910bd6ab41a63e882ca816bd5a3f39437e))

## [0.9.0] - 2026-09-25

### Added

- *(bench)* The W3C SPARQL 1.1 harness against Oxigraph and rdflib([80653bb](https://github.com/scbrown/quipu/commit/80653bba329eb61b7a3cd17d1adef457e8c68e28))
- *(bench)* Jena Fuseki and RDF4J join the competitor table([4552171](https://github.com/scbrown/quipu/commit/4552171c59f2b898a1f30f3407eeb7c4a83c3f9b))
- *(conformance)* W3C RDF 1.1 syntax suites harness — Turtle, N-Triples, N-Quads, TriG([db487c3](https://github.com/scbrown/quipu/commit/db487c35355d36335ff5b4cc8c7c9f099c292897))
- *(auth)* Add audience-bound crew credential attribution([2df184b](https://github.com/scbrown/quipu/commit/2df184b130293649018d455f9d9b8feaf41fa0ea))
- Bind local transaction audit to request credentials([7414915](https://github.com/scbrown/quipu/commit/74149156bcf805bc54694688e57401df638a0126))
- *(mcp)* Serve native HTTP and stdio through guarded REST handlers([2a40d52](https://github.com/scbrown/quipu/commit/2a40d52d40f4f9ee9d81ffe32024c9a3243f016a))
- *(compose)* Inspect verified pack unions with explicit shape authority([51094ef](https://github.com/scbrown/quipu/commit/51094ef909b5a648ff61bd12e4f669f0549758b4))
- *(mcp)* List quipu in the official MCP Registry as a ghcr.io image([059bc88](https://github.com/scbrown/quipu/commit/059bc881f7f468a1e804d02195a709f540180c09))

### CI/CD

### Changed

- *(store)* Index current graph counts before read-model admission([81a8c3d](https://github.com/scbrown/quipu/commit/81a8c3da861fff8193a374fb22e7b2aaf6b9c221))

### Documentation

- *(conformance)* State the claim boundary that is true, derived from the ledgers([c3b25f7](https://github.com/scbrown/quipu/commit/c3b25f7edeeed34959a9fe0120993ccdbe939ef4))
- *(conformance)* Keep the "update was 37 of 93" correction visible on the page([7579e7e](https://github.com/scbrown/quipu/commit/7579e7edc23b2cb15a0076f522358513839cf1cc))
- *(readme)* The caboodle-stack README standard; the long form moves to the book([ffbb079](https://github.com/scbrown/quipu/commit/ffbb0793f694a07dee96ac0e9d2d0a9da7e21360))
- Refresh conformance ledgers for transaction identity([05fa637](https://github.com/scbrown/quipu/commit/05fa637adf4eb53546ee8b15ceac211f79ea54b5))
- *(conformance)* Derive ledgers for native MCP transports([1e16812](https://github.com/scbrown/quipu/commit/1e16812799da3aa77587fd0c8f5f61bb73352278))
- *(conformance)* Refresh composition ledgers at reconciled source([ab2fb12](https://github.com/scbrown/quipu/commit/ab2fb12a118b265110652dbfb4ee51075bcc4b0c))
- *(conformance)* Verify MCP on the composed store baseline([4d8b4a4](https://github.com/scbrown/quipu/commit/4d8b4a4d0be0f09a85a48ca5fad55a4977a684c3))

### Fixed

- *(conformance)* Discover all 93 approved update tests, pin the inventory, disclose the subset([1cf6e22](https://github.com/scbrown/quipu/commit/1cf6e22569de781a8294ffab06117d9a86834c03))
- *(bench)* The competitor update column over all 93 approved tests; RDF4J default-graph lens([94b1579](https://github.com/scbrown/quipu/commit/94b15795a6cbf751d0fab8ae31a7736681807172))
- *(entailment)* RDF and RDFS goal regimes at 100% (16/16, 19/19)([fdd9d3f](https://github.com/scbrown/quipu/commit/fdd9d3f84ade34b69ee73610aa3153f12eae838f))
- *(conformance)* Rdf11 rows carry class/manifest/id so the regression gate names them correctly([ff13660](https://github.com/scbrown/quipu/commit/ff13660ce2721e8baa8f8780ebd81a2c2d67670e))
- *(import)* Preserve local retractions during snapshot promotion([36a7377](https://github.com/scbrown/quipu/commit/36a73772ad6bf3e01303f9801c026d775bee2463))
- *(mcp)* Align feature counts and isolate transport startup([c267c72](https://github.com/scbrown/quipu/commit/c267c725f8181ef46506b43893ac1134ea9318fc))
- *(compose)* Quarantine types outside the selected vocabulary([ad31f9e](https://github.com/scbrown/quipu/commit/ad31f9e66f773437970678891a99db9dd2b2a98d))

### Miscellaneous

- *(conformance)* Ledgers re-derived at c3b25f7e by conformance.yml run 35937950301([b4a85f9](https://github.com/scbrown/quipu/commit/b4a85f9aeb4576efa6e1a81c3277361c9a548fec))
- *(conformance)* Ledgers re-derived at 1cf6e22 by conformance.yml run 35942211015([2c850d5](https://github.com/scbrown/quipu/commit/2c850d51f48ff6cb3a5af68248811e5cc48f7ed0))
- *(conformance)* Ledgers re-derived at 7579e7e by conformance.yml run 35943572657([c137525](https://github.com/scbrown/quipu/commit/c13752503365d00bfc9d7b0f8d0cfc7198d260e8))
- *(conformance)* Ledgers re-derived at fdd9d3f by conformance.yml run 35944468358([11ef9ca](https://github.com/scbrown/quipu/commit/11ef9ca66e91b12e14759467d15b8a8fb8d45973))
- *(beads)* Regenerate export with redacted owners([d62aa9f](https://github.com/scbrown/quipu/commit/d62aa9fb3d2258e42bcfb0164ac5c6af44912ec1))
- *(conformance)* Refresh ledgers for README test relocation([903e9be](https://github.com/scbrown/quipu/commit/903e9bef8193418b8a4ba841e7b73e1bd365b398))
- *(conformance)* Refresh measured syntax ledgers on current base([9eb007f](https://github.com/scbrown/quipu/commit/9eb007ff30846508eff97c40b7acb46c865fbeae))
- *(conformance)* Record named credential regression ledgers([48223e7](https://github.com/scbrown/quipu/commit/48223e785e7b350ee313ae6ed9a290f604787661))
- *(conformance)* Record measured snapshot-promotion ledgers([1b076b5](https://github.com/scbrown/quipu/commit/1b076b57bb1c709d4a89f0c292355e2781d2d962))
- *(conformance)* Refresh reconciled identity ledgers([328a3a7](https://github.com/scbrown/quipu/commit/328a3a7154bc9f9ed6be6247c14cc6e6ef00e412))
- *(conformance)* Record measured composition ledgers([f93f915](https://github.com/scbrown/quipu/commit/f93f9151d154943147b04b5164e49df6be835a0b))
- *(beads)* Ignore br's SQLite store file .beads/dolt and its WAL sidecars([75a605f](https://github.com/scbrown/quipu/commit/75a605f929636251ad0930357ab93f0ffa62e7cb))
- Release v0.9.0([e48cfd0](https://github.com/scbrown/quipu/commit/e48cfd0a932466f7ce188e87c55206c8483aa632))

### Testing

- Refresh conformance for current graph count index([ddbd94d](https://github.com/scbrown/quipu/commit/ddbd94d1c4343ff8c705080af4dd4cad42190aad))

### Merge

### Results

- RDF 1.1 syntax ledger — Turtle 306/313, N-Triples 70/70, N-Quads 0/87 and TriG 0/357 unsupported([8f94139](https://github.com/scbrown/quipu/commit/8f941397b7652a2582f5f542d33f9f5412108bdb))

## [0.8.1] - 2026-09-21

### Fixed

- *(reasoner)* A promoted derivation was restated into the companion on the next evaluation([804a69e](https://github.com/scbrown/quipu/commit/804a69e1c8fc64fafe67abfd6b31e595f0a98e7e))

### Miscellaneous

- *(conformance)* Re-derive the ledgers at this branch's HEAD, and fix MD004([8e5344f](https://github.com/scbrown/quipu/commit/8e5344f694745ea751e739536136c1edcd715dd3))

### Style

- Cargo fmt([68d7208](https://github.com/scbrown/quipu/commit/68d7208b12f215ce4dcf67eeff9632a4d63bf06e))

## [0.8.0] - 2026-09-20

### Added

- *(server)* Stamp the request deadline at ADMISSION so queue time counts([c96932f](https://github.com/scbrown/quipu/commit/c96932fdde375b36bd47f89bf3a7d64153e1b729))
- *(metrics)* Make the admission deadline OBSERVABLE([173d8ad](https://github.com/scbrown/quipu/commit/173d8ad11f11ae3064f7dd0df7e1b51df1029abf))

### Miscellaneous

- *(conformance)* Re-derive ledgers at c96932fd([f70c0b2](https://github.com/scbrown/quipu/commit/f70c0b24607680be694b4d5ebabf4eb05702ed7d))
- *(conformance)* Re-derive ledgers at 30d068cd([9206efc](https://github.com/scbrown/quipu/commit/9206efc4cc9d244f7482da6aead7a0788a65ce97))
- *(conformance)* Re-derive ledgers at 173d8ad([72dbfa7](https://github.com/scbrown/quipu/commit/72dbfa781bd18f86624d93eb11b4dc8e682dfeab))

### Testing

- *(config)* Prove request_timeout_ms reaches SearchConfig from the TOML([30d068c](https://github.com/scbrown/quipu/commit/30d068cd6040e8276e7ff30a6082a127cffcd1db))

## [0.7.0] - 2026-09-16

### Added

- *(pack)* A LOSSLESS whole-store pack as TEXT([20af322](https://github.com/scbrown/quipu/commit/20af3227e3df9b4a63ad62ff49ef6a042142b788))
- *(benchmark)* Instantiate WatDiv templates from the LOADED slice, or refuse([916db92](https://github.com/scbrown/quipu/commit/916db9212a4a92525267e236c83547c20f1a4f4e))
- *(pack)* The text pack regenerates vectors rather than transporting them([330eb7a](https://github.com/scbrown/quipu/commit/330eb7aad71aedaf313423018ce5fd5912dd7215))

### CI/CD

- *(conformance)* Split the ledger gate into CONTENT and PROVENANCE arms([0d3c983](https://github.com/scbrown/quipu/commit/0d3c9838386f3f22b81f033432e466088e43170f))

### Documentation

- *(conformance)* Refresh conformance results for the pack recipe guard([69257b4](https://github.com/scbrown/quipu/commit/69257b433ac98a3f09c3f5decc8fdddacab46e3a))
- *(gitattributes)* Name the real beads merge driver, not the retired tool([e6840f3](https://github.com/scbrown/quipu/commit/e6840f38307d4ff311bf1b2e4c4c4a82cbf64842))

### Fixed

- *(pack)* REFUSE an unknown --format instead of writing a different artifact([b3a0a23](https://github.com/scbrown/quipu/commit/b3a0a236506715596fc2f2aa72ca94b452141bf5))
- *(ci)* The arm split must be two JOBS — steps share one check name([15e1759](https://github.com/scbrown/quipu/commit/15e175934e1ebd8150a3142c7aa5a45219516f77))
- *(conformance)* The printed remedy must name ALL THREE steps([1d43e20](https://github.com/scbrown/quipu/commit/1d43e201477ddab57b61872be9056afcac501608))
- *(conformance)* The remedy's own step 2 did not work — add --dir([ad3a2fc](https://github.com/scbrown/quipu/commit/ad3a2fcc60ca3e91543b4ffc0309d56895f34dd6))
- *(docs)* Load Datalinks from a canonical qpack([d6a4b57](https://github.com/scbrown/quipu/commit/d6a4b57c790ab69225cfb74c40396c82f0dfb026))
- *(snapshot)* Retract labels referenced only by sibling code partitions([7da86f4](https://github.com/scbrown/quipu/commit/7da86f4340124c3c9438175c5c019deef63a5a46))
- *(pack)* Apply CLI embedding settings and diagnose incomplete text backup recipes([76a5d99](https://github.com/scbrown/quipu/commit/76a5d991eca0e5301c145e1801eda29fa8621727))
- *(pack)* Refuse incomplete text backup recipes unless explicitly waived([4963dec](https://github.com/scbrown/quipu/commit/4963dec1ef9989c066640010b55db470425fe319))
- *(share)* Apply delta byte cap after computing changes([c9aec53](https://github.com/scbrown/quipu/commit/c9aec53292209469f58320e0b480d67fd5d6e75d))
- *(beads)* Scrub internal hostname and operator home path([76242e2](https://github.com/scbrown/quipu/commit/76242e2769fdbaedade1967f638b929f786806e3))
- *(conformance)* A query that did not answer is not an empty result([fa6e2a0](https://github.com/scbrown/quipu/commit/fa6e2a06ebe06f581b1e9db2f666a3bb8bb21191))

### Miscellaneous

- *(conformance)* Derive ledgers for metrics snapshot change([bb333e9](https://github.com/scbrown/quipu/commit/bb333e906056edb802d2f300e938d76f377946d4))
- *(conformance)* Re-derive the ledgers on the post-main-merge head([28a6952](https://github.com/scbrown/quipu/commit/28a695200de1fd35fa3006fd27278f0534e3d0a1))
- *(conformance)* Re-derive the ledgers on the post-main-merge head([502acbb](https://github.com/scbrown/quipu/commit/502acbb0c388d6b5d3d32800d389859e13aa549a))
- *(conformance)* Re-derive the ledgers for the text-pack head([4e34271](https://github.com/scbrown/quipu/commit/4e342713132d9aa0cf30ae4aa7bdbae553a812f5))
- *(conformance)* Re-derive the ledgers for the vectors-regeneration head([8d11265](https://github.com/scbrown/quipu/commit/8d11265338fddd0a1b7184cf708f20dc4d21a519))
- *(conformance)* Re-derive the ledgers for the format-refusal head([f6929cd](https://github.com/scbrown/quipu/commit/f6929cd8375c91daa5e039929e790c9f300a7d62))
- *(conformance)* Re-derive the ledgers for the arm-split head([7e40943](https://github.com/scbrown/quipu/commit/7e40943e363895169cf3de4c51e638b636f78917))
- *(conformance)* Re-derive the ledgers for the remedy-steps head([91c76b2](https://github.com/scbrown/quipu/commit/91c76b280ce25f325e38307191a1031f49bd81df))
- *(conformance)* Re-derive the ledgers on the corrected-remedy head([9cb4341](https://github.com/scbrown/quipu/commit/9cb4341588af69a81c2c7a19b474696614a504b5))
- *(conformance)* Refresh ledgers for snapshot identity fix([ebe2f68](https://github.com/scbrown/quipu/commit/ebe2f68ef336254f6eaaba127553195003db7c39))
- *(conformance)* Re-derive the ledgers on the conflict-resolved head([26b95ee](https://github.com/scbrown/quipu/commit/26b95ee77edda15a5c886ab59334f579f59c898b))
- *(conformance)* Re-derive the ledgers for the head-tree fixture change([07c474d](https://github.com/scbrown/quipu/commit/07c474d9f6ac263f6efdbec329c2fd2e879f4de2))
- *(conformance)* Refresh ledgers for delta budget fix([77f94bb](https://github.com/scbrown/quipu/commit/77f94bba308c8b38a3a51b5b47485724b9ecc49f))
- *(beads)* Record SPARQL performance findings from live query session([d0d129d](https://github.com/scbrown/quipu/commit/d0d129dd529ba030a2adb180f76f49fcfa7596f4))
- *(conformance)* Re-derive ledgers on the runner change([27a20d6](https://github.com/scbrown/quipu/commit/27a20d67acb373f78070820bb73e0c430bc784f4))

### Testing

- Isolate conformance provenance checks from ambient PR diffs([893d8c8](https://github.com/scbrown/quipu/commit/893d8c8a779e6449f72ad41ae0fd1ee1aeb823f3))

### Perf

- *(metrics)* Refresh graph counts independently of scrapes([3cb5f0c](https://github.com/scbrown/quipu/commit/3cb5f0c101ca8c4dca3ea454d6267fb7c7a1cd10))

## [0.6.0] - 2026-09-13

### Added

- *(pack)* Restore, and a format gate that names the right verb([288c638](https://github.com/scbrown/quipu/commit/288c638055d2e119af041c37724d6527544fa771))
- *(cli)* Expose build SHA after the compatible version banner([3ef5b57](https://github.com/scbrown/quipu/commit/3ef5b579b0669ad88964797e91fbd499dd3906bf))

### Documentation

- *(conformance)* Publish verified ROOT and catalogue results([f1d6f25](https://github.com/scbrown/quipu/commit/f1d6f25c5ed796c3023d1c0594fa458877d5eac8))
- *(conformance)* Refresh ledgers for build banner compatibility([95d67e9](https://github.com/scbrown/quipu/commit/95d67e95266f11e27ea406295f3b0584cd55d5f2))

### Fixed

- *(pack)* Preserve ROOT scope and verify share catalogues([abb1407](https://github.com/scbrown/quipu/commit/abb1407c5457f49e685fa440078aaea65f883baf))
- *(examples)* Load policy catalogue before outward sharing([cc8bff9](https://github.com/scbrown/quipu/commit/cc8bff97097d1d9a1f68c5a77836e22b7725c257))
- *(sharing)* Load smoke catalogues and document outward prerequisites([a6a094a](https://github.com/scbrown/quipu/commit/a6a094ad570e99c147bf8e983d5db1b23523cbd7))
- *(reasoner)* Satisfy CI's lint and default-feature build([1541f17](https://github.com/scbrown/quipu/commit/1541f172484b60d741e4295e57b133c368c04275))
- *(pack)* Gate verify_full for wasm32, like the read_manifest it calls([cb463f2](https://github.com/scbrown/quipu/commit/cb463f22320012d9012375248f3bcdcd2ce87fd3))
- *(episode)* A hash match is not presence([8ae6c7d](https://github.com/scbrown/quipu/commit/8ae6c7d533daa680fb25fd61505949ca5d181fd5))
- *(ci)* Keep the presence check out of the ratcheted file([14e90d9](https://github.com/scbrown/quipu/commit/14e90d9c7ea1dabdcbd694898b4059fe1a289dd3))
- *(cli)* Apply [quipu.search] to the store, as the server already does([286a67a](https://github.com/scbrown/quipu/commit/286a67ab90a87e295692f014305c35ed23b26345))
- *(test)* Gate the CLI test on `shacl`, which builds the binary it spawns([2ad672b](https://github.com/scbrown/quipu/commit/2ad672b1929c72264868d071a55203f7f1c19650))
- *(cli)* A query that did not answer must not exit 0([0d35f8e](https://github.com/scbrown/quipu/commit/0d35f8e513eca05bd117f54a8cbea97a34951d50))
- *(test)* Gate the exit-code tests on `shacl` too([75526c9](https://github.com/scbrown/quipu/commit/75526c9a376655d26b98dcee5517e8eb5c86f8c4))
- *(conformance)* Render the version line from multi-line build banners([ac2d216](https://github.com/scbrown/quipu/commit/ac2d216f98201969a125652cff4c106d8a8c63db))

### Miscellaneous

- *(conformance)* Refresh ledgers after source reconciliation([40e0244](https://github.com/scbrown/quipu/commit/40e0244c1442f23bf92fe2617d3e1b3fc3d7652a))
- *(conformance)* Re-derive the ledgers on this HEAD([5595cef](https://github.com/scbrown/quipu/commit/5595cef344c71e34ddd7ff8e0f178a76e04946b9))
- *(conformance)* Re-derive the ledgers after the lint fix([7a1b031](https://github.com/scbrown/quipu/commit/7a1b031d610aab16dbbc109638d3f1c043aa3dda))
- *(conformance)* Re-derive the ledgers on this HEAD([d8307a2](https://github.com/scbrown/quipu/commit/d8307a29f0e6572e0506d68cf8dc319be0a4a643))
- *(conformance)* Re-derive the ledgers on this HEAD([5918dfb](https://github.com/scbrown/quipu/commit/5918dfb01390f40abfc7553b94552d2229fbd3ef))
- *(conformance)* Re-derive the ledgers on the ratchet-fix HEAD([3c6c670](https://github.com/scbrown/quipu/commit/3c6c670fb5a705f2bc4d69ffea8504d103c4cd1e))
- *(conformance)* Re-derive ledgers and page on the post-#234 head([aae8b28](https://github.com/scbrown/quipu/commit/aae8b28249fe4770f0e095b57264bb0733fddfdc))
- *(conformance)* Re-derive the ledgers on this branch's head([1f105db](https://github.com/scbrown/quipu/commit/1f105dbbd71f6de959baf159539431f9de6b9472))
- *(conformance)* Re-derive the ledgers on the test-gate fix([4d91a4d](https://github.com/scbrown/quipu/commit/4d91a4dbfb92dc1142ad7222faf0b4a4661d247c))
- *(conformance)* Re-derive the ledgers on the rebased head([446979b](https://github.com/scbrown/quipu/commit/446979b6629955681edcd6127296e75424c1033c))

### Testing

- *(pack)* Supply policy for the ROOT name collision fixture([d8dc359](https://github.com/scbrown/quipu/commit/d8dc3592eb4c4d6bd94c7360facf465d739f3754))
- *(import)* Prepare outward fixtures with an identifier catalogue([4a9f0d1](https://github.com/scbrown/quipu/commit/4a9f0d17df754c2aee9990e94bfa22e7ea65d4f4))
- *(wasm)* Supply pack policy and refresh reconciled conformance ledgers([fc23aae](https://github.com/scbrown/quipu/commit/fc23aae6be57adf622b20bb71cb4867d8c7077fe))
- *(cli)* Report what the process said when an exit-code assertion fails([f603e74](https://github.com/scbrown/quipu/commit/f603e7437443daba243e9aa91770785f05982770))
- Refuse a test that spawns a binary it may not have built([6aad0f7](https://github.com/scbrown/quipu/commit/6aad0f7aafa8dfe7d7955e48fd9b8c9caee7f6da))



### Perf

- *(store)* Index current facts by attribute — halves an episode write (#229)([4e60844](https://github.com/scbrown/quipu/commit/4e6084480ffe08562ee061dccf2f3814475fcc33))
- *(reasoner)* Load premises by bound object, not by predicate alone([6ce3e25](https://github.com/scbrown/quipu/commit/6ce3e254d63671437916288d6dd011fd48782b67))
- *(reasoner)* Wake on the bound object, not the predicate alone([8b0570d](https://github.com/scbrown/quipu/commit/8b0570df5c5546af1124a29c881e148845f71de4))

## [0.5.1] - 2026-09-12

### Fixed

- *(owl)* Rdfs:comment is not a functional property in this graph (#228)([a5c1ea4](https://github.com/scbrown/quipu/commit/a5c1ea4b712dd52297ebb73a38cbd47c320c894d))

## [0.5.0] - 2026-09-12

### Added

- *(pack)* Record the destination in the manifest, and audit every producer([e6307f7](https://github.com/scbrown/quipu/commit/e6307f7a8461db36fc561ba211c7b81393711bd2))
- *(pack)* --full, a LOSSLESS whole-store pack (9f899e contract 1)([2e94ead](https://github.com/scbrown/quipu/commit/2e94eadf8e932f63ae762f8ef17a5f7420b47ced))



### Fixed

- *(conformance)* Gate the FIFTH suite, and teach the checker its dialect([1d404f3](https://github.com/scbrown/quipu/commit/1d404f306dfbc64e2669b30edbde4c745b79ca4a))
- *(pack)* The published pack never ran the outward identifier scrub([2d7215c](https://github.com/scbrown/quipu/commit/2d7215c70f9596a48c3370ee0461f8e1b9342148))
- *(pack)* The TURTLE bundle leaked too — scrub every pack producer([76caa02](https://github.com/scbrown/quipu/commit/76caa02b1c0c22847fc8205005ed7663949734c9))
- *(test)* The anti-vacuity guard counted ASSERTIONS, not retractions([23f350d](https://github.com/scbrown/quipu/commit/23f350d6feab51489fc7c6535d3a8fbfd1c768f8))

### Miscellaneous

- *(conformance)* Re-derive the ledgers on this branch's HEAD([826b3b5](https://github.com/scbrown/quipu/commit/826b3b5d7254edfc13016b886f0bdab5fd2fe580))
- *(conformance)* Re-derive the ledgers and page on this HEAD([3e764ae](https://github.com/scbrown/quipu/commit/3e764ae2002beb055a0f08827fbdb2e6d9e26a1c))
- *(conformance)* Re-derive the ledgers and re-render the page([870a853](https://github.com/scbrown/quipu/commit/870a8538db87b17f55fec82207d6012b808865bb))
- *(conformance)* Re-derive on the post-#222 merge HEAD([e04e856](https://github.com/scbrown/quipu/commit/e04e8562afb126f5a952c256500c0b3863f47585))
- Release v0.5.0([768ebb8](https://github.com/scbrown/quipu/commit/768ebb84a7fe4b3abc16cd5a9f9aa29d46691910))
- *(conformance)* Re-derive the ledgers and re-render the page([ff0ed85](https://github.com/scbrown/quipu/commit/ff0ed85530ee401b051261361a955b9dca9c7c3d))
- *(conformance)* Re-derive on 23f350d, ledgers and page together([e67ae7b](https://github.com/scbrown/quipu/commit/e67ae7b5b36161db4baccc0be1c6a7489742c1c7))

### Bench

- *(watdiv)* --skip, because a PREFIX of the archive is not a homogeneous slice([22af9f0](https://github.com/scbrown/quipu/commit/22af9f053185bd0086be01efd1cebc6653a27593))
- Check a dataset is homogeneous BEFORE using it for a scaling curve([0d39d39](https://github.com/scbrown/quipu/commit/0d39d39eb0360ed316131b571d05f00d9878cc7a))
## [0.4.1] - 2026-09-11

### Documentation

- *(rdfs)* Delete the pre-fix loader comment that contradicts the loader([81dc516](https://github.com/scbrown/quipu/commit/81dc516825d2cce2647a51c18f0df047b4dc3563))
- *(reasoner)* Describe supported stratified negation([8f90d70](https://github.com/scbrown/quipu/commit/8f90d70ae8e7e92b00b1add9063452b9d91167ef))
- *(embedding)* The server's /knot DOES embed — this said it did not([f479c7d](https://github.com/scbrown/quipu/commit/f479c7dfd91b2aec49d68ff56f6a97659431c1ff))

### Fixed

- *(shapes)* Sanction named RDF schema declarations([c2e7a38](https://github.com/scbrown/quipu/commit/c2e7a380238dae9396ca980399a1dd57616e170f))
- *(share)* A LAZILY created table was undeclared, and the audits made declaring it impossible([d832129](https://github.com/scbrown/quipu/commit/d8321290ee1dab2e38dbd1a71497b45bc3a1a057))
- *(cli)* Honor explicit database for archive imports([17a3fbd](https://github.com/scbrown/quipu/commit/17a3fbdf8c1411afede1a50b435dd25abbfaf78c))
- Report ignored fields on tool HTTP requests([689dd96](https://github.com/scbrown/quipu/commit/689dd9698b1b6822dae0af6015cc6b60ff955585))
- *(conformance)* Derive the ledger at MERGE, not on the branch([7f437ba](https://github.com/scbrown/quipu/commit/7f437ba4900b09f5bb2fc30cf586700afc2d3445))
- *(conformance)* Gate the FIFTH suite, so derive-at-merge cannot publish a regression([abd9c0b](https://github.com/scbrown/quipu/commit/abd9c0be1446550b2ad9e6abf38d2dd04e04b84d))

### Miscellaneous

- *(conformance)* Re-derive ledgers on 81dc516([996c2fd](https://github.com/scbrown/quipu/commit/996c2fd061f1a5621a6e746174254fdf77357f90))
- *(conformance)* Re-derive the ledgers on this branch's HEAD([c88c99b](https://github.com/scbrown/quipu/commit/c88c99b53472efd0220bbd63b2d216e1c6d05306))
- *(conformance)* Re-derive the ledgers on this branch's HEAD([b0b3899](https://github.com/scbrown/quipu/commit/b0b389951febc8266476e60d8601cfc735d8137c))
- *(conformance)* Re-derive the ledgers on main's HEAD([e31697a](https://github.com/scbrown/quipu/commit/e31697a41eda659d98959b359dc1fd71375a1655))
- *(conformance)* Refresh ledgers for the documented source revision([419885a](https://github.com/scbrown/quipu/commit/419885a24166c31a4c6d555d6d505c4682de9434))
- *(conformance)* Refresh ledgers after CLI import fix([d5dad95](https://github.com/scbrown/quipu/commit/d5dad953cf609d1eece21008f51e8b89fee08f36))
- Release v0.4.1([fbe6f26](https://github.com/scbrown/quipu/commit/fbe6f26c80a30e05b237d15375cc45d19afa2782))
- *(conformance)* Refresh ledgers after HTTP field reporting([05b377b](https://github.com/scbrown/quipu/commit/05b377b46172e84b51b98c3edbd725f27cd66756))
- *(conformance)* Re-derive the ledgers on this branch's HEAD([864f11e](https://github.com/scbrown/quipu/commit/864f11e200d2b64dda1c472ad48797d080248b33))

### Testing

- *(conformance)* Make the fn3hdn arms standing tests, not something once run([1045171](https://github.com/scbrown/quipu/commit/104517132a5b3b83b04fe742bbce0e529b866f17))

### Reverted

- Revert derive-at-merge: it cannot push to a protected main([49b9adb](https://github.com/scbrown/quipu/commit/49b9adb37f6ec1e94872211ca223419bb16e610b))

## [0.4.0] - 2026-09-09

### Added

- *(repair)* Retract-only repair path for legacy transaction sources([ce6770a](https://github.com/scbrown/quipu/commit/ce6770a013267fcd13d034591f7bd6c05755464b))
- *(knot)* Valid time and transaction time are separate axes (#200)([fad5b6e](https://github.com/scbrown/quipu/commit/fad5b6efb7ea9966d441f129cb60b8ecc06caddb))
- *(metrics)* Observe share import trust and attestation verdicts (#201)([4ee494b](https://github.com/scbrown/quipu/commit/4ee494ba891e64f57ec28e24cda4c268bc6947e0))
- *(auth)* Support bearer rotation with a restart-safe grace deadline (#202)([9ed8d9d](https://github.com/scbrown/quipu/commit/9ed8d9dca7a84afcecf7ee33a29d3feb3e6c345b))
- *(owl)* A materialize action, so scheduled entailment has something to call (#203)([debdc93](https://github.com/scbrown/quipu/commit/debdc936367498342c3292be70a96a9c79e31c8d))

### Fixed

- *(store)* Every write path stamps a transaction source (#197)([456e4fc](https://github.com/scbrown/quipu/commit/456e4fcdf600f3dc2bb0b275e6c7e0f8b72bf81c))
- *(conformance)* Stamp producer provenance on every ledger([84ecc38](https://github.com/scbrown/quipu/commit/84ecc387d03bc03f2fcedcceb41674b2bed69a26))

### Miscellaneous

- *(conformance)* Re-derive ledgers and page on ce6770a([bc4a152](https://github.com/scbrown/quipu/commit/bc4a152474437cc1f6fd0f392c7e5941201234b4))
- *(conformance)* Re-derive the ledgers onto main's HEAD([d012326](https://github.com/scbrown/quipu/commit/d01232622bfb8cbf87499c4d924c5506a29636a3))
- *(conformance)* Publish CI ledgers from 84ecc38([ffe6327](https://github.com/scbrown/quipu/commit/ffe6327bd39bf594f4d5c3018ec92e0bd2884d62))

## [0.3.42] - 2026-09-06

### Added

- *(owl)* Implement owl:sameAs — asserted identities stop being inert([787b0b6](https://github.com/scbrown/quipu/commit/787b0b6747231bfdf8f383c29c83a377a5647ff7))
- *(share)* The declared set in code, with the audit a round-trip cannot do([ef3df57](https://github.com/scbrown/quipu/commit/ef3df5778baac75035379788882302dd5fbd0b12))



### Fixed

- *(owl)* Backtick ABox so clippy doc_markdown is green([0e31c7d](https://github.com/scbrown/quipu/commit/0e31c7d6e96c0415bfa7137a73aa7c5a16086796))
- *(owl)* Reactive materialisation must fire for an owl:sameAs write([409e675](https://github.com/scbrown/quipu/commit/409e6756f4407ccffd8cd352f25f19c9b2f01ba6))

### Miscellaneous

- *(conformance)* Re-derive the ledgers on this head([2502ca4](https://github.com/scbrown/quipu/commit/2502ca402400552ce4890c99e2f9d8bf3228e777))
- *(conformance)* Re-derive the ledgers on the merged head([b3d7fc4](https://github.com/scbrown/quipu/commit/b3d7fc445354f705745f7eac9a1c569624452575))
- *(conformance)* Re-derive the ledgers on the merged head([06986b0](https://github.com/scbrown/quipu/commit/06986b038c6af8febacb1cbcbc061c3b48d24bd2))
- *(conformance)* Re-derive ledgers and the published page on ef3df57([96e6006](https://github.com/scbrown/quipu/commit/96e60068e3c252a9d568a2c0b61ee180c9c2a301))
- *(conformance)* Re-derive ledgers and page on the post-#183 merge head([cc85c49](https://github.com/scbrown/quipu/commit/cc85c49c0f722d72df0fda63c8119820bda87106))
- *(conformance)* Re-derive ledgers and page on bd8a03f([dced6c1](https://github.com/scbrown/quipu/commit/dced6c102b4af0a33ae067183a9e4e03ce0c6697))

### Testing

- *(owl)* Give the equivalence fixture a store-resident-premise arm([34ea7c3](https://github.com/scbrown/quipu/commit/34ea7c321e6d219aac6c93031617658a3ce83bed))
- *(owl)* Condition 2 — make the fixpoint fixture SAY something about sameAs([2c31b0f](https://github.com/scbrown/quipu/commit/2c31b0ffcb5e85a5a656054cb0cc3c444ee85cbe))

## [0.3.41] - 2026-09-06

### Added

- *(share)* --destination internal, stamped into share_id([d03bc04](https://github.com/scbrown/quipu/commit/d03bc04922944909880104895cf8720c6349683d))



### Miscellaneous

- *(conformance)* Re-derive the ledgers on the rebased head([b01a395](https://github.com/scbrown/quipu/commit/b01a395700ef114d329c3a86ee3fd29e9737b837))
- *(conformance)* Re-derive ledgers on 21e7246([044e4bf](https://github.com/scbrown/quipu/commit/044e4bfcbab0c26c365b0ddb08ac9162528a30e7))

### Testing

- *(share)* Prove each delta file is INDIVIDUALLY scrubbed, not just that something refused([793ab25](https://github.com/scbrown/quipu/commit/793ab252eca9aaa404f0109725ae5ff3429eb804))

### Bench

- *(watdiv)* Port the bulk-ingest runner in, so rule 2 is satisfied([bce035f](https://github.com/scbrown/quipu/commit/bce035f2364542a8da0e153a9b5294e4a33d8adf))
- *(watdiv)* --limit, so store state can be held constant while the source varies([8271d0f](https://github.com/scbrown/quipu/commit/8271d0fcad9c1650d3f9fa4a23d1da3b71149797))

## [0.3.40] - 2026-09-06

### Added

- *(rdfs)* Rdfs7 carries literals — the other half of([93de4ed](https://github.com/scbrown/quipu/commit/93de4edeb066d1c28b7b37d3d2d7b577a010c8cf))
- *(entailment)* The marker separates FRESH from STALE, not just ABSENT from PRESENT([866c649](https://github.com/scbrown/quipu/commit/866c64951c50aa3d133943268693456e96d62f79))

### Changed

- *(mcp)* Move the entailment marker into its own module([3f32bb5](https://github.com/scbrown/quipu/commit/3f32bb545fcb6bebd072c4c7070406f2dc6b1b3c))

### Documentation

- *(conformance)* Say WHY each regime is a non-goal, on the page([fa49382](https://github.com/scbrown/quipu/commit/fa49382fe5a19d95eb246584b29f6671701e5f11))

### Fixed

- *(ingest)* ROOT by its IRI is still ROOT, and the id check could not see it([68157ae](https://github.com/scbrown/quipu/commit/68157ae5b7b02b89e4d2e2323f5bfd7f6ff2d725))
- *(share)* Gate attestation for wasm32, and document the tiers([91eceec](https://github.com/scbrown/quipu/commit/91eceec3b3df4da67eb4dce074d8675aabd3bea7))
- *(owl)* Bound the semi-naive dedup by candidates, not by attribute([921d265](https://github.com/scbrown/quipu/commit/921d265515e9edcd29c623dd7e6a7bfe5e1ad19d))
- *(owl)* Fence a doc example, and re-derive the ledgers on the rebased HEAD([f1aac59](https://github.com/scbrown/quipu/commit/f1aac5951758711da4301b2fbd42c3cdace8b4f3))
- *(sparql)* Clippy — drop the now-unused import and the deprecated parser call([383b623](https://github.com/scbrown/quipu/commit/383b6235b85d0410e518820911b3061c314d52b0))
- *(store)* Reset the WAL before the read pool opens, and expose wal_bytes([1218de0](https://github.com/scbrown/quipu/commit/1218de01f47c57f68b805b1c003a7586041a5bef))
- *(server)* Cancellable READ admission — the half that wedged the store([2b62fc2](https://github.com/scbrown/quipu/commit/2b62fc2730833ebfdd8ba460318240fb69ef7277))
- *(server)* Keep the read-admission sizing in admission.rs, and format([112099a](https://github.com/scbrown/quipu/commit/112099a9ca86c3b69348040ca99925d61fd13ca6))
- *(server)* Needless borrow in the extracted ReadPool::open([efca5e0](https://github.com/scbrown/quipu/commit/efca5e04be2049aa77730b9bd39fe739361ef565))

### Miscellaneous

- *(conformance)* Re-derive the ledgers on this head([554f76b](https://github.com/scbrown/quipu/commit/554f76bc23bdf4eb1808d50cb0ee845c36f3d716))
- *(conformance)* Re-derive the ledgers on f1aac595([586e498](https://github.com/scbrown/quipu/commit/586e49845da08c3d7f50e155a531cfb0ce612f47))
- *(conformance)* Re-derive ledgers on 33c81cd after merging main([d36106a](https://github.com/scbrown/quipu/commit/d36106a5ff2b2df8183c82a6f61d01441ecfd698))
- *(conformance)* Re-derive the ledgers after taking main in([7ed0027](https://github.com/scbrown/quipu/commit/7ed0027dcc0e8b036daff8647b0e97e18f19975b))
- *(conformance)* Re-derive the ledgers and page on this head([4393934](https://github.com/scbrown/quipu/commit/4393934cee84132eeadc5986c2fcccc8ecc05a85))
- *(conformance)* Re-derive the ledgers and page on this head([0840693](https://github.com/scbrown/quipu/commit/0840693dc5f9cd8acd1ab1b5ea23770c4116b8a5))
- *(conformance)* Re-derive ledgers on ce0b380 after merging main([c436187](https://github.com/scbrown/quipu/commit/c436187889f1f4d3a050e1dcb9b701c4ef92348a))
- *(conformance)* Re-derive ledgers on 1826f55 after merging main([243b7a1](https://github.com/scbrown/quipu/commit/243b7a1b2cd29a1497a4f308c30922656e703691))
- *(conformance)* Re-derive ledgers on 47c8f66 after merging main([822af0d](https://github.com/scbrown/quipu/commit/822af0dbec456f09b151db116f1ab26920d7a9ef))
- *(conformance)* Re-derive ledgers on b96a99d — the non-goal reasons land([7736d4e](https://github.com/scbrown/quipu/commit/7736d4e38e6563f7cba30fe50d2a0e022fb71d72))
- *(conformance)* Re-derive ledgers on f564857 after merging main([95bba47](https://github.com/scbrown/quipu/commit/95bba4708dbd45873a4363d2f89a95a3635e77d8))
- *(conformance)* Re-derive ledgers on efca5e0 after the clippy fix([e6a197e](https://github.com/scbrown/quipu/commit/e6a197e04068c4119e1353907627ffa5d088be4a))
- *(conformance)* Re-derive ledgers on 7727ca7 after merging main([ba64509](https://github.com/scbrown/quipu/commit/ba64509e33883fc160a4a4a7a2e2b09d4be19cb3))
- *(conformance)* Re-derive ledgers on c0ce740 after merging main([43fe0f2](https://github.com/scbrown/quipu/commit/43fe0f2f8e15cc3314c927d3e8f31520eb9c5cac))
- *(conformance)* Re-derive ledgers on d3d03eb after merging main([7cf3216](https://github.com/scbrown/quipu/commit/7cf32165b1db998ec8cf085176dbd9375ea1acc5))

### Bench

- *(oxigraph)* One-process Quipu-vs-Oxigraph harness that cannot flatter (#178)([01701f2](https://github.com/scbrown/quipu/commit/01701f255299de194aeb60849168a4b2aa195f88))

### Perf

- *(owl)* Semi-naive derive — materialize from the delta, not the whole store([fb5307b](https://github.com/scbrown/quipu/commit/fb5307b1964d1f0fde95575e11d2bcf50e521f6b))
- *(owl)* Scope the dedup read on BOTH axes so an index can serve it([5bb65c5](https://github.com/scbrown/quipu/commit/5bb65c5e1353524165aa5af1139e414739c8242a))
- *(owl)* Drop the dedup preload — it was the scan, and it was never needed([7724d7b](https://github.com/scbrown/quipu/commit/7724d7b7b84f745d9a35fd5365b9a41eded1f6d9))
- *(sparql)* ASK stops at the first solution([62a0076](https://github.com/scbrown/quipu/commit/62a00767d7153729f93087af49bd7c7b9c02d666))

## [0.3.39] - 2026-09-05

### Added

- *(share)* Wire the attestation verifier into import — it had ZERO callers([9ca7d54](https://github.com/scbrown/quipu/commit/9ca7d5403137f2ebbf80c5eee1061b5d0d366beb))
- *(cli)* `quipu ingest` — a streaming bulk load that refuses a short one([21f8ed9](https://github.com/scbrown/quipu/commit/21f8ed94e018f7e2396e708ce2816554c66a1a75))





### Fixed

- *(wasm)* Gate the attestation seam off wasm32 — the verifier is not there([16c8d08](https://github.com/scbrown/quipu/commit/16c8d086ca052e9f9a347640c9a9728c03bc0c1f))
- *(tests)* Gate ingest_cli on `shacl` — the binary is not built without it([1b18623](https://github.com/scbrown/quipu/commit/1b18623309602f0097ed7a6fe87efdb69deb4f3b))
- *(ci)* Run the owl tests, and give the three classes that failed a BFO root([cbf3d1f](https://github.com/scbrown/quipu/commit/cbf3d1fb0c7019c594214521df67b1cabe09385a))
- *(sparql)* An entailment regime must be a SUPERSET of the default answer([176ff15](https://github.com/scbrown/quipu/commit/176ff159fd6120afc8c9ce0bc457ef68a99c8c2a))
- *(rdfs)* Rdfs2 fires over literal-valued premises([a302ebb](https://github.com/scbrown/quipu/commit/a302ebb8fce6c1838c9b7ac18736b04fe603a616))
- *(share)* Drop the stray space runs from the two attestation notes([998d7e6](https://github.com/scbrown/quipu/commit/998d7e658fb0241cc583843df84a760229d82f8b))

### Miscellaneous

- *(conformance)* Re-derive the ledgers on this branch's head — and the numbers did not move([7ae4a2e](https://github.com/scbrown/quipu/commit/7ae4a2e6e835e78d6b7197ea6c515cc018361cfe))
- *(conformance)* Re-derive on 89c22f6 after merging main([10f8bc9](https://github.com/scbrown/quipu/commit/10f8bc977ae491f305f7f15a5e6275830b587c21))
- *(conformance)* Re-derive the ledgers on this branch's HEAD([4337220](https://github.com/scbrown/quipu/commit/43372205afdb762e3cdd6a7e5bcf5e879078db12))
- *(conformance)* Re-derive the ledgers on this branch's HEAD([d4cb64c](https://github.com/scbrown/quipu/commit/d4cb64cf8496a3e67e7d463006dfb0f792c44868))
- *(conformance)* Re-derive the ledgers and page on this head([93863c5](https://github.com/scbrown/quipu/commit/93863c5dba02c8477516f04ef63f5a33d7c22ba4))
- *(conformance)* Re-derive the ledgers on this head([b35b829](https://github.com/scbrown/quipu/commit/b35b8295b51061c306cd613e45dda91133d69dc2))
- *(conformance)* Re-derive the ledgers after the note-string fix([02e2a67](https://github.com/scbrown/quipu/commit/02e2a670c2f67651eb5020b7ca8491bbbcfc7096))

### Testing

- *(rdfs)* State the rdfs7 gap as a COUNT, not a paragraph (wu, #169)([31cadac](https://github.com/scbrown/quipu/commit/31cadaca977d085ebe8aa51af973d0e4f05f296f))

### Style

- Cargo fmt the rdfs2 literal-premise tests([df044b3](https://github.com/scbrown/quipu/commit/df044b3b8c557948fcfd5c191ca1ec6aa043ec86))

## [0.3.38] - 2026-09-05





### Miscellaneous

- *(conformance)* Repair main's stale ledger([b154582](https://github.com/scbrown/quipu/commit/b154582c184ddde7948df4d80bdf0857d703bc35))

### Demo

- *(align)* The alignment half of the sharing story, as a checked transcript([cbac8df](https://github.com/scbrown/quipu/commit/cbac8df761d1d8513ab528662bd9edbddbe46a69))

## [0.3.37] - 2026-09-05

### Added

- *(align)* A `quipu align` CLI verb — make src/align reachable([8212da0](https://github.com/scbrown/quipu/commit/8212da052ee65fec1e37e099bd6b7cda4722c69f))
- *(align)* REST routes and three MCP tools — the surface is now reachable([ea67440](https://github.com/scbrown/quipu/commit/ea674409daa98efad4a7ad27c6b90bcfb1540a8d))
- Add contributor knowledge and a mobile constellation explorer([d2807e2](https://github.com/scbrown/quipu/commit/d2807e2756e7bd388b6ce75e8b4b3dac6ccbfca7))
- *(mcp)* Entailment regime on tool_query, and a marker that says so([8233447](https://github.com/scbrown/quipu/commit/8233447ca788fd0438b804d92e693fe72863977d))
- *(align)* Count entities examined but unlabelled, so a zero says WHICH zero([84c4fab](https://github.com/scbrown/quipu/commit/84c4fabbe0edc989bd6d03be5986dcf6aeffec98))

### Changed

- *(server)* Assets owns its routes, so server.rs is back under the ratchet([db83628](https://github.com/scbrown/quipu/commit/db83628d9c743d567b4a84fff419bb8172ec1d5a))

### Fixed

- *(conformance)* PR mode for the ledger check, and the push trigger that never fired([0f63470](https://github.com/scbrown/quipu/commit/0f63470c29b119c643cb42e1b6eba299d581310d))
- *(cli)* Document `align` in --help; cargo fmt([8cea89d](https://github.com/scbrown/quipu/commit/8cea89db010ffd8aa0b25e09b2926cb13e1e1c89))
- *(server)* Re-export align tools at the crate root; own route module([0c54147](https://github.com/scbrown/quipu/commit/0c5414786ee021cc783c92c729f1765fd39f0d56))
- *(align)* Who owns the graph NAME decides what an absent graph means([735866f](https://github.com/scbrown/quipu/commit/735866f432f9bfc502c7e3374abdbe999e89bf94))

### Miscellaneous

- *(conformance)* Re-derive ledgers on 0f63470c([e3f3a10](https://github.com/scbrown/quipu/commit/e3f3a10893021173882b45690fec4ae51ee620a1))
- *(conformance)* Re-derive ledgers on the marker head([5908c90](https://github.com/scbrown/quipu/commit/5908c90c69bcd6a9adb1dc479dd8c78e2b45435a))
- *(conformance)* Re-derive ledgers on 326428c0([37263ec](https://github.com/scbrown/quipu/commit/37263ec2d2a8dff7419b477921a15a2ae9d9d91c))
- *(conformance)* Re-derive ledgers on 25336d1b([95544cc](https://github.com/scbrown/quipu/commit/95544cca8659621ebbbd838c984f101c456a21c9))
- *(conformance)* Ledgers for the constellation work([e295944](https://github.com/scbrown/quipu/commit/e2959449250c34cdf53aa225f509375319667628))
- *(conformance)* Re-derive ledgers on 84c4fabb([2a30071](https://github.com/scbrown/quipu/commit/2a30071587d5d44df3271a1f36a53fe4bbfb30ca))
- *(conformance)* Keep this branch's own ledgers through the merge([c3aa818](https://github.com/scbrown/quipu/commit/c3aa818443b789ba1e8ef70009fb3cb57e336205))

## [0.3.36] - 2026-09-05

### Added

- *(rdf)* Streaming chunked ingest, and a declaration that refuses a short load([c0058f4](https://github.com/scbrown/quipu/commit/c0058f4b26452f77947032412d3173d603bc7f06))
- *(align)* R2 — reach an alignment assertion without knowing it exists([5020433](https://github.com/scbrown/quipu/commit/502043357ba2c771d40164e16fb4b63489155510))
- *(conformance)* Let goal regimes EXECUTE, and derive the commitment([cd2672f](https://github.com/scbrown/quipu/commit/cd2672f7a89a0f1af7f1bf88258c39de81358caa))
- *(sparql)* Materialise the RDFS closure into the companion graph([328bfc5](https://github.com/scbrown/quipu/commit/328bfc58f6d9f93b14491e122e5a016eb96a5dda))
- *(cli)* --entailment rdfs answers over the materialised closure([c97b7cc](https://github.com/scbrown/quipu/commit/c97b7cccc5824f2a66207a5bda7db83870ec074f))
- *(conformance)* Ledgers record WHO produced them, and the page prints it([f2a174b](https://github.com/scbrown/quipu/commit/f2a174bc6e8a483d00aff499fffd82aa377748dc))
- *(conformance)* Answer RDFS-regime cases under the closure([9a3fbd5](https://github.com/scbrown/quipu/commit/9a3fbd576fbfc797a1e4ab4ccfc2dc9a8810b2a9))
- *(conformance)* --check now asks whether a ledger matches the code it ships with([4aa67ad](https://github.com/scbrown/quipu/commit/4aa67ad54dd76fc83dd4e8967d1596ba4d6004c3))



### Fixed

- *(import)* An exact name match is a PROPOSAL, not a silent IRI rewrite([baa9d98](https://github.com/scbrown/quipu/commit/baa9d9818b4754828e2a6ab30de76a7b508fc447))
- *(align)* R2 offers a VERDICT, not a command that does not work([6f4cfe9](https://github.com/scbrown/quipu/commit/6f4cfe9f60719f80ce68c3f0e76f785673219060))
- *(cli)* Extract --entailment into its own module; refresh the badge([3314294](https://github.com/scbrown/quipu/commit/33142943df02befca40fdeabdb9e94d13b0a8c45))
- *(conformance)* A failing CASE must not kill the step before the gate runs([c13e154](https://github.com/scbrown/quipu/commit/c13e1545938233a46f361a5d6d72df12a92b131d))

### Miscellaneous

- *(conformance)* Re-derive all five ledgers on the code they ship with([76591ae](https://github.com/scbrown/quipu/commit/76591aebad3ac2eeaeb0c4b5cfd1751728306dc6))

### Bench

- *(entailment)* Publish 23/35, from a CI-produced ledger([cccf2bd](https://github.com/scbrown/quipu/commit/cccf2bdc295eda3ae0b54da8b866ccf530479ad9))
- *(entailment)* 29/35 from a ledger that matches the code it ships with([cc181e9](https://github.com/scbrown/quipu/commit/cc181e9560b8dbe09837fd7f32ae2748739a1c8b))

### Style

- Order mod cli_entailment alphabetically([444028e](https://github.com/scbrown/quipu/commit/444028e6005d518c2247d85d3f60087a8e651753))

## [0.3.35] - 2026-09-05

### Added

- *(align)* Apply — decided mappings become owl:sameAs knots in an alignment graph (#127)([7020e86](https://github.com/scbrown/quipu/commit/7020e86ef9a7d79632582a72424dc23151e03045))
- *(align)* Store-backed enumeration, and a proposal that counts what it set aside (#132)([395b11a](https://github.com/scbrown/quipu/commit/395b11a383a75f274e3033a70b6f157c5b967b56))
- *(align)* Decide — the operator's judgement, applied to a proposed set (#137)([782122d](https://github.com/scbrown/quipu/commit/782122d519fb051df18829c8daae875929f2493e))
- *(share)* Pack_dir, and a wasm-callable delta that REUSES share-delta/v1 (#135)([5e5682f](https://github.com/scbrown/quipu/commit/5e5682f8c627bd0785450b6c2d1b164892825aac))

## [0.3.34] - 2026-09-05

### Added

- *(align)* SSSOM mapping set, propose and verify (#123)([2d048a8](https://github.com/scbrown/quipu/commit/2d048a8df40d85b484d12356c8a7355dea8f3090))

## [0.3.33] - 2026-09-05

### Added

- *(docs)* Run the repository's own knowledge pack in the browser (#116)([a33c50b](https://github.com/scbrown/quipu/commit/a33c50b8fe271b794c8b19eab573979c10a54a9d))
- *(docs)* Let the book page EDIT the graph and export it back (#117)([a284daf](https://github.com/scbrown/quipu/commit/a284daf2fe02f363dd6ff25b91b237954f1d541d))

## [0.3.32] - 2026-09-05

### Added

- *(auth)* Make the attestation replay set durable and savepoint-joined (#114)([64b63b7](https://github.com/scbrown/quipu/commit/64b63b7dbd2737ac962b14e94757781e405b2e6e))

## [0.3.31] - 2026-09-04

### Documentation

- *(sharing)* Prove the two-store story end to end([af5682f](https://github.com/scbrown/quipu/commit/af5682fb2ae8f4fd0b0849b72dbf235db2bb95c6))

### Testing

- Clean up temporary test directories([72f4990](https://github.com/scbrown/quipu/commit/72f49909e593024e30f03090c5851664f7565019))

## [0.3.30] - 2026-09-04

### Other

- Publish 10/10 SPARQL result formats([ab46b57](https://github.com/scbrown/quipu/commit/ab46b5730e5390e257213474a1bf731b7cf9b5b8))
- Add SPARQL query form transport defaults([3749cfc](https://github.com/scbrown/quipu/commit/3749cfcdea4f821b672c618eab9d3f06f7c13563))
- Satisfy full-bundle clippy([7ef18ea](https://github.com/scbrown/quipu/commit/7ef18ea0dbdbc54fb4a9e452213ce1fb23e6c945))
- Reach full SPARQL query protocol conformance([5b5e11f](https://github.com/scbrown/quipu/commit/5b5e11fe025af69c7c47633e1c2cd7aae148736c))
- Complete SPARQL protocol and update conformance([6f01994](https://github.com/scbrown/quipu/commit/6f019948eea02b25f4c4e311eae5e8410eb17c58))

- Add pinned SHACL and entailment ledgers([f34a712](https://github.com/scbrown/quipu/commit/f34a7120690bc75bdcbe90c06889b14ce168472d))
- Score W3C federated query suite([7f77b9b](https://github.com/scbrown/quipu/commit/7f77b9b350772ef33469cc4e496e60a3243ac2df))

### Added

- *(release)* Embed repository knowledge share([5459846](https://github.com/scbrown/quipu/commit/5459846ed8c4b965090940d41ad890a626b8be29))

### Documentation

- Sharing reference, and tests against two kinds of doc rot([148780a](https://github.com/scbrown/quipu/commit/148780aeb74de779be62820dc2cfa5cd452b993a))
- *(benchmarks)* Link conformance back to Sharing & Federation([48b31e4](https://github.com/scbrown/quipu/commit/48b31e4f9aaff7b5e9f64db4cfbc6420d74d8cf8))
- *(share)* Align CLI reference with text artifacts([ca3d3e9](https://github.com/scbrown/quipu/commit/ca3d3e9c28057f91d9b145b3939118caf2f8a3de))

### Fixed

- *(release)* Require conforming fresh-store share proof([78eb8a1](https://github.com/scbrown/quipu/commit/78eb8a1e3013f1e0f6de13c4d76b6c6cee9478b4))
- *(service)* Preserve RDF result term identity([304ebe2](https://github.com/scbrown/quipu/commit/304ebe21c13444baa053892d80b232a48d8a6e4f))
- *(ci)* Split source-size ratchet violations([7877c74](https://github.com/scbrown/quipu/commit/7877c74bcb5e9e0947428d6e3292c1f3401a669d))

## [0.3.29] - 2026-09-03

## [0.3.28] - 2026-09-03

### Other

- Implement language and datatype constructors([7c5c029](https://github.com/scbrown/quipu/commit/7c5c029f1aa3a8595ba98aeeab1dbba7e0d5617f))
- Publish 108 query evaluation passes([d2c258a](https://github.com/scbrown/quipu/commit/d2c258a108475af94466013d86fd70c8cac0b155))
- Evaluate date-time accessor functions([9b8ce87](https://github.com/scbrown/quipu/commit/9b8ce87636743c608c0eb6f070223897a862776d))
- Publish 116 query evaluation passes([4c2b430](https://github.com/scbrown/quipu/commit/4c2b430df08cce45479666bfcbc5a6953918c214))
- Evaluate conditional expressions([cc61bdf](https://github.com/scbrown/quipu/commit/cc61bdf84dc6282bebfa7238ab4008a00988740f))
- Publish 119 query evaluation passes([0d7355d](https://github.com/scbrown/quipu/commit/0d7355d1228e4ec2e9830ee2b56fa8c5ea8e015b))
- Evaluate runtime and datatype builtins([775fe7b](https://github.com/scbrown/quipu/commit/775fe7be9e6931505b2f2d2dc2155318ee42a64b))
- Publish 125 query evaluation passes([b33da15](https://github.com/scbrown/quipu/commit/b33da15c00823bd4272c6d1191fd9f772314f3c7))
- Preserve aggregate numeric semantics([c4c06c4](https://github.com/scbrown/quipu/commit/c4c06c4a89c011bec4ed541ece7146db585669b2))
- Publish 134 query evaluation passes([e2cb5a6](https://github.com/scbrown/quipu/commit/e2cb5a65fbe686e7ca389e47d725ea11d501ed76))
- Project boolean expressions([d38f77f](https://github.com/scbrown/quipu/commit/d38f77ff4c638a546e12a3231493a9fef54be329))
- Publish 135 query evaluation passes([13bdfb7](https://github.com/scbrown/quipu/commit/13bdfb7518039750a046aa9ce46b30848977fc8e))
- Evaluate MINUS graph patterns([69b889b](https://github.com/scbrown/quipu/commit/69b889b81f86bbb44aa243f071015c86e9b66b8d))
- Publish 142 query evaluation passes([4844044](https://github.com/scbrown/quipu/commit/4844044d7c4eecf3393df412a35dc10420dd538c))
- Complete zero-length path evaluation([6e31220](https://github.com/scbrown/quipu/commit/6e312207bcf00350d872cab7719e2c2b720f7dbb))
- Publish 144 query evaluation passes([b744ba3](https://github.com/scbrown/quipu/commit/b744ba3a28058e7fe282184c315160cee6c557a2))
- Resolve IRI builtins against query base([5a59e82](https://github.com/scbrown/quipu/commit/5a59e829fa43dd4d47c9945712b12cf981494543))
- Publish 145 query evaluation passes([eabee33](https://github.com/scbrown/quipu/commit/eabee339f83b1920d661d7a14d7a60600bf94769))
- Publish 150 query evaluation passes([5206b91](https://github.com/scbrown/quipu/commit/5206b9197109ba5bb8e75274e8b2f64ee0a35ba4))
- Publish 168 query evaluation passes([bff33d5](https://github.com/scbrown/quipu/commit/bff33d56e339078ebee461678818daa924d881f7))

### Added

- *(sparql)* Evaluate numeric arithmetic expressions([a0fc8fc](https://github.com/scbrown/quipu/commit/a0fc8fca0b89919d0fd11d567ffb178bdf819069))
- *(pack)* Verify and incrementally load repo artifacts([2c7675f](https://github.com/scbrown/quipu/commit/2c7675fa232378217d73d7fab03014e3887fd17e))
- *(sparql)* Evaluate numeric builtins([d3f9a19](https://github.com/scbrown/quipu/commit/d3f9a1926d02fa9f0ed00b86fc1114e8ac29d044))
- *(sparql)* Evaluate string builtins([88aed04](https://github.com/scbrown/quipu/commit/88aed0460791ffa99ae8f90bf21f1b2b7a8f783a))
- *(sparql)* Evaluate hash builtins([f910f24](https://github.com/scbrown/quipu/commit/f910f24fc72d91e99def68267a232533a5e3864b))
- *(cli)* Load W3C named graph fixtures([7895151](https://github.com/scbrown/quipu/commit/78951512a99cbf491fb06095bf71a55686f43c13))
- *(sparql)* Complete query evaluation conformance([07173bd](https://github.com/scbrown/quipu/commit/07173bd8f3bdbfe8af504074521e215126317840))
- *(share)* Load text qpacks by reference([d664328](https://github.com/scbrown/quipu/commit/d664328c565021b12d479cbb6a29cb8bc18ddf1d))
- *(share)* Canonicalize and describe share payloads([ef9e406](https://github.com/scbrown/quipu/commit/ef9e4068d851d1597bb572458f512c2488f3583e))
- *(share)* Add parent-bound delta artifacts([5179018](https://github.com/scbrown/quipu/commit/5179018fbbc6c8812eae004fe6be1e690609f80c))

### Changed

- *(pack)* Isolate verified load path([a349689](https://github.com/scbrown/quipu/commit/a3496898af390c95adc01c642469b8e4f26dcd65))

### Documentation

- *(conformance)* Publish 81 query evaluation passes([1a6e4d7](https://github.com/scbrown/quipu/commit/1a6e4d7989ee4b7e2f3440d5cee2bffcf6ac95dd))
- *(conformance)* Publish 96 query evaluation passes([2d52b45](https://github.com/scbrown/quipu/commit/2d52b45d5c429f2028910b370c76c26a1bdfb734))
- *(conformance)* Publish 104 query evaluation passes([5331256](https://github.com/scbrown/quipu/commit/53312569f1d437412b4d3fc055b399fae2e4e348))
- Tell sharing and federation as one primitive([312f48a](https://github.com/scbrown/quipu/commit/312f48aa3576b1c63286a6c5ecd1740e4e270023))
- *(share)* Publish unified artifact contract([a5a8444](https://github.com/scbrown/quipu/commit/a5a8444fd29fad8205ecfdd42a9223cfe737ec5c))

### Fixed

- *(sparql)* Support feature-unified pattern enums([c558b8e](https://github.com/scbrown/quipu/commit/c558b8ecddd13d00649a24698b6f7660b4c7d116))

### Testing

- *(conformance)* Compare CONSTRUCT RDF graphs([093d107](https://github.com/scbrown/quipu/commit/093d107622bea57b78109a579e500b5ce193db02))

### Bench

- Compare W3C IRIs by lexical value([dcd9a12](https://github.com/scbrown/quipu/commit/dcd9a12c2760e763c3ef4ee10add2d039df66c7e))
- Publish 77-case SPARQL evaluation baseline([6c2f33f](https://github.com/scbrown/quipu/commit/6c2f33f7dc9713a341d3094b503fb03f35136846))
- Publish conformance results, with gates that keep them honest([c76d5a1](https://github.com/scbrown/quipu/commit/c76d5a1316971e8635d784cbd739e82e49feeec9))

## [0.3.27] - 2026-08-25

### Fixed

- *(ci)* Restore file-size and changelog gates([652c4d8](https://github.com/scbrown/quipu/commit/652c4d887a33cd570d6d9a2c8fdcb158afb648d9))

## [0.3.26] - 2026-08-25

### Added

- *(pack)* Ship a pack in a designated term space with --space([d5ddb05](https://github.com/scbrown/quipu/commit/d5ddb0545fd8583aa01b9b58b5453ae1dbb86db9))
- *(governance)* Placement gate requires a backoffFormula on throttle effects([fedc261](https://github.com/scbrown/quipu/commit/fedc261e86e7f24a93bdbf17b7cc899fd7d5938f))
- *(governance)* Verify agent transition signatures at the write gate([beaca8a](https://github.com/scbrown/quipu/commit/beaca8a547bf5b79bfbde9a10bc1a13a5d4bac8e))
- *(federation)* Declared trust labels at the federation edge([f4623b0](https://github.com/scbrown/quipu/commit/f4623b051baf345fc68e07b765b777f8ff5342af))
- *(freeze)* Archive packs carry entity embeddings([71a0295](https://github.com/scbrown/quipu/commit/71a0295e0c004c272536127222f8367bf639aac7))
- *(config)* [[quipu.attachments]] mounts declared layers at open([3c0034a](https://github.com/scbrown/quipu/commit/3c0034a5bf9f8186559ecb09e612e5c5619292dc))
- *(vector)* Vector.backend selects the LanceDB backend in-binary([b70305e](https://github.com/scbrown/quipu/commit/b70305e7bd4cffdc7a83baf9365ba14cd7943027))
- *(audit)* Quipu audit namespace reports base-namespace drift([83f92f6](https://github.com/scbrown/quipu/commit/83f92f68fe9ff1b6ce1d2f4661bdb3c1f26b243f))

### Documentation

- Document quipu policy / quipu path CLI and the two /path/* routes([7fd8704](https://github.com/scbrown/quipu/commit/7fd870416c5d7dd548cdb0a063be7118416303e8))
- *(design)* Correct two stale implementation banners([5086291](https://github.com/scbrown/quipu/commit/50862914c15151abcbeddd949b986e07726d1a02))

### Fixed

- *(test)* Isolate cached_validator_retains_its_shapes from the global validator cache([8f40206](https://github.com/scbrown/quipu/commit/8f402060fefa749ff9d12dbe285da6b192b1d301))

### Miscellaneous

- *(beads)* Adopt the documented JSONL-only convention (jsonl export)([1650abf](https://github.com/scbrown/quipu/commit/1650abfdbae3a957be1f95ce6670933d63c0fa85))
- *(beads)* File six gap beads from the 2026-08-25 design-vs-impl survey (jsonl export)([2fb2c61](https://github.com/scbrown/quipu/commit/2fb2c61cb4fc8b5e31914e7c250e92bdb76ffcbf))

## [0.3.25] - 2026-08-24

### Added

- *(shapes)* Expose loaded class vocabulary([5c29abe](https://github.com/scbrown/quipu/commit/5c29abe1c9458b525ba5920535edc0a36d52a7dc))
- *(shapes)* Declare Chunk, Credential and BeadScope([12dec00](https://github.com/scbrown/quipu/commit/12dec007251e5117398dcf81bf1ef35a911b10ee))
- *(vocabulary)* Advise when a write types a node no shape governs([3524a82](https://github.com/scbrown/quipu/commit/3524a825020389d6908e1e6cb74e403dbaff2105))
- *(ontology)* Describe desired crew composition([5e05ebf](https://github.com/scbrown/quipu/commit/5e05ebf6dc8c02ec8b37e4e3ad8349c01e5f69a0))
- *(governance)* Tripwire policies — declare aegis:appliesTo, ship the path-boundary catalog([0ae7e88](https://github.com/scbrown/quipu/commit/0ae7e88e480d9fd1d5603a9f574fedb874e37267))
- DataKind label axis — categorical graph-kind dimension on the label lattice([f9e0ce7](https://github.com/scbrown/quipu/commit/f9e0ce7e0b790ae2da14c7e412d42226eaa3ef81))
- GET /graphs listing + include_kinds query widening([20e6676](https://github.com/scbrown/quipu/commit/20e66769cdb69aaebad4b0383871f0928cee65e0))
- Deep freeze — relocate a graph's full history into a composable read-only archive([df12db9](https://github.com/scbrown/quipu/commit/df12db93a416f267233e9b24319bd0a1c626650a))

### CI/CD

- *(shapes)* Run verify_shape_invariants — the gate was wired into nothing([d4206b7](https://github.com/scbrown/quipu/commit/d4206b7a245eccf88113014c983c69c3377392e4))

### Changed

- *(vocabulary)* Move the episode advisory out of episode/mod.rs([7596a1a](https://github.com/scbrown/quipu/commit/7596a1ab83ed51ac7dca327ebab1a31ef5071a10))
- *(read-model)* Split the applicability guard out to unbreak check-file-size([08be8a4](https://github.com/scbrown/quipu/commit/08be8a4c35f35a90c694567bcde66d54e5854923))
- *(read-model)* Split the index out, rather than raise the size baseline([afb8707](https://github.com/scbrown/quipu/commit/afb870792dfcfadcf9cb197cd5e131e4840e59da))
- *(episode)* Isolate description reconciliation([01e342e](https://github.com/scbrown/quipu/commit/01e342e3947b4f2f6aadfca3b6266ea0da1b3ce1))

### Documentation

- Document graph scopes and agent access order([c3c1a9d](https://github.com/scbrown/quipu/commit/c3c1a9d8df80f0954d0982290496bfc0c60a5beb))
- Catch the book and README up with the dataKind axis, tripwires, and episode description revisions([4c446aa](https://github.com/scbrown/quipu/commit/4c446aa38097c077a04456d2460a8ba48f39c2e4))

### Fixed

- *(ci)* Restore green ratchets and clippy([a2b1f42](https://github.com/scbrown/quipu/commit/a2b1f42acd50cb20fd57701ac8d1b9131cb61c22))
- *(ci)* Satisfy remote-feature clippy([9ef4f18](https://github.com/scbrown/quipu/commit/9ef4f1822603eb16ce31614f4b423e234b84476b))
- *(ci)* Baseline integrated reasoner growth([94faeeb](https://github.com/scbrown/quipu/commit/94faeeb91418c2db5e427abe2cb2fa3dd98ac306))
- *(shapes)* Stop I1/I2/I3 claiming coverage they never had([d3d9d8b](https://github.com/scbrown/quipu/commit/d3d9d8b33684afd6b708afe84df4166417be9761))
- *(shacl)* Repair an incremental write with the floor the store already holds([37f5c3b](https://github.com/scbrown/quipu/commit/37f5c3bb5efb0b97379edb34645aaa605073498f))
- *(read-model)* Check freshness against the database, not in-process bookkeeping([382ac15](https://github.com/scbrown/quipu/commit/382ac1555b63ab0056f5cd255d6e2dbd0812f11d))
- *(ci)* Rustfmt + doc backticks in read_model tests([8cd37f0](https://github.com/scbrown/quipu/commit/8cd37f0e1454433834f78572509d23578d6cb63b))
- *(ci)* Rustfmt read_model.rs too — the Format gate covers both files([8506e32](https://github.com/scbrown/quipu/commit/8506e32308e2ca3ed553b870cb0d90bdce0550d8))
- *(release)* Reject tracked files hidden by ignore rules([9f925cd](https://github.com/scbrown/quipu/commit/9f925cdfa7796e55e012358c2f8adeec35ba4eaf))
- Preserve canonical slash node paths in episodes([adb1b27](https://github.com/scbrown/quipu/commit/adb1b273f6287cfa4c99b0061dabbd817d8a209e))
- /episode graph field registers the graph instead of bare-interning (camayoc-s0h)([9401926](https://github.com/scbrown/quipu/commit/9401926b71d7364261ec714108f70eb1c9815176))
- *(deploy)* Serialize Quipu installs with attributed lock([8f042c3](https://github.com/scbrown/quipu/commit/8f042c36bbaa144753cee3d0b05f9b8cbde4c469))
- *(ci)* Count CODE lines in the file-size ratchet, and split the MCP manifest([3aa1327](https://github.com/scbrown/quipu/commit/3aa1327d986a432dddeb82393c877f0635e4ad62))
- *(ci)* Missing trailing newline in the file-size selftest([7d3aa2d](https://github.com/scbrown/quipu/commit/7d3aa2d41c93099bbc0a65070c56d705781999f9))
- Keep metrics off the writer queue([8264870](https://github.com/scbrown/quipu/commit/82648700e692139a4d669066d9077211b6fd9907))
- *(metrics)* Cap caller identities, not endpoint pairs([15cb77f](https://github.com/scbrown/quipu/commit/15cb77f1b50c336bfea828c9be8b1d0c17fc6b26))
- *(shapes)* Govern Concept and Component([e8c5e0c](https://github.com/scbrown/quipu/commit/e8c5e0c16876849220a176d7f99b666f478cf428))
- *(ci)* Restore wasm and file-size gates([fffa9ae](https://github.com/scbrown/quipu/commit/fffa9ae4a94ca074ab75cd2a580026fd5cb49032))
- *(ci)* Keep classified graph routes visible([8fb9f83](https://github.com/scbrown/quipu/commit/8fb9f839befaeb48f57fac8be1c6f0549ede3c7f))
- *(episode)* Preserve superseded descriptions([4cd620a](https://github.com/scbrown/quipu/commit/4cd620a7e5feaee071061c1e90a290df66a91684))
- Pooled readers compose frozen packs — sync against the registry on acquisition([eecdea9](https://github.com/scbrown/quipu/commit/eecdea984114d80ac6bf112f4dc6fc3145913319))
- *(episode)* Dedupe multi-type description revisions([b633a7f](https://github.com/scbrown/quipu/commit/b633a7f5888756ac00f11b9fb6d76cb0dc18d810))

### Miscellaneous

- *(beads)* Close quipu-uq2/-k7w/-cbh — graph kinds + deep freeze shipped (jsonl export)([1a0f911](https://github.com/scbrown/quipu/commit/1a0f911036a865e4d01ab571c70756924c1c41ef))

### Testing

- *(episode)* Cover legacy comment migration([94ab1cb](https://github.com/scbrown/quipu/commit/94ab1cb75b8be9c19b0137b7b84571f57a6e52ba))

## [0.3.24] - 2026-08-22

### Added

- *(wasm)* SQLite on wasm32 via rusqlite 0.40 — quipu-qd2 lands([6609c0a](https://github.com/scbrown/quipu/commit/6609c0ae842ddb504de21b4a343e88e34b3dbe63))
- *(wasm)* Measure wasm-vs-native throughput — quipu-ajz lands([da88223](https://github.com/scbrown/quipu/commit/da8822372f448aa9338a385165f639032ea2506f))
- *(wasm)* .db export/import and the pack round-trip — quipu-2l5 lands([38952e0](https://github.com/scbrown/quipu/commit/38952e0206d2cc5a4e6cef8b3c428dd9406cef40))
- *(governance)* Entity-grounded predicate vocabulary — candidateSource, groundingQuery, grounded match types, embedding/model tiers([5eeea9e](https://github.com/scbrown/quipu/commit/5eeea9ee7444e2f30107dc14fabe970727043e7a))
- *(governance)* Attach nearest decided DecisionRequests as scored precedent when minting([9cbc747](https://github.com/scbrown/quipu/commit/9cbc7477ef3200f1f14579295644db639b607477))
- *(governance)* Claimed-linkage verification — typed three-outcome check of aegis:implements claims([1589f18](https://github.com/scbrown/quipu/commit/1589f185ddd90843056f46fd42591e9fa48d8ada))
- *(governance)* Policy by example — exemplar linkage, advisory drafting scaffold, pre-creation backtest, reject-to-policy seam([0f46030](https://github.com/scbrown/quipu/commit/0f460300867c3d1bdd05045957e098179fd0ba39))
- *(server)* Expose graph registration and labelling over HTTP([f3d93e5](https://github.com/scbrown/quipu/commit/f3d93e596fe73570d99142e6b0bf9c7026a6dbba))
- *(context)* The pipeline says what the budget cut([9ce21ee](https://github.com/scbrown/quipu/commit/9ce21eef8763b4f95d61e9088c4a66aca0f6f1ab))
- *(ask)* Work-item disclosure rungs in the named-query catalog([c35fa39](https://github.com/scbrown/quipu/commit/c35fa394ede66df789688fa521c4f957a75708a3))
- *(path)* Golden-path analysis — grammar v1, provenance cone, backtest, draft (quipu-gp1..gp4)([8c150b1](https://github.com/scbrown/quipu/commit/8c150b1034d9089193f09a229393128626985bad))
- *(knot)* Route /knot writes to registered committed graphs([22b3569](https://github.com/scbrown/quipu/commit/22b3569d5673556e3baf4afa81c580fb5ddf2284))
- *(fork)* Persistent named forks — fork ROOT at any tx, promote through the gates([b636458](https://github.com/scbrown/quipu/commit/b63645817fdf842a81838f7e82a13e99f95567a0))
- *(events)* Record write refusals as queryable write.refused events([71440ff](https://github.com/scbrown/quipu/commit/71440ff13b5be216b3a0a2d4b450eca1156b8d32))

### CI/CD

- *(wasm)* The browser harness enters the matrix — quipu-ame lands([6cf8864](https://github.com/scbrown/quipu/commit/6cf886452450a2b634afe592ea122df5c10ecd58))

### Changed

- Shrink seven files past the size ratchet's full-scan baseline([8da0c7a](https://github.com/scbrown/quipu/commit/8da0c7a5b097948fedd95012e624e8361d9b78c5))
- *(namespace)* Bobbin: is the aegis base; delete dead bobbin.dev IRIs([ee0c5a6](https://github.com/scbrown/quipu/commit/ee0c5a623e2a5a2e95b530619c408cae8728dd18))

### Documentation

- *(design)* Verified headless wasm test harness; correct qd2/ajz triage([ccacf6e](https://github.com/scbrown/quipu/commit/ccacf6e1de79c8de328be73757863350642e0dfc))
- *(design)* Semantic, entity-grounded edit policies; timeline row; grounding pitch bead([9345228](https://github.com/scbrown/quipu/commit/9345228417cbbb58aaf275f61d5936fe7db5f130))
- *(design)* Rev 2 — drop the regex; tokenized membership and the embedding tier([5148da0](https://github.com/scbrown/quipu/commit/5148da05bbb90203808c0c65b30bbbfde1f176ec))
- *(design)* Further applications of similarity-as-grounding; claimed-linkage pitch([cca1ef3](https://github.com/scbrown/quipu/commit/cca1ef3826e8575891a2b27ad2ddca14897fa57a))
- *(design)* The identify-and-inform-before-refusing ordering; escalation-precedent pitch([19242e8](https://github.com/scbrown/quipu/commit/19242e8705236b1ef14bc50831ff0f603ada3414))
- *(design)* Policy by example — one gesture from an observed edit to a governed advisory rule([9bd745d](https://github.com/scbrown/quipu/commit/9bd745db0053754e92d9ccc8f19cb74af872c95f))
- *(design)* Policy-by-example status — quipu-side steps 1/3/4 built([b0a2e16](https://github.com/scbrown/quipu/commit/b0a2e16789f6101639253adbebe8c7a03c6eaf20))
- *(paper)* External measurement of the fast-plane consumer (§6)([67a7fc6](https://github.com/scbrown/quipu/commit/67a7fc62b13489be6488483f00b136f53eb3d2d8))
- *(agents)* Work and push directly to main([3ad7e25](https://github.com/scbrown/quipu/commit/3ad7e25877864331aceb0200712558d9c307f21f))
- *(design)* Golden-path blessing pipeline (design only)([7a85a20](https://github.com/scbrown/quipu/commit/7a85a20c8ac244746042cf280621270ac0b2d269))
- *(paper)* Cite ActiveGraph (Nakajima, arXiv:2605.21997) in related work([f1be5c7](https://github.com/scbrown/quipu/commit/f1be5c7cff8b85da42f730c29def0e72282cad3c))
- *(design)* Fork-at-any-event — semantics, gate routing, v1 scope([f4e6f5e](https://github.com/scbrown/quipu/commit/f4e6f5ea4c9e89673b8399b6fdfde6212ee910c4))
- *(design)* Named-graphs — retire the stale /knot deferral, scope the event-log claim([647db1c](https://github.com/scbrown/quipu/commit/647db1c125f7a63c9a6cee66121cb4a7456b6b16))
- *(design)* Multi-db-composition — aliases are built; GRAPH <attached-iri> is served([b8fb055](https://github.com/scbrown/quipu/commit/b8fb055f29fa46fe7956b267f7ddca9cea463582))
- *(design)* Policy-edit-hooks — a refused write now leaves a write.refused trace([6e0bd04](https://github.com/scbrown/quipu/commit/6e0bd047168f859d6af748de7a366afa2f46cce3))
- *(design)* Correct two banners the code outran — federation routing, read-model phases([b856018](https://github.com/scbrown/quipu/commit/b856018261397529edc14b3f872d917e21b0311c))
- *(book)* Document the fork surfaces and the graph/fork query params([ef76567](https://github.com/scbrown/quipu/commit/ef76567b0d3513e7dd50cdd3bb70edbb1422a509))

### Fixed

- *(lint)* Unnecessary_sort_by in rank write-back, red on CI's newer clippy([e4e565c](https://github.com/scbrown/quipu/commit/e4e565c4dcbf9866ff82117738b01faff3f9261c))
- *(governance)* Project ?layer in the placement SELECT; refuse escalating effects outside the escalation class([0328775](https://github.com/scbrown/quipu/commit/0328775c24747d9c647f64a285a42065d2b2c329))
- *(governance)* Re-mint expired DecisionRequests; accept only signed decisions from registered deciders([0cc3a05](https://github.com/scbrown/quipu/commit/0cc3a05a8d40b25e56ef9ac1ba697ee32d6b211d))
- *(labels)* Compare the cached trust rank in the drift sweep and verify it at read([6e59557](https://github.com/scbrown/quipu/commit/6e5955700b79182849deca1cbd3e4069c86b7b26))
- *(just)* Serve-fixtures was missing the server feature quipu-server requires([529b8b0](https://github.com/scbrown/quipu/commit/529b8b0d65dfbf87ef86f625ee42a34506436a9a))
- *(server)* Quipu-server did not compile under --features full([f5d9041](https://github.com/scbrown/quipu/commit/f5d90419bb261ac0fd08f5ca6b6c4fd6801f2956))
- *(resolution)* Honour quipu:distinctFrom, read the composed store, resolve a write in one pass([34bf864](https://github.com/scbrown/quipu/commit/34bf86469386a4ad2f64238cf52a562775a0deb0))
- *(shacl)* Graph-scope the store-context repair for named-graph knot writes([d0c24b7](https://github.com/scbrown/quipu/commit/d0c24b7f76982b9f7ca7fc06e862174da6ea6950))

### Miscellaneous

- *(beads)* File five governance-plane bugs found by doc-vs-code review([0aa1826](https://github.com/scbrown/quipu/commit/0aa1826b369ca9ec96b7e49b1c36bf5f603dd9e4))
- *(beads)* Export issues.jsonl with the five governance-plane bug beads([4f4c560](https://github.com/scbrown/quipu/commit/4f4c5605cf96068e018654ec61a99e591844b9a2))
- *(beads)* Export tracker state — all nine open beads closed([bb2d68e](https://github.com/scbrown/quipu/commit/bb2d68e0c6dd0c963c1f24c01f886312b0ccef0d))
- *(beads)* File progressive-disclosure and work-item-containment work (jsonl export)([5ea6d22](https://github.com/scbrown/quipu/commit/5ea6d22cdd70369696f3681d2b383fa49de479ae))
- *(beads)* Close the disclosure work that landed (jsonl export)([53b82c2](https://github.com/scbrown/quipu/commit/53b82c228fcdaabc882d16733541ff855ab1cdcf))
- *(beads)* Close quipu-oql — the read pool already fixed it (jsonl export)([0c008bb](https://github.com/scbrown/quipu/commit/0c008bbc63d316effed64d1b4c8dbf43a7337dc3))
- *(beads)* File golden-path gap beads (jsonl export)([ba3a003](https://github.com/scbrown/quipu/commit/ba3a003a38786a41fe8f1df232ff804ef9abbd2d))
- *(beads)* Close quipu-gp1..gp4 (jsonl export)([469c7f6](https://github.com/scbrown/quipu/commit/469c7f6e77482ef55504164ceea20817c90d5f56))
- *(beads)* File quipu-gp5 — fork-at-any-event ergonomics (jsonl export)([b5a9168](https://github.com/scbrown/quipu/commit/b5a91685bf78f0dd34a901b636e9a905203e8c96))
- *(beads)* File quipu-er1..er4 — entity resolution defects (jsonl export)([7b4f01b](https://github.com/scbrown/quipu/commit/7b4f01b016808d23759ddd6bf07023a1778a35d0))
- *(beads)* Close quipu-er1..er4 (jsonl export)([004e3d2](https://github.com/scbrown/quipu/commit/004e3d222ca1b03be2a9a69587bd94859f2f7139))
- *(beads)* File quipu-080 — SHACL type-context is ROOT-only for named-graph writes (jsonl export)([bc11cc8](https://github.com/scbrown/quipu/commit/bc11cc80ede13db4643dcb7b7ff55750deccfbb1))
- *(beads)* Close quipu-080 — SHACL repair context is now graph+ROOT scoped for named-graph knot writes (jsonl export)([fd3d6cd](https://github.com/scbrown/quipu/commit/fd3d6cd1270b6adce7d410aac9deb131bb09fbce))
- *(beads)* Close quipu-gp5 — persistent named forks with gate-routed promotion (jsonl export)([a7082cf](https://github.com/scbrown/quipu/commit/a7082cf9c0c4208352f23347a31b73d686055395))
- *(beads)* Close quipu-0d3 — write refusals recorded as queryable write.refused events (jsonl export)([37bfc06](https://github.com/scbrown/quipu/commit/37bfc06a33081d26177cd7176de45c7cab3647e8))

### Style

- Cargo fmt, and a missing final newline in three configs([c27e00f](https://github.com/scbrown/quipu/commit/c27e00f9eb8c31b52aa855556ce1edadfbf91d83))

## [0.3.23] - 2026-08-12

### Added

- *(portability)* Wasm-safe clock shim and std::fs gating (quipu-gsg)([8d573b8](https://github.com/scbrown/quipu/commit/8d573b8ce60b238a7621410f2606843e65e4c744))
- *(read-model)* Per-graph read models scoped to the derived layer (quipu-nip)([02c9a33](https://github.com/scbrown/quipu/commit/02c9a3354ef07688f87db18365b5c11143846615))
- *(graph)* PageRank write-back and PPR re-ranking (quipu-mq7, phases 3-4)([4aaad19](https://github.com/scbrown/quipu/commit/4aaad19ce3b529e21a2dba2110c913b3dbede21a))
- *(graph)* Temporal and counterfactual PageRank (quipu-bli, phase 5)([2b01ac1](https://github.com/scbrown/quipu/commit/2b01ac1e7b34cf6a940ef583c1565518d3ea393e))

### Documentation

- *(book)* Pages for the six shipped subsystems the book omitted (quipu-a08)([885f811](https://github.com/scbrown/quipu/commit/885f811626e5e9f0fdac732d57d3e37835cdf882))

### Miscellaneous

- *(ui)* Remove the unwired Leptos scaffold, record the decision (quipu-dzd)([1c35f8b](https://github.com/scbrown/quipu/commit/1c35f8b14a513ee8a3f1b031cc418d0b87fe8b9f))
- *(beads)* Triage quipu-qd2 as blocked on a wasm runtime([2df5635](https://github.com/scbrown/quipu/commit/2df5635e8d5f91276bd847308950d63910c7511b))

### Perf

- *(store)* Drop the never-chosen idx_eavt fact index (quipu-fcg)([e37eb74](https://github.com/scbrown/quipu/commit/e37eb7430b9845a8072bab7d72bb8373d62867be))

## [0.3.22] - 2026-08-12

### Added

- *(graph)* Scope project() to a named graph and memoize it (quipu-tz5)([7c35d8f](https://github.com/scbrown/quipu/commit/7c35d8f98024709d56c00a061123a30d11f0ca5e))
- *(events)* Opt-in event-log retention that honours consumer offsets (quipu-9z9)([77c0d68](https://github.com/scbrown/quipu/commit/77c0d6876961d47084ea0e651cfc36ee8c551c81))
- *(mcp)* Advertise the seven REST-only governance/overlay tools (quipu-227)([a717057](https://github.com/scbrown/quipu/commit/a7170578cdb010df921050bc2b59b31a4eca59e4))
- *(federation)* Route queries through the federated provider (quipu-tkh)([6d52884](https://github.com/scbrown/quipu/commit/6d52884db1d165b19a3e1aae2c3c7ebe272f8d31))

### Changed

- *(store)* Split mod.rs and ops.rs along their seams (quipu-bu3)([f459f57](https://github.com/scbrown/quipu/commit/f459f57eccc7b320cd1338617a351f63100a64a2))
- Green the file-size full scan — 6 files back under baseline (quipu-sd1)([835c9c8](https://github.com/scbrown/quipu/commit/835c9c8315c83006017017aed9a4b7c1f79b0f7d))

### Documentation

- Catch the stale banners and rosters up to the code([1e9ab04](https://github.com/scbrown/quipu/commit/1e9ab0464f9738ebc393aa2e123e0a5fa69b2259))
- *(book)* Document the 11 CLI commands the reference omitted([21d0078](https://github.com/scbrown/quipu/commit/21d0078e71970fe7699d82e347e880a612998754))
- *(book)* REST reference covers every route, pinned by a test (quipu-83v)([6f465d2](https://github.com/scbrown/quipu/commit/6f465d20de58a3e23a7e04145e634f8345930afd))

### Perf

- *(sparql)* LIMIT pushdown and selectivity-ordered joins (quipu-0lr)([bc4eec6](https://github.com/scbrown/quipu/commit/bc4eec6f69c0cd35c2d7a30679c33c0d79e04457))

## [0.3.21] - 2026-08-10

### Documentation

- Add the Zenodo DOI badge([964accb](https://github.com/scbrown/quipu/commit/964accbf1f03126b721494da88cbab978df08fe0))
- *(paper)* Cite the archived artifact DOI for the census numbers([313eeec](https://github.com/scbrown/quipu/commit/313eeec2b02087f33a52d80f47b174c85e74eb7b))
- *(paper)* Drop the Draft label from the title page([6cb012b](https://github.com/scbrown/quipu/commit/6cb012b4140893915b4bb31c7647389346749a66))
- Record the author ORCID, and catch CITATION.cff up to v0.3.20([cd7d12a](https://github.com/scbrown/quipu/commit/cd7d12abd7908c8c9274f2f21334e781b6652d35))

### Fixed

- *(paper)* Stop the figure boxes colliding([42adcd2](https://github.com/scbrown/quipu/commit/42adcd28ae18823821b4696335ab9c024201909c))

## [0.3.20] - 2026-08-10

### Added

- *(features)* Gate the HTTP stack behind `server` and `remote`([e05963a](https://github.com/scbrown/quipu/commit/e05963a9f614e5fe7680ddeace869ec80071a716))
- *(store)* In-memory read model over one graph's current facts([72ffa13](https://github.com/scbrown/quipu/commit/72ffa1316e77a7aea1ef307a719652ab75c55ddd))
- *(store)* Resident read model and the scope guard([848824f](https://github.com/scbrown/quipu/commit/848824fe6544f4ec850cb492d744eb325fbd04b5))
- *(sparql)* Model-backed pattern evaluation, off by default([36ae6f0](https://github.com/scbrown/quipu/commit/36ae6f0a42247fda744b824baf9a6fb92c17f97d))
- *(census)* Benchmark skeleton and committed-graph registration([f46829c](https://github.com/scbrown/quipu/commit/f46829cc4ab46e678672df3f029631f346e33a9e))
- *(census)* Execute phases 2-4 - recording, correction, composition([1668e8a](https://github.com/scbrown/quipu/commit/1668e8a882b21db1c3a78fd75f8a9ec21eeea6d8))
- *(census)* Phases 5-6 - amendment, as-of replay, in-store audit([c76c869](https://github.com/scbrown/quipu/commit/c76c869bd1fcab0fced74e4735762836040aab77))
- *(census)* External SARC checker arm (CEN-X1)([fd20532](https://github.com/scbrown/quipu/commit/fd20532f24b550ee34b61104106d76291e0e027e))
- *(census)* Census-in-the-wild - a real hank trace through the audit([fd8038c](https://github.com/scbrown/quipu/commit/fd8038c29e40856d614e6e5acdbb1293a6e6c493))
- *(census)* Agent arm - external writer against the gate([32eadc9](https://github.com/scbrown/quipu/commit/32eadc99839574d72587d2e34f007e29f6037e01))
- Run DEMM-Bench against quipu as a ninth evidence regime([38aced2](https://github.com/scbrown/quipu/commit/38aced23802c0b1c2d69c9698ccfff4629883e26))
- *(governance)* Seal verdict attribution into the signed evidence hash (Q-VERDICT-ATTRIB)([674dec3](https://github.com/scbrown/quipu/commit/674dec3398acd6fa1c13602a863371571f433ea5))
- *(census)* Repeat the agent arm across four models, three trials each([9346609](https://github.com/scbrown/quipu/commit/9346609a27d15110ec6bf47e1affb932c3b40060))

### Documentation

- Wasm support design — measured limits and the join ceiling([5859201](https://github.com/scbrown/quipu/commit/5859201b865ebddc30c86bb14b3c997ffc27d586))
- In-memory read model — query in memory, write to SQLite([f2e6a8e](https://github.com/scbrown/quipu/commit/f2e6a8e9aec4f291add87d86149ab162bbb76cda))
- Retract the project() superlinearity claim — it was cold-cache([2de8be7](https://github.com/scbrown/quipu/commit/2de8be767d3bd69f949daf6ea35df4e43685dc2a))
- *(design)* Add paper plan for a governed-bitemporal-store paper([3e8f515](https://github.com/scbrown/quipu/commit/3e8f5150b76b22c51bde408de8c18f7672e9d89b))
- *(book)* Document the in-memory read model([20c4147](https://github.com/scbrown/quipu/commit/20c414734579fd74b3d0469235c3f602c693494f))
- *(design)* Refocus paper plan on governance, bitemporality, strictness([83b4366](https://github.com/scbrown/quipu/commit/83b436630c42d6f132f23efda4b9cf034030831c))
- *(design)* Raise paper plan to contract + system + benchmark([bf8e5fd](https://github.com/scbrown/quipu/commit/bf8e5fdb95888101f0dd5199f71e31a2a3521c84))
- *(design)* Reframe paper plan as system-first([a95164c](https://github.com/scbrown/quipu/commit/a95164c912afac2b37288a457fe6680db1734bd0))
- *(design)* Add defaults comparison and GS1-GS6 principles page([81cab7d](https://github.com/scbrown/quipu/commit/81cab7d2fa159c7bc1262bbaeaa6ba1471a109e3))
- *(census)* Determinism note with measured hashes([107f57c](https://github.com/scbrown/quipu/commit/107f57c65b4850a9aee7f268bb8901077a94645e))
- *(paper)* LaTeX source - full draft from measured results([7b1fb2b](https://github.com/scbrown/quipu/commit/7b1fb2b0dda8b504208d141de642bf3d054dd4e1))
- *(paper)* Scalable fonts for pdflatex; TeX in the session hook([5226397](https://github.com/scbrown/quipu/commit/522639750c064157084ec893eb0710f08d385947))
- Change paper author to Steve Brown([1fc4742](https://github.com/scbrown/quipu/commit/1fc47426f0e946af626bdc69a55e0edfa8c108f9))
- *(paper)* Figures, tables, and the impartiality framing for the DEMM run([4bbe270](https://github.com/scbrown/quipu/commit/4bbe270a0585e31a347e4b106b63a1295bcda710))
- *(demm)* Package the upstream DEMM-Bench regime contribution([59f95a5](https://github.com/scbrown/quipu/commit/59f95a5bfe5162a27f7234bd9437be08d2ed2ac6))
- *(paper)* Cite the SARC successor line and gloss the audit notation([4d72cbe](https://github.com/scbrown/quipu/commit/4d72cbed39659ce8dca7edeebda49c31cf33d2ea))
- *(paper)* Cite ForCoding as practitioner-side D4 convergence([8b2210d](https://github.com/scbrown/quipu/commit/8b2210d64c83f864daf8ed36d10ba022510c4e94))
- *(paper)* The governed structural writer is now Yupana([99e996e](https://github.com/scbrown/quipu/commit/99e996e0f4e9eea0bbf2d567cf857e297a77e208))
- *(paper)* Footnote the stack's deployments, kept light([c8f4760](https://github.com/scbrown/quipu/commit/c8f47602e532e186d35d8181c4fc7654ba0dc4ce))
- *(paper)* Address adversarial-review findings([f132da2](https://github.com/scbrown/quipu/commit/f132da2e8b983e14f98a8f1cbc446963ce358d60))
- *(design)* The signing plane — governing the trust root like everything else([fd96239](https://github.com/scbrown/quipu/commit/fd962394d08664be702a6ca0ae8fffc6d3ee5b3b))

### Fixed

- *(ci)* Make the file-size check a working ratchet([89612a9](https://github.com/scbrown/quipu/commit/89612a90898d308d4e71e9029796b0cdc25df41d))
- *(deploy)* Carry the 'server' required-feature in FEATURES and the t1u2h gate floor([c5a4755](https://github.com/scbrown/quipu/commit/c5a475598295d47b6180fea15757e774f7e0d8d8))
- *(demm)* Match baseline semantics to the DEMM-Bench paper and temper the paper claim([cea41f7](https://github.com/scbrown/quipu/commit/cea41f71abe2e1fef102a25368205f65d8df4867))
- *(hooks)* Exclude the upstream demm patch from whitespace fixers([a956fe9](https://github.com/scbrown/quipu/commit/a956fe9567a2540358b75e5fd48846b7ae1e9073))
- *(paper)* Render dashes that were silently dropped from the PDF([f825dc9](https://github.com/scbrown/quipu/commit/f825dc9d2085ff8c8c9a043f370e246c9c167545))
- *(ci)* Correct release changelogs automatically, and fix the 1.97 clippy lint([2bb770a](https://github.com/scbrown/quipu/commit/2bb770a1fa25e97e152ee3aec71f7339dddad59f))

### Miscellaneous

- *(beads)* Tidy bd init artifacts([1b080cf](https://github.com/scbrown/quipu/commit/1b080cf87f0090a81740df9cd38ca009df929770))
- *(claude)* Install docs toolchain and build quipu in remote sessions([7caa122](https://github.com/scbrown/quipu/commit/7caa122df5f3bd29b03e1afef429594418b07e42))
- Add citation and Zenodo deposit metadata([d0d5fb1](https://github.com/scbrown/quipu/commit/d0d5fb1d33ba6620d452436b1cde00a99bf55c02))

### Perf

- *(store)* Memoize the term dictionary([0f7d363](https://github.com/scbrown/quipu/commit/0f7d363906e66cdfb7b5dea0c16feb7b057689f4))
- *(store)* Bound the term cache([ed4fcdd](https://github.com/scbrown/quipu/commit/ed4fcddbd801d367fe6553b6e0e8fc6dddaa7157))
- *(sparql)* Hash-join BGPs through the read model, on by default([8872abd](https://github.com/scbrown/quipu/commit/8872abd3b07be1161c79f8316377dedafaec8b06))

## [0.3.19] - 2026-08-07

### Added

- *(server)* Expose the OWL ontology engine over REST as POST /ontology([c40e86e](https://github.com/scbrown/quipu/commit/c40e86e704eb28bb1c5a52a60851677c299dd7dd))
- *(owl)* Materialize rdfs:subPropertyOf — it was parsed and then dropped on the floor([2bbcd4b](https://github.com/scbrown/quipu/commit/2bbcd4b05a6f571be9fd0fd84a1df8cd905b4f2c))
- *(owl)* Wire Ontology::validate() into the write path, and correct the doc that claimed it already was([91d94e1](https://github.com/scbrown/quipu/commit/91d94e14d663bdbf2a430c3bb392617a3f0792fb))
- *(server)* Register the reactive reasoner so derived facts stay fresh on write([9c04b20](https://github.com/scbrown/quipu/commit/9c04b20026bac0badbf9a7e08e8a9e2e7e3269bc))
- *(shapes)* Land the declared class hierarchy, and say what actually makes it work([fd05e71](https://github.com/scbrown/quipu/commit/fd05e71f889b7c14ab42e6bbe220df0d239cc050))
- *(shapes)* Govern Host, OperationalRule and Capability([ec1f082](https://github.com/scbrown/quipu/commit/ec1f0825664015ea38e274a0566b9f1738be8c8e))
- *(shapes)* Govern CodeModule in_repo as a walkable IRI([302080c](https://github.com/scbrown/quipu/commit/302080c750238c6325e06f01c499af6eb73c395f))
- *(shapes)* Govern Service and Tool, and make I8 fatal([8c627de](https://github.com/scbrown/quipu/commit/8c627deb3238c1a939563697dc9cf4cab41f39b5))
- *(shapes)* Commit is subsumed by GitCommit, as a LIVE rule not a one-shot materialization([c8c4d53](https://github.com/scbrown/quipu/commit/c8c4d53532e46761943ceb592e123cc75c7eccce))
- *(metrics)* Attribute request time to the CALLER, and make restarts visible([26d3027](https://github.com/scbrown/quipu/commit/26d3027f3c67072eebafd34bd667a79c6cfda0fa))
- *(metrics)* Separate store WAIT from store HELD, so causation stops reading as suffering([43e5c20](https://github.com/scbrown/quipu/commit/43e5c20a9e24334c05204bfb91da26133e9c4284))
- *(shapes)* Require rdfs:label on the four code-entity classes([2c3badb](https://github.com/scbrown/quipu/commit/2c3badb22f06fc541d2fba717d9f9a622cef3459))
- *(episode)* Report WHAT an ingest did, so an idempotent retry stops reading as a failure([f323477](https://github.com/scbrown/quipu/commit/f32347754e3ba1276ac652b5c9d51cd3bd5872fd))
- *(store)* Term spaces — the registry and space-aware allocation (quipu #74)([ae19939](https://github.com/scbrown/quipu/commit/ae199392eb06f8c39f787ee9dc4e5de66ad3cbd8))
- *(store)* Quipu db respace — offline term-space remap (quipu #74)([41ca407](https://github.com/scbrown/quipu/commit/41ca4078696277d2daf32cf1ba75fd5fe91f9fba))
- *(store)* ATTACH read-only layers — mount, verify, register (quipu #75)([8ead674](https://github.com/scbrown/quipu/commit/8ead674dd89dd9e60eeb0fe07e89f5b5e7864455))
- *(store)* Facts_source union — composed reads over attached layers (quipu #75)([df4fffb](https://github.com/scbrown/quipu/commit/df4fffb35d7c58689ce168af8cf6f44f2ad89441))
- *(store)* Term aliases — the alias table, lookup_all, and the adversarial fixture (quipu #76)([958d028](https://github.com/scbrown/quipu/commit/958d0288f8f78dc1cb3081cc259fe0303519c5c5))
- *(store)* Resolve aliases across query term spaces (quipu #76)([ab5235b](https://github.com/scbrown/quipu/commit/ab5235b814ef3e739e58f6d50364634a5f01d110))
- *(store)* Import graphs with eager term remap (quipu #85)([e546365](https://github.com/scbrown/quipu/commit/e5463652bd1fdf08f73e534303537590aff7e2b1))
- *(pack)* Unpack and surface attached manifests (quipu #82)([435e86c](https://github.com/scbrown/quipu/commit/435e86cdd89b5014dfb503403f093cd61a5ed33b))
- *(pack)* Verify attachments and warn on embedding drift (quipu #82)([603809a](https://github.com/scbrown/quipu/commit/603809ad2589e1bac88cd3c8ec9eff2c3f68b8b3))
- *(store)* Fail loud on cross-db transaction time (quipu #77)([b937edf](https://github.com/scbrown/quipu/commit/b937edf32ed01c2190351560852c65d5ae16d2ed))
- *(sparql)* Scope property paths to named datasets (quipu #36)([32c5ac8](https://github.com/scbrown/quipu/commit/32c5ac8d4c0d250677596ad11797d3a5db709a25))
- *(reasoner)* Evaluate within one named graph (quipu #36)([743ec21](https://github.com/scbrown/quipu/commit/743ec21914aaac4bc895be945708f2cf3f9b9dd7))
- *(episodes)* Support atomic snapshot replacement([d63b714](https://github.com/scbrown/quipu/commit/d63b714943d3f0939578890d1a275097804e5d0d))
- Atomically replace knot snapshots([628d015](https://github.com/scbrown/quipu/commit/628d0151342e1c238f41139987fc30f23132589a))
- *(labels)* Add durability and fact derivation methods([93f9a92](https://github.com/scbrown/quipu/commit/93f9a920fca1726bd3a6f4900fa999a95c707304))
- *(shapes)* Govern text rules([a5eb73b](https://github.com/scbrown/quipu/commit/a5eb73b5d133ec546b30a32b456ef8c6f3df0a47))
- *(owl)* Author functional and disjoint axiom sets([6d58d9a](https://github.com/scbrown/quipu/commit/6d58d9a8d2afcf357a970e6cce4ce2a702176cdf))
- *(owl)* Author safe topology range axiom([1c59bcc](https://github.com/scbrown/quipu/commit/1c59bccba6d9f5515bf0f2338fc182894fdfb631))

### Changed

- *(store)* Remove superseded attached-only refusal (quipu #76)([f3f017a](https://github.com/scbrown/quipu/commit/f3f017a510d07e9667f9deddf22e59ef9bfe380e))

### Documentation

- *(design)* Statement identity, edge properties, and bounded paths([905d12e](https://github.com/scbrown/quipu/commit/905d12e75323c21a327ef7682fcaa449a1200753))
- *(rest-api)* Document the alias write path, /set, and the audit-trail params([4c31f33](https://github.com/scbrown/quipu/commit/4c31f331d9f0213e0adb5b6316d801971f3529a7))

### Fixed

- *(version,deploy)* Report every compiled feature, and refuse a featureless binary([44af8a7](https://github.com/scbrown/quipu/commit/44af8a7565b423c430f36ae14544f5e535ab5f4b))
- *(deploy)* Anchor the feature stamp on a versioned marker — the bare pattern matched binary noise([45a84b2](https://github.com/scbrown/quipu/commit/45a84b29cc3af1708179ba29573063235a4ec251))
- *(owl)* Carry owl.validate_on_write from config into the store — the flag was unreachable([d7510d7](https://github.com/scbrown/quipu/commit/d7510d7493037ab82a2f9ed761ed7feeb4581e01))
- *(owl)* Supersede a functional property on update instead of rejecting it([50b117a](https://github.com/scbrown/quipu/commit/50b117aa844cb001ecdb28b3ed9bc2e6ab513232))
- *(episode)* Resolve foreign-vocabulary edge predicates, refuse what cannot be represented([73928f3](https://github.com/scbrown/quipu/commit/73928f3cc30593252ccecc5c4874a884074326bf))
- *(ci)* Clear the two clippy lints that have held main red for ~17h([a50e268](https://github.com/scbrown/quipu/commit/a50e26877a2d1bee4f53a595e9c0e7c6b848b5da))
- *(episode)* Refuse a comma-separated node type instead of minting a junk class([2294491](https://github.com/scbrown/quipu/commit/229449178d74b75e650efa0f0aec8c911ed588ea))
- *(reasoner)* Constants in body atoms are a SELECTION, not an error and not a no-op([dd7860c](https://github.com/scbrown/quipu/commit/dd7860c009e4e0059f524e81adb2817021b60b8c))
- *(server)* An auth refusal must SAY it refused — 401/403 returned a zero-length body([4b4eee8](https://github.com/scbrown/quipu/commit/4b4eee81c7b7c6bef1763d99589b384a021e3ecf))
- *(server)* Scope the /project explanation to /project([1760904](https://github.com/scbrown/quipu/commit/1760904dc6cd02220212a4590f0bd0dfbab74c5b))
- *(shacl)* Validate a write against the store, not just its request body([7e29558](https://github.com/scbrown/quipu/commit/7e29558af53f95157c5bf9618060b35ac97e8733))
- *(lint)* Backtick SQLite in read-pool doc comments, alias the tool-case tuple([0be1d5a](https://github.com/scbrown/quipu/commit/0be1d5aa3f96365b8b703111f4dd5ac662c9011a))
- *(ci)* Restore the --no-default-features build and clear -D warnings([c7221f8](https://github.com/scbrown/quipu/commit/c7221f8f9cb403ef5fa3eb03ddd6c14f7c8ac9d1))
- *(sparql)* Keep alias dedup linear on wildcard scans([48d905b](https://github.com/scbrown/quipu/commit/48d905b944360c23e5148b1ce91104bcadc8b25c))
- *(derivation)* Satisfy full-feature lint([b7e0c56](https://github.com/scbrown/quipu/commit/b7e0c56ad7b0ea6b3e2b8750ffc9fb5389ce4212))
- *(owl)* Apply domain and range on new writes([f1943b5](https://github.com/scbrown/quipu/commit/f1943b5a4577a6ab720073e6e261a2809d9dd8dd))
- *(ci)* Compile staged writes without owl([a19536f](https://github.com/scbrown/quipu/commit/a19536fd868ee2b6fe53d950285561998b7e5982))
- *(graph-view)* Bound edges with a budget — node cap alone no longer bounds the payload([3831b2a](https://github.com/scbrown/quipu/commit/3831b2a48f69ea4c3b33d998151309fb0089b498))

### Testing

- *(shacl)* Pin the subset property on an episode-shaped payload([d7849b0](https://github.com/scbrown/quipu/commit/d7849b0003dc45c0ab5a6c81b4fb5ea4f1474cc9))
- *(shacl)* Label the valid code-entity fixtures per the tightened shapes([c2d0929](https://github.com/scbrown/quipu/commit/c2d092983227eabf4102b74866d17049d2ecc663))
- *(shacl)* Make the code-entity negative tests prove WHICH constraint fired([779512f](https://github.com/scbrown/quipu/commit/779512f7d90106b2bd1251599297d448cb9840ee))
- *(shacl)* Pin root shapes across named graphs (quipu #36)([872de7b](https://github.com/scbrown/quipu/commit/872de7beb08400f58009b6b5f09b642cbf90b681))
- *(episodes)* Pin snapshot removal with external refs([211e876](https://github.com/scbrown/quipu/commit/211e87612e0cd74cb08593bf779a7be4c0731e02))

### Perf

- *(server)* Serve reads from a read-only connection pool([2f9ee0b](https://github.com/scbrown/quipu/commit/2f9ee0b05ac169ec74353d7a6974fa8e484fb828))

### Style

- Rustfmt src/server.rs([60e9c73](https://github.com/scbrown/quipu/commit/60e9c73b3701737e4979ae9a7eb034d44046df2a))
- *(metrics)* Cargo fmt + clippy doc_markdown([4b55218](https://github.com/scbrown/quipu/commit/4b552189c17b616ef289c21592e0861b708a39ad))
- *(episodes)* Apply stable rustfmt([14e6628](https://github.com/scbrown/quipu/commit/14e66287ac3d491c6e18d3fb6f561a2eeabcf7cb))

## [0.3.18] - 2026-08-03

### Added

- *(scripts)* Ingest sibling repos as code and doc entities([f44e79d](https://github.com/scbrown/quipu/commit/f44e79db801ae0bad677229db7342152c404359f))
- *(ui)* 3D Datalinks view over the prerequisite DAG([1a83e48](https://github.com/scbrown/quipu/commit/1a83e48037898050b11fbf2fee0c6903e58ac521))
- *(docs)* Publish the Datalinks demo to GitHub Pages([1ca9832](https://github.com/scbrown/quipu/commit/1ca983226eb27931c693fcdd38ab9f488f12f94f))
- *(governance)* SARC constraint metadata and class-placement conformance([fd3e6f8](https://github.com/scbrown/quipu/commit/fd3e6f8ac3bbf7d4482988ec8d1ebc1f652a6da1))
- *(governance)* Persist the write-gate verdict as a signed fact([5e7a316](https://github.com/scbrown/quipu/commit/5e7a316126c9c8fdbfcf268fb4c1d88b9e351b4f))
- *(governance)* Escalation router — bounded, actionable human oversight([fbf8be7](https://github.com/scbrown/quipu/commit/fbf8be7c2b013dfea84440893dddc4635a11e8da))
- *(governance)* Authority intersection over named graphs (SARC I5)([01fef79](https://github.com/scbrown/quipu/commit/01fef793a825c8eb83723c5e6ef78826cf27f061))
- *(governance)* The T ⊨ Σ audit checker, and a CLI to run it([888cac9](https://github.com/scbrown/quipu/commit/888cac967ffe5dc9b2a801086ecf0beff9e91c7b))
- *(governance)* The dispatch-graph inventory (SARC I7)([ac60931](https://github.com/scbrown/quipu/commit/ac60931aff48377c6d50f87b406123f511b279bc))
- *(governance)* Check the claimed hosting layer against the record (I6)([0847114](https://github.com/scbrown/quipu/commit/084711461bb22faa69185b00cdd2fac4aedaa48a))
- *(governance)* Replay — what a window says about promoting a rule([473aa8e](https://github.com/scbrown/quipu/commit/473aa8ed8be8d9625664a75ddd3a8ee8c8e509f0))
- *(governance)* Reassemble the attribution tree (SARC §9.5)([cab967f](https://github.com/scbrown/quipu/commit/cab967f320240b5df72a8be5221f25e8a4a581de))
- *(governance)* Constraint inheritance and trust boundaries (SARC §9.5)([6a7a9a8](https://github.com/scbrown/quipu/commit/6a7a9a831bc49ca2f4f22e2f6bbf17349901b26d))

### Documentation

- *(ci)* The changelog gate is dark per HEAD-COMMIT author, not per PR author([9be5a84](https://github.com/scbrown/quipu/commit/9be5a8490bbeaf377733fc912b673ab9e6426586))
- *(ci)* A hand-corrected release PR is discarded, and every generated one is bad([03e3231](https://github.com/scbrown/quipu/commit/03e323194d4b578dead277ef938469cd7f2c90e7))
- *(design)* Spatial explorer for Quipu graphs([72d09b8](https://github.com/scbrown/quipu/commit/72d09b8dabe15e2354dd2885f43be8b7634b3080))
- *(design)* SARC gaps as Q-SARC-* backlog beads([0ac14bc](https://github.com/scbrown/quipu/commit/0ac14bce5d88d2e71dc5aa6b699a2de697a1c985))
- *(design)* Cite SARC properly in the conformance section([efa2a4c](https://github.com/scbrown/quipu/commit/efa2a4c1a46baafc53be247c77a9d06c0fff8a74))
- *(shapes)* Describe the governance plane's vocabulary (Q-SARC-VOCAB)([a795998](https://github.com/scbrown/quipu/commit/a79599878f7b6ced4c29860c14eeb0f8549d93ac))
- README and backlog catch up with the governance plane([01be9a5](https://github.com/scbrown/quipu/commit/01be9a5de4214b930e1f83515f4b8b151069b1cf))

### Fixed

- *(release)* Take the version baseline from our git tags, not a stranger's crate([fbfe1b5](https://github.com/scbrown/quipu/commit/fbfe1b57cf1f88220498b26794278439a22072a9))
- *(governance)* Enforce the safety enums on the write path, and describe the vocabulary([bc1ffaa](https://github.com/scbrown/quipu/commit/bc1ffaab089c666f602dac007db0bc0c57599580))
- *(changelog)* Regenerate the 0.3.18 section — release-plz dropped 8 commits([babb13a](https://github.com/scbrown/quipu/commit/babb13ae28adbbc10e8c6625562e73df79ffeaff))
- *(clippy)* Inline the format arg CI's --all-targets clippy rejected([8562c30](https://github.com/scbrown/quipu/commit/8562c30ed89c7b3a697df34e44841b7bdfa9e0a4))

### Miscellaneous

- Release v0.3.18([330fd08](https://github.com/scbrown/quipu/commit/330fd0807be060aa7a6c11d863f1faa68d923864))

### Reverted

- *(ci)* The release-pr/release reorder did not fix the changelog dump([792a9a2](https://github.com/scbrown/quipu/commit/792a9a29427f2a7b6bbe9812cbf5b11dffd8aa32))

## [0.3.17] - 2026-08-02

### Fixed

- *(ci)* The changelog guard never ran, and could not have failed if it had([7e3e503](https://github.com/scbrown/quipu/commit/7e3e5033da2149bda01903f8bd381319aa959514))
- *(ci)* Narrow the changelog exemption that let real commits go undocumented([d272576](https://github.com/scbrown/quipu/commit/d272576bafd742456bcbcec0ac06e74d3e635662))

## [0.3.16] - 2026-08-02

### Added

- *(sparql)* Announce rdfs:subClassOf inference in the query response([531098f](https://github.com/scbrown/quipu/commit/531098f6f6a3f90df25864804aef08987faa989e))
- *(shapes)* Shape SearchService, and catch the gap no count can see([c21c61d](https://github.com/scbrown/quipu/commit/c21c61dd4d89b0f96d131638f0fb758c29d15cb5))
- *(sparql)* Carry the subclass-inference marker on ASK, CONSTRUCT and the W3C shapes([f44afc9](https://github.com/scbrown/quipu/commit/f44afc918a54d7e2cc6ea3a59ae82f2876fe2c16))
- *(deploy)* Refuse to deploy anonymously, and log who + what is SERVING([ca2d0a0](https://github.com/scbrown/quipu/commit/ca2d0a05a1d877ae1ac83ec35f8792faf4a3dd51))

### Documentation

- *(rest-api)* Document POST /resolve([d2d32fc](https://github.com/scbrown/quipu/commit/d2d32fc6ca9f23348d414b1d49073827b60677e4))

### Fixed

- *(embed)* Chunk the deferred ONNX embed — unbounded batch pinned GBs of arena([64c49f7](https://github.com/scbrown/quipu/commit/64c49f7480af0f4dd4c51c25c6d1973d37e03f83))
- *(deploy)* The shapes gate reported a SHACL outage it had merely failed to authenticate to([ca55655](https://github.com/scbrown/quipu/commit/ca55655b0f31d2ad403a136565b3485f50f965b6))
- *(deploy)* The shapes gate's own failure path reported "HTTP 000000"([95f3319](https://github.com/scbrown/quipu/commit/95f3319298c6c636402ac48f06f751a02f6484d1))
- *(ci)* Green the Format and Markdown-lint legs on main([1be0d65](https://github.com/scbrown/quipu/commit/1be0d658ca6da217bf6afc1767c5e60048499e3c))
- *(ci)* Green the last two legs — a vendored file two hooks rewrote, and a feature-dependent wildcard([14ea79f](https://github.com/scbrown/quipu/commit/14ea79fd7db73cde37689552dc115be450965288))

### Miscellaneous

- Untrack the tool telemetry sidecar that made every build report git_dirty([4aba263](https://github.com/scbrown/quipu/commit/4aba263d4bb2c9b20da133f3ee3530b38d8ee354))

## [0.3.15] - 2026-08-01

### Added

- *(ui)* Draw the graph on canvas from one /graph payload([7a634b6](https://github.com/scbrown/quipu/commit/7a634b6dcba8d8965a42ac864898dc5a13726256))

### CI/CD

- Ship release binaries built from a `full` feature bundle([51adae0](https://github.com/scbrown/quipu/commit/51adae020f32b6c185587ead7f8a20f54ad90ff6))

### Documentation

- *(ui)* Fictional demo graph, and tidy the node-link layout([dd8463b](https://github.com/scbrown/quipu/commit/dd8463b0d545ec32f0637b4531b4dee7e7058ae1))
- Fix the Pages artifact path and publish the orphaned pages([5975328](https://github.com/scbrown/quipu/commit/5975328bddb2feb36c15fa08756bae98d5a23da2))

## [0.3.14] - 2026-08-01

### Fixed

- *(store)* Scope the committed read path to ROOT (#56)([e3e13c6](https://github.com/scbrown/quipu/commit/e3e13c64f206a296dfb01bc446834e4461ebee36))

## [0.3.13] - 2026-08-01

### Added

- *(sparql)* VALUES and FILTER IN / NOT IN (#51, #52)([0576868](https://github.com/scbrown/quipu/commit/0576868ba9a3bf4b560942dde50df33115207cee))

### Fixed

- *(embedding)* Name the missing config instead of failing silently (#53)([5465b58](https://github.com/scbrown/quipu/commit/5465b5858e380e4c27a2c245d42a81198f3b1936))
- *(lint)* Unbreak CI and split the files this repo's own limit rejects([ecab46f](https://github.com/scbrown/quipu/commit/ecab46f96d139f392a09df27b3bfad22bb9b2133))

## [0.3.12] - 2026-07-28

### Added

- *(sparql)* Named-graph query scoping — GRAPH <iri> / GRAPH ?g (#36) (#49)([dda3ee8](https://github.com/scbrown/quipu/commit/dda3ee82e7e4e3f06058413dabe8ce59e85ed6ea))
- *(metrics)* Process memory telemetry — RSS/VSZ/peak + facts-written([876bbdd](https://github.com/scbrown/quipu/commit/876bbdd259445ab85d93e99f957a3624e091e411))
- *(shapes)* Aegis:CrewRole + CrewMember.hasRole — role becomes a trait-set([b7ff07a](https://github.com/scbrown/quipu/commit/b7ff07a714350fb4b30d12e033602f80c00ded86))
- *(shapes)* TraitValue precedence — resolves the composable-role single-valued axes([c1dc430](https://github.com/scbrown/quipu/commit/c1dc430699a90865ae734a71d8700b352cb09053))
- *(shapes)* Aegis:ExternalService — consumed third-party dependencies([e6bc8ad](https://github.com/scbrown/quipu/commit/e6bc8adf9d449896e70f10ad585d91f16728ae26))
- *(shapes)* AlertRule carries alertExpr, severity, keeper, guardsProducer([d603b79](https://github.com/scbrown/quipu/commit/d603b794dfeed0e348337ae0da366a17820981bf))

### Fixed

- *(vector)* Brute-force search no longer loads ALL entity text into RAM([a2309cf](https://github.com/scbrown/quipu/commit/a2309cfd756a55c0e5500076be062bbaa0f09486))
- *(episode)* Emit one triple per array element instead of silently dropping it([74be82c](https://github.com/scbrown/quipu/commit/74be82c882c6902597d742c6bde7b502478e6c4a))

### Perf

- *(shacl)* Cache the parsed shapes graph — validation was parsing 86KB twice per write([face36e](https://github.com/scbrown/quipu/commit/face36e3889c7d754b28ca8e58788150b1aae8a1))

## [0.3.11] - 2026-07-23

### Miscellaneous

- Update Cargo.toml dependencies([0000000](https://github.com/scbrown/quipu/commit/0000000))

## [0.3.10] - 2026-07-23

### Added

- *(quipu_ask)* Entity-centric provenance queries entity_work + cochanged_with (quipu#37)([f47fc31](https://github.com/scbrown/quipu/commit/f47fc313e02a84c723240e0d6e5fa8c2466280ca))

## [0.3.9] - 2026-07-23

### Added

- *(events)* P2 push delivery — subscription registry + webhook worker (realtime + batched)([5b79b8a](https://github.com/scbrown/quipu/commit/5b79b8ae2ec794d9437ff578019002a8d0da6072))
- *(ui)* Node page + first-class IRI + graph-driven deep-links for every node([8d1e2dd](https://github.com/scbrown/quipu/commit/8d1e2dd5bbcd4f9d69bed1b8985ff0060a306cbf))
- *(store)* /set — atomic single-call replace/supersede for a predicate([2df3e2f](https://github.com/scbrown/quipu/commit/2df3e2fe1ba51f676ae9bf77e63efa3b87c85301))
- *(shapes)* I5/I6/I7 — vocabulary drift gate, both directions + live census([2399786](https://github.com/scbrown/quipu/commit/23997862756dd71c6cbcc60f0cdf78c007c52c8e))
- *(shapes)* Backend must be a concrete address — first VALUE-QUALITY constraint([0ee60b7](https://github.com/scbrown/quipu/commit/0ee60b70face3f9bf8ab8e720aaad3d512cfb7b2))
- *(shapes)* Declare the Commit kind — hundreds of promotion-emitted entities were unvalidated([f740025](https://github.com/scbrown/quipu/commit/f740025985276d0548d6428f807d7f645b3ae6ea))
- *(sparql)* Evaluation budget enforced INSIDE join/merge loops + intermediate row cap([400da45](https://github.com/scbrown/quipu/commit/400da4537ef6e6177a31735b6fde640f6ea0d5b7))
- *(shapes)* CrewStatus convention (retired/never-instantiated) + ResponsibilityDomain class([323d7b2](https://github.com/scbrown/quipu/commit/323d7b21fcb1330e351fc22ecd3bc05674132d12))
- *(server)* Read-only /resolve route — resolution dry-run without writing([4b43896](https://github.com/scbrown/quipu/commit/4b438969fa24442ac248ef068b3450f37644e2c5))
- *(sparql)* Evaluate FILTER (NOT) EXISTS, incl. property paths inside([57a100a](https://github.com/scbrown/quipu/commit/57a100af9b2fe1903417abb99e8a60edd3ddfc50))

### Fixed

- *(server)* Clone the store handle before the router consumes it — shacl,onnx build was broken by the push worker([ea15b18](https://github.com/scbrown/quipu/commit/ea15b18571197a7f9eac046190aada36050318e9))
- *(ui)* Node page renders immediately — incoming edges patch in async (object-bound scan is ~30s on a large store, LIMIT 100 bounded, slice-indexed when loaded)([9d2a062](https://github.com/scbrown/quipu/commit/9d2a062bb6851b013e7a238d7ce787bfdd3c38df))
- *(ui)* Boot the node page BEFORE the bulk entity load — exact-IRI queries otherwise queue behind /cord on the store mutex([09f205b](https://github.com/scbrown/quipu/commit/09f205b1e3b71e724de9a5a24a28ced9c8298d81))
- *(ui)* Load the deep-link registry with the node page, not after it([db103a8](https://github.com/scbrown/quipu/commit/db103a828ea716e7614e49048cf917067179a657))
- *(ui)* A failed deep-link-registry load retries instead of latching empty for the session([6c78b76](https://github.com/scbrown/quipu/commit/6c78b766fa7100d48b6dc2c7d9972fcebc2eed37))
- *(ui)* Node-page fetch phase gets a deadline + one retry — a request fired mid-restart hangs a timeout-less fetch forever([a6f04d7](https://github.com/scbrown/quipu/commit/a6f04d7e3e8f96b56290c1f49582941bd38fd6c6))
- *(ui)* Hash-set at init re-entered navigate() and fired /cord in parallel with the node page's queries — the store mutex then starves them; track the boot promise and defer the bulk load, and popstate no longer re-opens the same page([b190dfe](https://github.com/scbrown/quipu/commit/b190dfe58561682029b6af58f1247cc3b7201c62))
- *(ui)* Keep the entity graph readable now that the code plane is 75% of the store([f1414b8](https://github.com/scbrown/quipu/commit/f1414b816fee8b815babd04bde8dcdca76dd4d30))
- *(ui)* Cap 1-hop expansion — a modest type filter can pull thousands of neighbours([c59f37f](https://github.com/scbrown/quipu/commit/c59f37ffe5cca541c6021b30c9c37f50091bced6))
- *(set)* Scope the bare-string guard to ref-only/empty predicates; {"str"} states literal intent([d099019](https://github.com/scbrown/quipu/commit/d099019f36de2f3daad73d4a814d74a8b6187946))
- *(server)* Spotlight scan runs OUTSIDE the store lock — reader starvation fix([ea97a95](https://github.com/scbrown/quipu/commit/ea97a954fc92dc954732fcbeef10ee7401eaec23))
- *(server)* Cache the spotlight entity list keyed on store generation([e9ecfaa](https://github.com/scbrown/quipu/commit/e9ecfaaf276d9ad6f8071ffffaba9fbfff21a605))
- *(server)* Episode auto-embed runs OUTSIDE the store lock + fair mutex([f67c7d6](https://github.com/scbrown/quipu/commit/f67c7d6ff0ab244b600e446ad96e3ff79414bac2))

### Miscellaneous

- *(clippy)* Satisfy the new stable clippy (1.96) lints — unbreak CI([65f3965](https://github.com/scbrown/quipu/commit/65f39654c6611fe7b8270c7a5278d4de609550c7))
- Normalize trailing newlines in aegis-ontology.shapes.ttl (end-of-file-fixer)([129c2fe](https://github.com/scbrown/quipu/commit/129c2feb374e37e6b59bb7c899969f6a75d1b13a))
- *(clippy)* Backtick inner_eval in eval_pattern_seeded doc — unbreak CI([ab126ca](https://github.com/scbrown/quipu/commit/ab126caf268008f67a170e90efb461487aa5d0c6))

### Perf

- *(sparql)* Seed EXISTS inner eval with the outer row — no per-row full re-eval([17dfed8](https://github.com/scbrown/quipu/commit/17dfed8122b516428e035525eba3d99d0a4b720e))
- *(server)* Cache /stats behind a generation key so polling is O(1)([406c0a2](https://github.com/scbrown/quipu/commit/406c0a29e593c06d9134728c859a9a904644c1d6))

### Style

- Rustfmt drift in mcp/tools.rs (pre-existing; found by cargo fmt --check)([2dddf34](https://github.com/scbrown/quipu/commit/2dddf3497a236581b7679bc23a91ec20f20f7599))

## [0.3.8] - 2026-07-23

### Added

- *(events)* P1 event log + pull API + consumer registry([a81b3e7](https://github.com/scbrown/quipu/commit/a81b3e763070d095150e33070a0a6d3f757bc5ad))
- *(server)* Prometheus /metrics — request counts, per-endpoint latency, policy outcomes, graph gauges([415de52](https://github.com/scbrown/quipu/commit/415de52b72c15e06c8801ad0601b470307908be3))
- *(shacl)* Quipu:onViolation emit|reject — violations as events without gating the write (event P3)([d2a8d69](https://github.com/scbrown/quipu/commit/d2a8d690be1f5ee6ac75e008a32512fee5057327))
- *(shapes)* Declare Metric — scraped series are first-class nodes (schema-gate ruling)([994064c](https://github.com/scbrown/quipu/commit/994064c12f4eb563416ebc4f63836bbb00a3e689))
- *(shapes)* Wire the relationship constraints — 15 targeted, 4 held on measured blockers([d6f41d9](https://github.com/scbrown/quipu/commit/d6f41d98fdc0bea4183066c91d71cf0c47e1bb40))
- *(shapes)* Vt9m — 23 legacy classes legitimized, class hierarchy declared, synonym classes retired([8e66b22](https://github.com/scbrown/quipu/commit/8e66b226d2045c1d4bd44a32e77afb71fb7792d4))

### Fixed

- *(server)* Raise the request body limit to 64MB — axum's 2MB default 413s real code-graph promotions([d1025bd](https://github.com/scbrown/quipu/commit/d1025bd96cd55bab8307ba80c0557af9c38ebc71))
- *(shapes)* Target ContainsShape so provenance can actually fire([5da7d5f](https://github.com/scbrown/quipu/commit/5da7d5f205b5aaa6f6302aec89fd8794ad65af2e))

### Testing

- *(events)* Prove retraction EMITS — the reported P1 gap did not exist([a2774fb](https://github.com/scbrown/quipu/commit/a2774fb5bf50c8ed207f88f7cabffa678f58b4a6))

## [0.3.7] - 2026-07-23

### Added

- *(sparql)* Query wall-clock budget enforced inside evaluation + request logging([e002a07](https://github.com/scbrown/quipu/commit/e002a07c06c95173f25ab01595105b457d83f112))

## [0.3.6] - 2026-07-23

### Added

- *(governance)* Enforce action-boundary policies on the write path([a0bddd7](https://github.com/scbrown/quipu/commit/a0bddd7d23329d092e31a4a3f9fdcfd56d62f8df))
- *(governance)* Fail closed on require-approval/escalate at the write gate([ea5f667](https://github.com/scbrown/quipu/commit/ea5f667068cb98deeb7ed9b99baf79927f1ff0a2))
- Transactions cursor + Policy assignsWorkflow([84de69f](https://github.com/scbrown/quipu/commit/84de69fd0e651c62e8810077d04faecfe94afab5))
- Tree-sitter-tier policy catalog + Selector/Predicate congruence([356c1c2](https://github.com/scbrown/quipu/commit/356c1c20327cd2b08462ba49308e1b9ca81545ec))
- Aegis:language on Selector for tree-sitter policy projection([2b2ed29](https://github.com/scbrown/quipu/commit/2b2ed29492a7fbe23beddd751b29b22fc2589585))
- *(ui)* Default graph shows named entities + relations, not episodes([9a1ccc6](https://github.com/scbrown/quipu/commit/9a1ccc658278122e22f6ac6354533bf902334801))

### Changed

- *(governance)* Split guard tests into guard_tests.rs([30d87c2](https://github.com/scbrown/quipu/commit/30d87c22d77274fbef02870d12dd84f547d8b22e))

### Documentation

- *(retract)* Document on_orphan and the identity-accounting response; test refuse at the tool level([a22530b](https://github.com/scbrown/quipu/commit/a22530bff1d142f63104521f557685e9109d07c5))
- Correct 6 reference-doc drifts and remove 3 dead pub items; pin the tool count([8e02316](https://github.com/scbrown/quipu/commit/8e02316234719d495f73bd3505aa35deaaac8bbe))
- Note where an operator registers hank's verdict-signing publicKey([305d824](https://github.com/scbrown/quipu/commit/305d824b0d727a5dc00f966b230343da6f55cf00))

### Fixed

- *(reason)* --reactive must refuse loudly without its feature, and the feature must compile([0ba069d](https://github.com/scbrown/quipu/commit/0ba069de15a85b234b9c9abe8cb89db528cd5cfc))
- *(retract)* A bare-string object for an IRI edge is refused, not a silent no-op([466634c](https://github.com/scbrown/quipu/commit/466634c8b47c108a767a45d73fe86fcd096e6770))
- *(retract)* A bare IRI-shaped string errors even when there is no fact to compare, and document the {iri} contract([9a25f16](https://github.com/scbrown/quipu/commit/9a25f1659306447d91bb2f3c3e76a855a7522056))

### Miscellaneous

- Bring repo into compliance with current stable rustfmt + clippy([bb8f0e0](https://github.com/scbrown/quipu/commit/bb8f0e0546020142d08e7d92561fad8b9343f9c3))
- *(docs)* Blank lines around headings/fences in homelab example([8cac704](https://github.com/scbrown/quipu/commit/8cac70495d6ce3852c4fe8f1bea8d30dd8660c23))

### Perf

- *(search)* Scoped /search drives from the selective pattern, and every store handler runs off the reactor([694d570](https://github.com/scbrown/quipu/commit/694d570ee49e71897bcfc57ec987860e5a233f74))
- *(search)* Embed the query OUTSIDE the store lock so concurrent searches do not serialize([ffa75a6](https://github.com/scbrown/quipu/commit/ffa75a6049e7b18443e188b26e5cd7a76770e51e))

## [0.3.5] - 2026-07-20

### Added

- Initial project scaffold with vision doc([6c56fb1](https://github.com/scbrown/quipu/commit/6c56fb11031e250f1d291651eb3299d2db158ade))
- *(core)* Implement EAVT bitemporal fact log schema([49b5321](https://github.com/scbrown/quipu/commit/49b53217d101b65bba95eafd570ad32508fad322))
- *(rdf)* Implement RDF data model layer with oxrdf integration([4e44b38](https://github.com/scbrown/quipu/commit/4e44b38027f8c139de450b609827890d44ca726c))
- *(sparql)* Implement SPARQL-to-SQL query engine via spargebra([a742c91](https://github.com/scbrown/quipu/commit/a742c9123dc6aa05a7c6e2a9115140075b800971))
- Add CLI demo and mdbook documentation([89387ad](https://github.com/scbrown/quipu/commit/89387ade2adb3c450e1eb43703d2b4f7f3b84530))
- *(shacl)* Implement write-time SHACL validation via rudof([08f8cb8](https://github.com/scbrown/quipu/commit/08f8cb8cfd4e71ef520b47a14fb9f01383290d38))
- *(mcp)* Implement MCP tool handlers for Bobbin integration([a53f5c0](https://github.com/scbrown/quipu/commit/a53f5c04bfad7b5afa516eab5b6d4aff4c403c31))
- *(sparql)* Implement ORDER BY, OPTIONAL, and REDUCED([97a9e7e](https://github.com/scbrown/quipu/commit/97a9e7ea16963c57896467bd98dab60acb00b4d9))
- *(cli)* Add cord, unravel, validate commands + SHACL support for knot([3ed26ea](https://github.com/scbrown/quipu/commit/3ed26ead92f191918786616c89af8623372a465f))
- *(vector)* Add SQLite-backed vector search with temporal filtering([0723c08](https://github.com/scbrown/quipu/commit/0723c08f893b64b55a8f7d60aa9de56cabe7a665))
- *(sparql)* Add RDFS subclass inference for type-hierarchy queries([b839298](https://github.com/scbrown/quipu/commit/b839298edaaf955881b4d179e296e6e52c391816))
- *(sparql)* Implement GROUP BY, aggregates, and Extend([c5795ce](https://github.com/scbrown/quipu/commit/c5795ce0f869d6479a774d9894c791fee9adc648))
- *(episode)* Add structured episode ingestion API for agent knowledge([4e26495](https://github.com/scbrown/quipu/commit/4e26495cdc049ac083f840fcf5189856af942f94))
- *(cli)* Add episode subcommand for structured knowledge ingestion([fe0604f](https://github.com/scbrown/quipu/commit/fe0604fd9c49600dcab317a5fd6cbd2684ab192e))
- *(mcp)* Add quipu_retract tool + CLI retract command([3b104fd](https://github.com/scbrown/quipu/commit/3b104fd79960ab337e40bbc2ba82b258d1c63b47))
- *(shacl)* Persistent shape storage with auto-validation on writes([cf4de8d](https://github.com/scbrown/quipu/commit/cf4de8d8970e36078f0765112533d1760375464d))
- *(episode)* Add SHACL validation gate, batch ingestion, provenance query([9f70a0c](https://github.com/scbrown/quipu/commit/9f70a0cac558319c6c42a52f75a9f81c3192458c))
- *(sparql)* Add temporal SPARQL queries (valid_at + as_of_tx)([46db89f](https://github.com/scbrown/quipu/commit/46db89f743ab39859d1130f58546da21762e297b))
- *(server)* Add axum REST API server mirroring MCP tool surface([a9eb8fa](https://github.com/scbrown/quipu/commit/a9eb8facdbcd17e6dc34c5d562c9cd8c2ef7ce61))
- *(graph)* Add petgraph projection API with algorithms([d270132](https://github.com/scbrown/quipu/commit/d270132789ad4e277e7087b5d8df680b78e9924a))
- *(provider)* Add GraphProvider trait for federated queries([0842816](https://github.com/scbrown/quipu/commit/0842816e9694857a8edd7d37dfbc2d35e687ce8e))
- *(config)* Add QuipuConfig with .bobbin/config.toml support([c13baf2](https://github.com/scbrown/quipu/commit/c13baf282be414ff5005bdd76c6a48e83b000300))
- *(context)* Add unified context pipeline for knowledge-code blending([815e640](https://github.com/scbrown/quipu/commit/815e64010334c091b40193b6910d5cf098a543e5))
- *(sparql)* ASK/CONSTRUCT/DESCRIBE + module splits + pre-commit hook([8102262](https://github.com/scbrown/quipu/commit/8102262df4d2e19d18b27ac3504857d4dad0013c))
- *(vector)* Add hybrid SPARQL + vector search tool([ff46399](https://github.com/scbrown/quipu/commit/ff46399277233e1690ca101b145dc4128f4e312b))
- Add KnowledgeVectorStore trait + LanceDB backend (.1)([ea669c9](https://github.com/scbrown/quipu/commit/ea669c90f3a8a18b212771f79ebccfbd11a344df))
- Add release-plz workflow with changelog generation (.2)([01b7808](https://github.com/scbrown/quipu/commit/01b7808daae97b1cc6330077147401c97f8e96ce))
- Add LanceDB hybrid search with predicate pushdown (.2)([bb86cb6](https://github.com/scbrown/quipu/commit/bb86cb63527b027136ce81c203def6a32383c90c))
- Crates.io publishing prep — metadata, exclude, missing_docs lint (.3)([84bf8b0](https://github.com/scbrown/quipu/commit/84bf8b0d6ea4fad1e8a5d7d6ef1eb43d5dc132a0))
- Add auto-embed entities on write (knot/episode hooks) (.4)([126b7ea](https://github.com/scbrown/quipu/commit/126b7eabcbddf63afcc7f068dfa56ff796d894bf))
- Unified search results with source tagging for Bobbin integration (.3)([f1be2e0](https://github.com/scbrown/quipu/commit/f1be2e0b4b1044737ff63bf1f35488e188730a9a))
- LanceDB full-text search for context pipeline (.5)([bebda6f](https://github.com/scbrown/quipu/commit/bebda6f3570e294fdd8a1d813f75e939aabeab23))
- SHACL shapes for code entities (CodeModule, CodeSymbol, Document, Section, Bundle) (.1)([182dfa7](https://github.com/scbrown/quipu/commit/182dfa78d199d1544c2cb1ed5a084ac54106c8fa))
- Register bobbin: namespace and code entity IRI patterns (.2)([dee600c](https://github.com/scbrown/quipu/commit/dee600c5d58eb68cd39e56a1ffe21cdd6f9d0b56))
- Delegate vector search to external provider when knowledge feature enabled (.3)([2fe48a7](https://github.com/scbrown/quipu/commit/2fe48a77ceaf309fece21e3ed8c4ea87048f75ff))
- Post-index reconciliation to resolve cross-repo import edges (.4)([a3b148d](https://github.com/scbrown/quipu/commit/a3b148d7d80ce40e99bace5bb3dcb7e180c7fd0f))
- Auto-embed query text in search endpoints via EmbeddingProvider([95e18ee](https://github.com/scbrown/quipu/commit/95e18ee42d0ad96caf33accddb3d759355541263))
- Add quipu_search_nodes and quipu_search_facts MCP tools([3146322](https://github.com/scbrown/quipu/commit/31463221334debb8f3b679d93df3951d05e62c2c))
- Graphiti-compatible REST endpoints /search/nodes and /episodes/complete([daef471](https://github.com/scbrown/quipu/commit/daef47120c55009d1e60d5c68acf67aa04cc03e1))
- Migrate SQLite vectors to LanceDB + dual-mode config (.3)([455a8e8](https://github.com/scbrown/quipu/commit/455a8e8992f8f4a4d0fee99e8116891508fe5a26))
- *(shacl)* Add aegis ontology SHACL shapes([da19a7b](https://github.com/scbrown/quipu/commit/da19a7b332e2b336b1b6f10c4bb604bb6a7a5de1))
- *(sparql)* Implement SPARQL 1.1 property paths([280ac51](https://github.com/scbrown/quipu/commit/280ac517a1295bf9d1ca3c215cd8854210c221f4))
- *(ui)* Add standalone web UI with graph explorer and SPARQL workbench([32cf2ae](https://github.com/scbrown/quipu/commit/32cf2ae1232e8e8294022213ce05e10b8c814326))
- *(ui)* Add Leptos WASM scaffold with Sigma.js graph explorer([4a0aa62](https://github.com/scbrown/quipu/commit/4a0aa623cd847c565ff084bf8c8885a6069c7058))
- *(shacl)* Complete aegis ontology shapes — add missing types and fix constraints([603cc97](https://github.com/scbrown/quipu/commit/603cc97bf78519c55a92220f45b19ad098261ef7))
- *(server)* Add ONNX embedding provider for standalone quipu-server([ad275f1](https://github.com/scbrown/quipu/commit/ad275f15483123643a804ded0626c1d579142247))
- *(reasoner)* Add `quipu impact` CLI (Phase 1)([c49ee8e](https://github.com/scbrown/quipu/commit/c49ee8ef5423e63ca12523304b8a90b8ff432879))
- *(reasoner)* Phase 2 skeleton — rule AST and Turtle parser([1f71b44](https://github.com/scbrown/quipu/commit/1f71b445df244e780c844b6bf91ac4bd17e1a0c3))
- *(reasoner)* Stratify rules with cycle detection([8710ea8](https://github.com/scbrown/quipu/commit/8710ea846ab602e0eba0c03143e6ed72c09d4af7))
- *(reasoner)* Evaluate rules on datafrog with provenance([2473eb4](https://github.com/scbrown/quipu/commit/2473eb415bb4c48dea952fd22e99668b6e7a702f))
- *(reasoner)* Add quipu reason CLI and aegis rules([37c192e](https://github.com/scbrown/quipu/commit/37c192eb25641836b32552fb865813db0baea514))
- *(reasoner)* Phase 3 — reactive evaluation via TransactObserver([aab6d30](https://github.com/scbrown/quipu/commit/aab6d304e42475d55cf34e143d5c5b8416d48641))
- *(reasoner)* Phase 4 — counterfactual queries via speculate()([563e6c2](https://github.com/scbrown/quipu/commit/563e6c28cbd4842550964b329bf994bb7a8eca5a))
- *(ui)* Phase 3 — temporal navigator + episode timeline([fc0e0ab](https://github.com/scbrown/quipu/commit/fc0e0ab766556efd929458a2bdec6a31a5a02d36))
- *(ui)* Phase 4 — web component export + semantic web APIs([2153019](https://github.com/scbrown/quipu/commit/2153019dece687888a375f56c5d89a4430173e3c))
- *(fixtures)* Static test assets — shapes, episodes, embed HTML([564436e](https://github.com/scbrown/quipu/commit/564436ee1670a19f72a5b00b5b8076fd38c11df8))
- *(fixtures)* Seed binary + justfile recipes([cf0518a](https://github.com/scbrown/quipu/commit/cf0518a5874572f1b77bf37bb0f4ceabd11a06a6))
- *(proposal)* Agent-driven schema evolution proposals([1a5ae98](https://github.com/scbrown/quipu/commit/1a5ae9801b38f7d19ab2ed284787c60e16b71717))
- Wire schema proposal MCP tools into REST server + add round-trip tests([2d227c7](https://github.com/scbrown/quipu/commit/2d227c71285e46fe26b9df84f300a804c434a972))
- *(owl)* OWL 2 RL ontology layer — class hierarchy, materialization, and validation([ecc6354](https://github.com/scbrown/quipu/commit/ecc6354dd1a8c8503c9d41a9db69786a30ecbfbf))
- *(graph)* PageRank & Personalized PageRank over ProjectedGraph (#11)([7f984b4](https://github.com/scbrown/quipu/commit/7f984b4e568c994b499e3cca7815139b90e0491a))
- *(server)* Add CORS headers for cross-origin API access (GH#5)([b567b77](https://github.com/scbrown/quipu/commit/b567b770c54003bee1e0c2948f519848d2859a4c))
- *(resolution)* Wire entity resolution into episode ingest (#15)([7dbdba1](https://github.com/scbrown/quipu/commit/7dbdba14a52adefabe794535500d918f60bc783b))
- *(search)* Clamp limits + max_limit config + SPARQL row ceiling (#16)([421a3b1](https://github.com/scbrown/quipu/commit/421a3b1982feba4558c8669b7142a653dc4022b4))
- *(shacl)* Auto-apply loaded shapes on episode ingest (#19)([5a88d8d](https://github.com/scbrown/quipu/commit/5a88d8dd46d5c64b183998334a6cf78ced47ff75))
- *(server)* Bearer auth + read-only mode + CORS allowlist (#20)([2d0f48e](https://github.com/scbrown/quipu/commit/2d0f48ef539b4abde54bf78a5d46e48ac3e2fb19))
- *(mcp)* Named-query catalog + quipu_ask tool / /ask endpoint (#22)([61b8cf9](https://github.com/scbrown/quipu/commit/61b8cf9b3d20c9770512edd6593f65e93498ba46))
- *(episode)* Idempotent ingest via content-hash key (#24)([03c9d44](https://github.com/scbrown/quipu/commit/03c9d44a509c8b78631e22d4ee217606b363f855))
- *(episode)* Per-edge confidence qualifier on ingest (#29)([622bd13](https://github.com/scbrown/quipu/commit/622bd13dfec533a47a756cab4c0ec2a1a7c26247))
- *(graph)* Deterministic Louvain community detection (#31)([62fe4fa](https://github.com/scbrown/quipu/commit/62fe4fa24d95cffbeeb99bc85c26b8132f4c3487))
- *(report)* Live graph report endpoint + quipu_report MCP tool (#32)([746dc06](https://github.com/scbrown/quipu/commit/746dc06fa52092a0259fd3b881e9ebdaecda0293))
- *(episode)* Episode-scoped logical retraction endpoint (#33)([804b750](https://github.com/scbrown/quipu/commit/804b750db56f1b19336223a1137656dffc3dccd1))
- *(cli)* --base-ns and --timestamp flags on knot/episode/retract (#28, #27) (#34)([3230d4f](https://github.com/scbrown/quipu/commit/3230d4f5238d6ccd5bf7049549c04545772c0a14))
- *(graph)* Export project() — the typed graph API was unusable from outside([1143b7b](https://github.com/scbrown/quipu/commit/1143b7be703b15d19b843abb4204115b3c5f1903))
- *(store)* Named-graph column on facts — additive ROOT-default foundation (quipu #36)([b57bfab](https://github.com/scbrown/quipu/commit/b57bfab30eb779d2778889b3635dc2949ada6766))
- *(store)* Graph-scoped writes — overlays extend ROOT without mutating it (quipu #36)([aca75f3](https://github.com/scbrown/quipu/commit/aca75f3c74febf580acfd4a30a93bcc9c254cf53))
- *(episode)* /episode `graph` field — write knowledge into a named overlay (quipu #36)([8196a08](https://github.com/scbrown/quipu/commit/8196a084b21608028ef72437c9d78fbcb640cf33))
- *(query)* Content-negotiated W3C SPARQL 1.1 results — fix lossy shape([8e5ea77](https://github.com/scbrown/quipu/commit/8e5ea77d48589f1633467534cc441bb658c96ea5))
- *(store)* Named-graph overlay primitives — create / write / tombstone / compose (#36/#37)([bf1ecd1](https://github.com/scbrown/quipu/commit/bf1ecd13e0e409754c772a81f8ab22b85f1e70f3))
- *(shapes)* Governance-plane ("the loom") ontology + SHACL shapes (Phase 1)([325630c](https://github.com/scbrown/quipu/commit/325630c1ea1b3aabd05feaaaac4b13f6cbebb0b7))
- *(mcp)* Provenance-based work-item co-occurrence — /cooccurrence (quipu#37)([edc845d](https://github.com/scbrown/quipu/commit/edc845de025ca98887fb36b0336e53076d636a29))
- *(mcp)* Committed-tier policy evaluation — /policy/check (the loom, Phase 1 runtime)([02eff07](https://github.com/scbrown/quipu/commit/02eff07ee413d5f3ae3fc21c577303224be996d3))
- *(mcp)* Verifier registry — the Phase-0 authority layer (the loom)([c41ddcb](https://github.com/scbrown/quipu/commit/c41ddcb2b439b23bef91592774fd5beb9d23d84d))
- *(signing)* V1 verdict signing — the loom's Phase-0 root of trust([2336fc7](https://github.com/scbrown/quipu/commit/2336fc7031be230d3e0927cf5851c0ec130ea64d))
- *(retract)* Triple-level retraction — entity + predicate + value([758cf51](https://github.com/scbrown/quipu/commit/758cf5171482cde144466c561685ffb7c9196c88))
- *(shapes)* AnsibleGroup + TerraformResource node shapes([184aef4](https://github.com/scbrown/quipu/commit/184aef4197156d02e34e335e9c23094ea631dcb8))
- *(shapes)* Declare Incident, FailurePattern, SoftwareVersion, StoragePool([25e47a7](https://github.com/scbrown/quipu/commit/25e47a7e2b19274ea1b1c6cb4d0750c1c621d7ac))
- *(shapes)* Declare ClaudeCodeHook; aegis:Guard deliberately NOT declared([b7b31ad](https://github.com/scbrown/quipu/commit/b7b31ad449f5f60cebd7385fe670bb41a0715df7))
- *(server)* GET /version — the git SHA of the running build([6ee8412](https://github.com/scbrown/quipu/commit/6ee84129e2d72ca7d6f2763ea67e3a84e20a1ca8))

### CI/CD

- Split Rust CI into fmt, clippy, test, build jobs with caching (.1)([c05d534](https://github.com/scbrown/quipu/commit/c05d534ddd20bc21fb73844b616ddfb034f255dc))

### Changed

- Extract hardcoded namespace strings to constants module([868d63a](https://github.com/scbrown/quipu/commit/868d63a2ea8891b954939bfd27139cfcd62d4920))

### Documentation

- Comprehensive mdbook update — all features documented([fde105b](https://github.com/scbrown/quipu/commit/fde105b0a936c5d91197b1af37367405f592b4c7))
- Refresh README with feature showcase and comparison table([bc25708](https://github.com/scbrown/quipu/commit/bc25708783711112486affd4b01c2c4abdf52efb))
- Enrich CLAUDE.md + CONTRIBUTING.md for polecat agents([05b6148](https://github.com/scbrown/quipu/commit/05b61483ec1f47cdfac3310134aff3f37ac40fb4))
- Add quipu SVG logo and polish README with emoji([3bc4fa4](https://github.com/scbrown/quipu/commit/3bc4fa4f447d791994e75ce449ed1ef140c2e44b))
- Update mdbook + README with LanceDB, CI/CD, and Bobbin integration([baf1154](https://github.com/scbrown/quipu/commit/baf115451a35617880c9bf526fb19ea531aa7af3))
- Add v0.1.0 CHANGELOG and feature matrix to README([e8d8d2e](https://github.com/scbrown/quipu/commit/e8d8d2e60c1db4ea69715b222d1936abfa7981da))
- *(lint)* Fix pre-existing markdown lint violations([093c4b3](https://github.com/scbrown/quipu/commit/093c4b32f9e98f76a59aebf491a754b9c2db80a3))
- Reconcile quipu docs with implementation([3f1b37a](https://github.com/scbrown/quipu/commit/3f1b37abee2e5b43722993d1fbb39232173ea3f9))
- The documented build must produce quipu-server — name --features onnx([1da8a09](https://github.com/scbrown/quipu/commit/1da8a090a21a60ae7811b7ba3a696476feffed0e))

### Fixed

- *(store)* Retract closes original assertion's valid_to([98f0072](https://github.com/scbrown/quipu/commit/98f00724f8a6d2444619e332be95fb856a7e472b))
- Resolve rebase conflicts + clippy fixes in provider/context([7d7e423](https://github.com/scbrown/quipu/commit/7d7e423ee6389b8a28677e32e83576fe08dac075))
- *(ci)* Allow docs deploy on workflow_dispatch, not just push([bf1aaa4](https://github.com/scbrown/quipu/commit/bf1aaa4394170b088ff9f1fb0810c4deaf4ce7c9))
- Handle feature-gated Triple variants in match arms (.1)([a476f2a](https://github.com/scbrown/quipu/commit/a476f2a7bd5fb3dbe0603ff5234053bf46823ad1))
- Resolve clippy and markdown lint failures([e231399](https://github.com/scbrown/quipu/commit/e2313998261fb015719f9bbdb9ec2858436800af))
- Remove quipu-ui build artifacts from tracking([6fed42d](https://github.com/scbrown/quipu/commit/6fed42db549f46cc48b9f98815f009210baca037))
- Auto-save uncommitted implementation work (gt-pvx safety net)([1be5043](https://github.com/scbrown/quipu/commit/1be50438489fb3c9e39cddea50ae8194c4279ed4))
- Auto-save uncommitted implementation work (gt-pvx safety net)([df3e7e1](https://github.com/scbrown/quipu/commit/df3e7e1938f44b29b932683809bf22ac49567759))
- *(server)* Remove suffix entity routes that panic on axum 0.8+([583de29](https://github.com/scbrown/quipu/commit/583de292adff4ae5eb4b3a2eefcd267258e984e1))
- *(server)* Use sub-path routes for entity format endpoints([4d80832](https://github.com/scbrown/quipu/commit/4d80832ee758e8ecc3b2d4c1e34bf61b2fcddeca))
- Idempotent assertions — deduplicate (e,a,v) facts across transactions([afe3dda](https://github.com/scbrown/quipu/commit/afe3ddad4685140ff6bd8409de100c2c7b1a3986))
- Close pre-commit CI parity gaps (#4)([b280007](https://github.com/scbrown/quipu/commit/b280007607366d55261f37febe640428ceb0cb40))
- *(ui)* Force-directed graph, working SPARQL editor, richer timeline (GH#6,#8,#9)([d1192c2](https://github.com/scbrown/quipu/commit/d1192c2b0f1d53f7ffa5db470c3fd05ce7e9b773))
- *(sparql)* Implement FILTER builtins — CONTAINS/STR/LCASE/isIRI no longer no-op (GH#12)([17ac2eb](https://github.com/scbrown/quipu/commit/17ac2ebc3adee8547007f9a914da6851d9c91416))
- *(sparql)* DISTINCT current-fact rows in BGP — stop COUNT/OPTIONAL inflation (GH#13)([ca091fa](https://github.com/scbrown/quipu/commit/ca091fae507ce705af1c39162065101ce34e3627))
- *(sparql)* Real FILTER REGEX + fail loud on unsupported builtins([5f47ae6](https://github.com/scbrown/quipu/commit/5f47ae659cb115dfe3bb8a3d1f8b812dd5a156dc))
- *(mcp)* Register quipu_project + quipu_context in tool_definitions([beaaebf](https://github.com/scbrown/quipu/commit/beaaebfa878d3c5d4bff3e9397046ac363362ed1))
- *(mcp)* Gate quipu_load_ontology behind owl feature; matrix not 'Planned'([b206053](https://github.com/scbrown/quipu/commit/b2060539736ffa26edd6091e02b54fe7aa4f3886))
- *(time)* Stamp write paths with real clock, not 1970 epoch (#14)([04becf1](https://github.com/scbrown/quipu/commit/04becf17ebd249be321a03b593d94715d3b11865))
- *(search)* Tool_search honors group_ids + entity_type (#17)([2d8d35c](https://github.com/scbrown/quipu/commit/2d8d35c2e91e6485d19fdb6fdadee08e31a7bea9))
- *(embedding)* Cap ONNX tokenizer length + fail loud on dim mismatch (#18)([3f2aed9](https://github.com/scbrown/quipu/commit/3f2aed9b27163ec6e413b5cd89fc2625ef768536))
- *(search)* Rank query-named entity above referencing nodes (#21)([114a492](https://github.com/scbrown/quipu/commit/114a492b9f3606edae75b0bc3682cf8b3bb88e05))
- *(embedding)* Deterministic re-embed on label/comment change (#25)([68e2036](https://github.com/scbrown/quipu/commit/68e203644cb1829adb20685c49853937e8c1cb42))
- *(onnx)* Bind embedder inputs by name, not positionally([cafb2f7](https://github.com/scbrown/quipu/commit/cafb2f75375e5dffcd424d7f55f0389d6f532217))
- *(onnx)* Use real attention mask — pad tokens collapsed embeddings([cb7e620](https://github.com/scbrown/quipu/commit/cb7e62080bc6feabeb09c08053da25eb867f8112))
- *(shapes)* Reconcile SHACL shapes to what /episode actually emits([3d2cad3](https://github.com/scbrown/quipu/commit/3d2cad3dc0d0348a516db004075920391c50bd23))
- *(sparql)* IsBlank() was aliased to isIRI() — it matched the whole store([f0c70b7](https://github.com/scbrown/quipu/commit/f0c70b7fbf5b2cef674fbfe3e8488cb437c92cd3))
- *(episode)* Reject untyped nodes with a clear error, not a whole-episode Turtle 400([3769fa9](https://github.com/scbrown/quipu/commit/3769fa987cbc548d4b8205a42243ba4f84cff0b6))
- *(store)* Create idx_geav in the named-graph migration, not INIT_SQL([ae75e80](https://github.com/scbrown/quipu/commit/ae75e80e50fc9068d3cef89788895648e59f3d10))
- *(overlay)* Dedupe compose_view over re-asserted base facts (found in 69co live deploy)([e1288fe](https://github.com/scbrown/quipu/commit/e1288fe376c7b323cbeb9118a196530eebf7518f))
- *(cli)* --version/--help are pure reads, never open a store([a87ce9f](https://github.com/scbrown/quipu/commit/a87ce9f09a13fde6137150038a5e452bbab78c82))
- *(search)* Dedupe /search results by entity, keep best-scoring row([4f1c506](https://github.com/scbrown/quipu/commit/4f1c50677fa3fafae322a88c78cda7ccb95f3798))
- *(retract)* Episode retraction no longer orphans node identity([bfe7948](https://github.com/scbrown/quipu/commit/bfe7948d087affdd9448d026138ed5a3bb72e637))
- *(rdf)* Preserve language tags and datatypes in the Value model([f4d49df](https://github.com/scbrown/quipu/commit/f4d49dffa3e11ab4cc350bdef4c6ebd5bf447fad))
- *(shapes)* Add `get` (content read-back) and reject unknown actions([eb319be](https://github.com/scbrown/quipu/commit/eb319be56129be7677b77e02e0783b56f691ed87))
- *(retract)* One retraction datum per triple, not per backing row([26bd04b](https://github.com/scbrown/quipu/commit/26bd04bec37ff5af025d445d3f28c0aea2b4663a))
- *(retract)* Two-type coverage + refuse orphaning an entity's last rdf:type([0bae616](https://github.com/scbrown/quipu/commit/0bae6168f585e91187f957194f01d653693633ed))
- Scrub internal identifiers to zero, untrack the runtime store, add the RATCHET([258c6d7](https://github.com/scbrown/quipu/commit/258c6d7744cc5da2b585790a252b496666233473))
- *(auth)* Close 3 write routes that bypassed read-only + bearer auth, and enforce the list([7604448](https://github.com/scbrown/quipu/commit/7604448232809e8e7ea3b5379269c1bbfc2269b0))
- *(config)* Actually mint IRIs under the configured base_ns([7d54b10](https://github.com/scbrown/quipu/commit/7d54b105723324fbacef259519be6c29574f6739))
- *(group_ids)* Make code, doc, test and schema agree — provenance, not isolation([3b1762a](https://github.com/scbrown/quipu/commit/3b1762a453f5b46530639b08d109d0403a8638e8))
- *(server)* Re-tier 5 writing ro_handler! routes as rw, and enforce tier==classification([51a1436](https://github.com/scbrown/quipu/commit/51a1436bcd814bd75774cccc5ec9549338c01df1))
- *(config)* Make federation + the LanceDB backend honest, not silently inert([19730be](https://github.com/scbrown/quipu/commit/19730bea32474b726d0c421a4d431531c1be8bd7))

### Miscellaneous

- Downgrade rusqlite to 0.33 for Bobbin compatibility([7a5f2b2](https://github.com/scbrown/quipu/commit/7a5f2b2d95c2b73629021f699764c7f6e6f03ab4))
- Update Cargo.lock for lancedb deps (.1)([026acb8](https://github.com/scbrown/quipu/commit/026acb80bc73f56dba5ac30d694513eb71f25070))
- Fix trailing newlines and markdown lint errors (.3)([38cf31a](https://github.com/scbrown/quipu/commit/38cf31a2cd8ddc7556432c7d745ed05b73f31b10))
- *(release)* Quipu 0.3.0([7ca9d59](https://github.com/scbrown/quipu/commit/7ca9d59a2e69885cc9ca3c017671a169f6a78490))
- *(release)* Quipu 0.3.1([f358ca3](https://github.com/scbrown/quipu/commit/f358ca3e3e294449996b4e5c1672ba543d6e301f))
- *(beads)* Untrack host-local .beads/redirect (was broken ../../../.beads)([892b1f7](https://github.com/scbrown/quipu/commit/892b1f7b3c2b245d9e473daec65da4d077fd960b))
- Bump version 0.3.1 -> 0.3.2 for release (#30)([36b1db2](https://github.com/scbrown/quipu/commit/36b1db282f864b5861fa474f64e90dc7b74fc6a1))
- Release 0.3.3([dc1724e](https://github.com/scbrown/quipu/commit/dc1724e366f2a7e7fc6fbfb62322917630727a83))
- Release v0.3.4([37fad37](https://github.com/scbrown/quipu/commit/37fad37cc6b0e20e1338a010bbd864ddf21627c2))

### Testing

- *(sparql)* Add HAVING, COUNT(*) empty, GROUP BY+SUM tests([4d0434c](https://github.com/scbrown/quipu/commit/4d0434c10682efd39b11a0918c0c5a3a6908b51f))
- *(shapes)* Guard the SHACL shape invariants against drift([038c2f3](https://github.com/scbrown/quipu/commit/038c2f314024ca10f8f0309e63a5795fe0521ac9))
- *(retract)* Lang/typed literals stay precisely retractable([0579895](https://github.com/scbrown/quipu/commit/057989520b78893191aa4d7145d34821cb0f8c49))

### Merge

- Integrate entity resolution from polecat/fury-entity-resolution([6717a87](https://github.com/scbrown/quipu/commit/6717a87502ae838146a24806f5489fc7288b478e))

### Release

- V0.2.0 — reasoner engine + web UI enhancements([7527ad4](https://github.com/scbrown/quipu/commit/7527ad4eab2a36923c24e8c24cad7d3b3bc6e4b9))

## [0.3.4] - 2026-07-20

### Added

- *(graph)* Export project() — the typed graph API was unusable from outside([1143b7b](https://github.com/scbrown/quipu/commit/1143b7be703b15d19b843abb4204115b3c5f1903))
- *(store)* Named-graph column on facts — additive ROOT-default foundation (quipu #36)([b57bfab](https://github.com/scbrown/quipu/commit/b57bfab30eb779d2778889b3635dc2949ada6766))
- *(store)* Graph-scoped writes — overlays extend ROOT without mutating it (quipu #36)([aca75f3](https://github.com/scbrown/quipu/commit/aca75f3c74febf580acfd4a30a93bcc9c254cf53))
- *(episode)* /episode `graph` field — write knowledge into a named overlay (quipu #36)([8196a08](https://github.com/scbrown/quipu/commit/8196a084b21608028ef72437c9d78fbcb640cf33))
- *(query)* Content-negotiated W3C SPARQL 1.1 results — fix lossy shape([8e5ea77](https://github.com/scbrown/quipu/commit/8e5ea77d48589f1633467534cc441bb658c96ea5))
- *(store)* Named-graph overlay primitives — create / write / tombstone / compose (#36/#37)([bf1ecd1](https://github.com/scbrown/quipu/commit/bf1ecd13e0e409754c772a81f8ab22b85f1e70f3))
- *(shapes)* Governance-plane ("the loom") ontology + SHACL shapes (Phase 1)([325630c](https://github.com/scbrown/quipu/commit/325630c1ea1b3aabd05feaaaac4b13f6cbebb0b7))
- *(mcp)* Provenance-based work-item co-occurrence — /cooccurrence (quipu#37)([edc845d](https://github.com/scbrown/quipu/commit/edc845de025ca98887fb36b0336e53076d636a29))
- *(mcp)* Committed-tier policy evaluation — /policy/check (the loom, Phase 1 runtime)([02eff07](https://github.com/scbrown/quipu/commit/02eff07ee413d5f3ae3fc21c577303224be996d3))
- *(mcp)* Verifier registry — the Phase-0 authority layer (the loom)([c41ddcb](https://github.com/scbrown/quipu/commit/c41ddcb2b439b23bef91592774fd5beb9d23d84d))
- *(signing)* V1 verdict signing — the loom's Phase-0 root of trust([2336fc7](https://github.com/scbrown/quipu/commit/2336fc7031be230d3e0927cf5851c0ec130ea64d))
- *(retract)* Triple-level retraction — entity + predicate + value([758cf51](https://github.com/scbrown/quipu/commit/758cf5171482cde144466c561685ffb7c9196c88))
- *(shapes)* AnsibleGroup + TerraformResource node shapes([184aef4](https://github.com/scbrown/quipu/commit/184aef4197156d02e34e335e9c23094ea631dcb8))
- *(shapes)* Declare Incident, FailurePattern, SoftwareVersion, StoragePool([25e47a7](https://github.com/scbrown/quipu/commit/25e47a7e2b19274ea1b1c6cb4d0750c1c621d7ac))
- *(shapes)* Declare ClaudeCodeHook; aegis:Guard deliberately NOT declared([b7b31ad](https://github.com/scbrown/quipu/commit/b7b31ad449f5f60cebd7385fe670bb41a0715df7))
- *(server)* GET /version — the git SHA of the running build([6ee8412](https://github.com/scbrown/quipu/commit/6ee84129e2d72ca7d6f2763ea67e3a84e20a1ca8))

### Documentation

- The documented build must produce quipu-server — name --features onnx([1da8a09](https://github.com/scbrown/quipu/commit/1da8a090a21a60ae7811b7ba3a696476feffed0e))

### Fixed

- *(onnx)* Bind embedder inputs by name, not positionally([cafb2f7](https://github.com/scbrown/quipu/commit/cafb2f75375e5dffcd424d7f55f0389d6f532217))
- *(onnx)* Use real attention mask — pad tokens collapsed embeddings([cb7e620](https://github.com/scbrown/quipu/commit/cb7e62080bc6feabeb09c08053da25eb867f8112))
- *(shapes)* Reconcile SHACL shapes to what /episode actually emits([3d2cad3](https://github.com/scbrown/quipu/commit/3d2cad3dc0d0348a516db004075920391c50bd23))
- *(sparql)* IsBlank() was aliased to isIRI() — it matched the whole store([f0c70b7](https://github.com/scbrown/quipu/commit/f0c70b7fbf5b2cef674fbfe3e8488cb437c92cd3))
- *(episode)* Reject untyped nodes with a clear error, not a whole-episode Turtle 400([3769fa9](https://github.com/scbrown/quipu/commit/3769fa987cbc548d4b8205a42243ba4f84cff0b6))
- *(store)* Create idx_geav in the named-graph migration, not INIT_SQL([ae75e80](https://github.com/scbrown/quipu/commit/ae75e80e50fc9068d3cef89788895648e59f3d10))
- *(overlay)* Dedupe compose_view over re-asserted base facts (found in 69co live deploy)([e1288fe](https://github.com/scbrown/quipu/commit/e1288fe376c7b323cbeb9118a196530eebf7518f))
- *(cli)* --version/--help are pure reads, never open a store([a87ce9f](https://github.com/scbrown/quipu/commit/a87ce9f09a13fde6137150038a5e452bbab78c82))
- *(search)* Dedupe /search results by entity, keep best-scoring row([4f1c506](https://github.com/scbrown/quipu/commit/4f1c50677fa3fafae322a88c78cda7ccb95f3798))
- *(retract)* Episode retraction no longer orphans node identity([bfe7948](https://github.com/scbrown/quipu/commit/bfe7948d087affdd9448d026138ed5a3bb72e637))
- *(rdf)* Preserve language tags and datatypes in the Value model([f4d49df](https://github.com/scbrown/quipu/commit/f4d49dffa3e11ab4cc350bdef4c6ebd5bf447fad))
- *(shapes)* Add `get` (content read-back) and reject unknown actions([eb319be](https://github.com/scbrown/quipu/commit/eb319be56129be7677b77e02e0783b56f691ed87))
- *(retract)* One retraction datum per triple, not per backing row([26bd04b](https://github.com/scbrown/quipu/commit/26bd04bec37ff5af025d445d3f28c0aea2b4663a))
- *(retract)* Two-type coverage + refuse orphaning an entity's last rdf:type([0bae616](https://github.com/scbrown/quipu/commit/0bae6168f585e91187f957194f01d653693633ed))
- Scrub internal identifiers to zero, untrack the runtime store, add the RATCHET([258c6d7](https://github.com/scbrown/quipu/commit/258c6d7744cc5da2b585790a252b496666233473))
- *(auth)* Close 3 write routes that bypassed read-only + bearer auth, and enforce the list([7604448](https://github.com/scbrown/quipu/commit/7604448232809e8e7ea3b5379269c1bbfc2269b0))
- *(config)* Actually mint IRIs under the configured base_ns([7d54b10](https://github.com/scbrown/quipu/commit/7d54b105723324fbacef259519be6c29574f6739))
- *(group_ids)* Make code, doc, test and schema agree — provenance, not isolation([3b1762a](https://github.com/scbrown/quipu/commit/3b1762a453f5b46530639b08d109d0403a8638e8))
- *(server)* Re-tier 5 writing ro_handler! routes as rw, and enforce tier==classification([51a1436](https://github.com/scbrown/quipu/commit/51a1436bcd814bd75774cccc5ec9549338c01df1))

### Testing

- *(shapes)* Guard the SHACL shape invariants against drift([038c2f3](https://github.com/scbrown/quipu/commit/038c2f314024ca10f8f0309e63a5795fe0521ac9))
- *(retract)* Lang/typed literals stay precisely retractable([0579895](https://github.com/scbrown/quipu/commit/057989520b78893191aa4d7145d34821cb0f8c49))

## [0.3.3] - 2026-07-13

Graph analytics, a live report endpoint, episode-scoped retraction, and
caller-controlled CLI ingest.

### Added

- **Deterministic Louvain community detection (#31)** — community
  structure over the entity graph with stable, reproducible assignments.
- **Live graph report endpoint + `quipu_report` MCP tool (#32)** —
  on-demand orientation over the graph (size, central entities, activity)
  exposed via HTTP and MCP.
- **Episode-scoped logical retraction endpoint (#33)** — retract the
  facts asserted by a named episode without disturbing others.
- **`--base-ns` on `episode` (#28)** — override the namespace IRIs are minted in
  (defaults to the built-in aegis namespace), so non-aegis deployments can use
  the validation-carrying episode abstraction instead of routing around it.
- **`--timestamp` on `knot` / `episode` / `retract` (#27)** — supply the
  source-true `valid_from` (e.g. an upstream event time) instead of the exporter
  wall-clock, so bitemporal history imports keep their original valid-time. A
  lightweight ISO-8601 shape check rejects malformed values.

## [0.3.1] - 2026-06-27

Critical SPARQL query-engine correctness fixes.

### Fixed

- **FILTER builtins were no-ops (#12)** — `FILTER(CONTAINS(...))`, `isIRI`,
  `STRSTARTS/STRENDS`, and nested `CONTAINS(LCASE(STR(?x)), ..)` returned ALL
  rows regardless of the predicate (only `Regex` was handled; everything else
  passed through). Implemented CONTAINS/STRSTARTS/STRENDS/isIRI/isBlank/
  isLiteral/isNumeric (bool) + STR/LCASE/UCASE (value). This restores text
  search in `tool_context`/`unified_search` (and Bobbin's `knowledge_context`,
  which wraps it) and entity-linking filters.
- **COUNT / OPTIONAL inflation (#13)** — a triple re-asserted across
  transactions left multiple current rows for the same `(e,a,v)`; BGP queries
  lacked `DISTINCT`, so duplicates multiplied under OPTIONAL/joins (e.g. 23174
  rows for 11 entities) and inflated `COUNT` (the bogus Shapes-Distribution
  counts). Added `DISTINCT` to the current-fact selects (BGP, rdf:type/subclass,
  property paths) — one solution per current triple.

## [0.3.0] - 2026-06-27

Graph-algorithm ranking, cross-origin API access, and a Web UI overhaul.

### Added

- **PageRank & Personalized PageRank** over the projected graph —
  `page_rank()` + `PageRankConfig`, exposed via `tool_project`
  (`"algorithm": "pagerank"` / `"ppr"`, with `seeds`/`damping`/`max_iters`),
  the `quipu project` CLI, REST `POST /project`, and MCP. Closes the
  long-standing "centrality" gap (only `in_degree` shipped before). Consumed by
  Bobbin's PPR retrieval ranking signal.
- **CORS** on the HTTP API (`/query`, `/search`, `/episode`, …) incl. OPTIONS
  preflight, so browser clients like Bobbin's Knowledge tab can call quipu
  cross-origin (#5).

### Fixed (Web UI)

- **Graph Explorer** uses a force-directed (cose) / hierarchical layout instead
  of the unreadable grid at large entity counts (#6).
- **Timeline** orders newest-first, hides decommissioned `graphiti-fact-*`
  episodes, and shows a summary line + per-episode entity-count chips (#8;
  partial #7).
- **Workbench SPARQL editor** renders on first view (was blank when initialized
  in a hidden container) with a plain-textarea fallback (#9).

### Known issues (fast-follow, 0.3.1)

- #7 (remove `graphiti-fact-*` episode data) and #10 (merge duplicate
  `aegis:WebApplication` entities) are deploy-gated live-data migrations; the UI
  symptom for #7 is already mitigated above.

## [0.2.0] - 2026-04-12

### Reasoner

- **Impact analysis CLI** — `quipu impact <entity-IRI>` walks entity edges via
  BFS with configurable hop depth and predicate filters
  ([c49ee8e](https://github.com/scbrown/quipu/commit/c49ee8e))
- **Datalog rule engine** — rule AST, Turtle DSL parser, stratified
  negation-as-failure with cycle detection, semi-naive evaluation via `datafrog`
  with full provenance tracking; `quipu reason` CLI command
  ([1f71b44](https://github.com/scbrown/quipu/commit/1f71b44),
  [8710ea8](https://github.com/scbrown/quipu/commit/8710ea8),
  [2473eb4](https://github.com/scbrown/quipu/commit/2473eb4),
  [37c192e](https://github.com/scbrown/quipu/commit/37c192e))
- **Reactive evaluation** — `TransactObserver` keeps derived facts fresh as base
  facts change; delta-aware re-evaluation triggered only by affected predicates
  ([aab6d30](https://github.com/scbrown/quipu/commit/aab6d30))
- **Counterfactual queries** — `Store::speculate()` forks a hypothetical view via
  SQLite SAVEPOINT; `quipu impact --remove` flag, REST `POST /impact` endpoint,
  and `quipu_impact` MCP tool
  ([563e6c2](https://github.com/scbrown/quipu/commit/563e6c2))

### Web UI

- **SPARQL Workbench** — syntax-highlighted CodeMirror editor with tabular/JSON
  output, query examples library, and time-travel parameter support
  ([65b5967](https://github.com/scbrown/quipu/commit/65b5967))
- **Temporal Navigator** — episode timeline with chronological view, extracted
  entities, and metadata display
  ([fc0e0ab](https://github.com/scbrown/quipu/commit/fc0e0ab))
- **Web component export** — embeddable `<quipu-graph>`, `<quipu-sparql>`,
  `<quipu-entity>`, `<quipu-timeline>`, `<quipu-schema>` custom elements for
  embedding Quipu panels in any page
  ([2153019](https://github.com/scbrown/quipu/commit/2153019))
- **Semantic Web APIs** — Spotlight entity recognition (`POST /spotlight`),
  Triple Pattern Fragments (`GET /fragments`), OpenRefine reconciliation
  (`POST /reconcile`), and content negotiation on `/entity/{iri}`
  ([2153019](https://github.com/scbrown/quipu/commit/2153019))

### Server

- **Entity format sub-path routes** — `GET /entity/{iri}/json` and
  `/entity/{iri}/ttl` replace suffix-based routes for axum 0.8+ compatibility
  ([583de29](https://github.com/scbrown/quipu/commit/583de29),
  [4d80832](https://github.com/scbrown/quipu/commit/4d80832))

### Test Fixtures

- **Seed binary and justfile recipes** — `just fixtures seed` and
  `just fixtures load` for populating test databases with realistic data
  ([cf0518a](https://github.com/scbrown/quipu/commit/cf0518a),
  [564436e](https://github.com/scbrown/quipu/commit/564436e))

### Documentation

- Comprehensive mdbook chapters for the reasoner — concepts, rule-builder
  tutorial, and CLI reference
  ([860dec3](https://github.com/scbrown/quipu/commit/860dec3))
- Reasoner design document
  ([340a55d](https://github.com/scbrown/quipu/commit/340a55d))
- Test fixtures design document
  ([3638c16](https://github.com/scbrown/quipu/commit/3638c16))

## [0.1.0] - 2026-04-05

Initial public release.

### Knowledge Graph Core

- **EAVT bitemporal fact log** — immutable fact storage with transaction time
  and valid time, time-travel queries, full audit trail
  ([49b5321](https://github.com/scbrown/quipu/commit/49b5321))
- **RDF data model** — IRIs, blank nodes, typed literals via oxrdf; import/export
  Turtle, N-Triples, JSON-LD, RDF/XML
  ([4e44b38](https://github.com/scbrown/quipu/commit/4e44b38))
- **SPARQL 1.1 query engine** — SELECT, ASK, CONSTRUCT, DESCRIBE with BGP, JOIN,
  UNION, FILTER, OPTIONAL, ORDER BY, GROUP BY, HAVING, aggregates, BIND, property
  paths, RDFS subclass inference, and temporal queries (`valid_at`, `as_of_tx`)
  ([a742c91](https://github.com/scbrown/quipu/commit/a742c91),
  [97a9e7e](https://github.com/scbrown/quipu/commit/97a9e7e),
  [c5795ce](https://github.com/scbrown/quipu/commit/c5795ce),
  [8102262](https://github.com/scbrown/quipu/commit/8102262),
  [b839298](https://github.com/scbrown/quipu/commit/b839298),
  [46db89f](https://github.com/scbrown/quipu/commit/46db89f),
  [280ac51](https://github.com/scbrown/quipu/commit/280ac51))
- **SHACL validation** — write-time schema enforcement with persistent shape
  storage and structured feedback (severity, focus node, path, message); optional
  via `shacl` feature flag
  ([08f8cb8](https://github.com/scbrown/quipu/commit/08f8cb8),
  [cf4de8d](https://github.com/scbrown/quipu/commit/cf4de8d),
  [9949807](https://github.com/scbrown/quipu/commit/9949807))
- **Aegis ontology SHACL shapes** — pre-built shapes for infrastructure entities
  ([da19a7b](https://github.com/scbrown/quipu/commit/da19a7b))
- **Code entity SHACL shapes** — shapes for CodeModule, CodeSymbol, Document,
  Section, Bundle
  ([182dfa7](https://github.com/scbrown/quipu/commit/182dfa7))

### AI-Native Features

- **Episode ingestion** — structured write path for agent-extracted knowledge
  with typed nodes, edges, provenance tracking, SHACL validation gate, and
  batch ingestion
  ([4e26495](https://github.com/scbrown/quipu/commit/4e26495),
  [9f70a0c](https://github.com/scbrown/quipu/commit/9f70a0c))
- **Dual vector backends** — default SQLite (brute-force cosine similarity) or
  optional LanceDB (ANN with predicate pushdown, Arrow columnar storage, full-text
  search) via `--features lancedb`
  ([0723c08](https://github.com/scbrown/quipu/commit/0723c08),
  [ea669c9](https://github.com/scbrown/quipu/commit/ea669c9),
  [bb86cb6](https://github.com/scbrown/quipu/commit/bb86cb6),
  [455a8e8](https://github.com/scbrown/quipu/commit/455a8e8))
- **Hybrid search** — SPARQL filters candidates, vector similarity ranks them;
  type constraints pushed down into the vector index
  ([ff46399](https://github.com/scbrown/quipu/commit/ff46399))
- **Auto-embed on write** — entities automatically embedded at knot/episode
  ingestion time
  ([126b7ea](https://github.com/scbrown/quipu/commit/126b7ea))
- **Context pipeline** — unified knowledge context for agent consumption with
  text search, link expansion, configurable depth and budget
  ([815e640](https://github.com/scbrown/quipu/commit/815e640))
- **EmbeddingProvider trait** — shared ONNX pipeline for auto-embedding queries
  in search endpoints
  ([95e18ee](https://github.com/scbrown/quipu/commit/95e18ee))

### Interfaces

- **CLI** — `quipu knot`, `quipu read`, `quipu cord`, `quipu unravel`,
  `quipu validate`, `quipu episode`, `quipu retract`, `quipu repl`, `quipu stats`
  ([89387ad](https://github.com/scbrown/quipu/commit/89387ad),
  [3ed26ea](https://github.com/scbrown/quipu/commit/3ed26ea),
  [fe0604f](https://github.com/scbrown/quipu/commit/fe0604f))
- **REST API** — axum server mirroring MCP tool surface with Graphiti-compatible
  `/search/nodes` and `/episodes/complete` endpoints
  ([a9eb8fa](https://github.com/scbrown/quipu/commit/a9eb8fa),
  [daef471](https://github.com/scbrown/quipu/commit/daef471))
- **Web UI** — standalone graph explorer with force-directed visualization,
  SPARQL workbench, episode timeline, and schema inspector
  ([32cf2ae](https://github.com/scbrown/quipu/commit/32cf2ae))
- **MCP tools** — 11 tools for agent integration including `quipu_context`,
  `quipu_episode`, `quipu_search_nodes`, `quipu_search_facts`, `quipu_retract`
  ([a53f5c0](https://github.com/scbrown/quipu/commit/a53f5c0),
  [3146322](https://github.com/scbrown/quipu/commit/3146322),
  [3b104fd](https://github.com/scbrown/quipu/commit/3b104fd))

### Infrastructure

- **Graph projection** — petgraph API with centrality, connected components,
  shortest path algorithms
  ([d270132](https://github.com/scbrown/quipu/commit/d270132))
- **Federation** — `GraphProvider` trait for multi-source queries
  ([0842816](https://github.com/scbrown/quipu/commit/0842816))
- **Configuration** — `QuipuConfig` with `.bobbin/config.toml` support
  ([c13baf2](https://github.com/scbrown/quipu/commit/c13baf2))
- **Bobbin integration** — namespace registration, code entity IRI patterns,
  external vector provider delegation, cross-repo import reconciliation,
  unified search results with source tagging
  ([dee600c](https://github.com/scbrown/quipu/commit/dee600c),
  [2fe48a7](https://github.com/scbrown/quipu/commit/2fe48a7),
  [a3b148d](https://github.com/scbrown/quipu/commit/a3b148d),
  [f1be2e0](https://github.com/scbrown/quipu/commit/f1be2e0))

### CI/CD

- GitHub Actions with fmt, clippy, test, and build jobs with caching
  ([c05d534](https://github.com/scbrown/quipu/commit/c05d534))
- release-plz for automated version bumps and changelog generation
  ([01b7808](https://github.com/scbrown/quipu/commit/01b7808))
- Pre-commit hooks for formatting, linting, and file size limits

### Documentation

- Comprehensive mdbook with persona-driven tutorials, SPARQL guide, and recipes
  ([d6504d2](https://github.com/scbrown/quipu/commit/d6504d2))
