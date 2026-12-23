# Mini-Quipu: current fork, share and merge inventory

Read-only inventory for `aegis-ya9`, 2026-11-28. Source is Quipu main
`01ae4db33b5cc597c54c35cc32ed035bf0b88715`. The installed CLI and the served
`/version` independently reported this clean revision, version 0.19.6.
That establishes revision containment, not execution or enrollment of every API
below. No store was created, copied, attached, merged or reconfigured for this
inventory. Tests named below were inspected, not rerun.

## Changes since this inventory

Rechecked against main on 2026-12-22. The rest of this page is unchanged
as dated evidence for the revision above. Where it says no lifecycle adapter
exists, read it with these later changes:

- **Owner-bound lifecycle CLI.** `quipu mini` (quipu#1426, merge previews
  and portable decisions in quipu#1488) adapts the native lifecycle without a
  second merge algorithm. Its verbs are `register`/`materialize`, `status`,
  `list`, `refresh`, `recover`, `hold`, `plan`, `merge`, `receipt` and
  `retire` (`src/cli_mini_args.rs`, `src/cli_mini_native.rs`). It is
  built on Unix only (`src/cli_mini_unavailable.rs` elsewhere), and it
  acts only for an owner in the protected owner map. `bind`, `promote` and
  `release` parse but refuse: `unsupported-mini-operation` for a
  catalog-bound owner, `catalog-unbound` for a standalone proposal mini,
  which supports only `register`/`materialize`, `list`, `status` and
  `retire --reason abandoned` (`src/cli_mini_unbound.rs`).
  See [the book's mini page](../book/src/sharing/mini.md).
- **Served surface.** A served writer instance adds `POST /mini/list`,
  `/mini/recover` and `/mini/hold` for the authenticated owner's recovery
  controls (`src/server/mini_recovery.rs`).
- **Remote archive promotion.** A dedicated remote owner supports
  [`quipu mini promote`](mini-quipu-cli.md#promote) over HTTPS.
  `POST /mini/promote` and `quipu_mini_promote` admit a signed proposal
  from one registered writable archive member. They do not open a caller's
  mini file or run the local multi-member merge. Retirement after verified
  promotion remains a separate bound local operation.
- **M6.** The per-member decision scoping PR named below as open,
  quipu#1389, has since merged.
- **Base row budget.** A mini's fork base row budget is now configurable,
  with a default of 10,000 (quipu#1531).

## Existing primitives and surfaces

Paths below refer to that exact revision. CLI names are dispatched by
[`src/main.rs`](../../src/main.rs); HTTP routes are registered by
[`src/server.rs`](../../src/server.rs) and its merged route modules. MCP
publication definitions and route parity live under `src/mcp/definitions` and
[`src/mcp_transport.rs`](../../src/mcp_transport.rs).

| Primitive | Implemented behavior and source | CLI / served surface |
|---|---|---|
| Same-store named fork | `Store::fork_create`, lookup/list/diff/drop in [forks.rs](../../src/store/forks.rs). Fork state is a named graph in the same file, based on ROOT at a transaction; not a separate DB | `fork <tx> --name`, `fork list`, `fork diff`, `fork drop`; reads accept `--fork`. [cli_fork.rs](../../src/cli_fork.rs) has no mini-file lifecycle subcommands |
| Same-store fork promotion | Three-way base/ROOT/fork, shape cardinality, per-fact clocks, explicit resolutions and receive/decide in [forks_merge.rs](../../src/store/forks_merge.rs) and `fork_promote[_resolved]` | `fork promote`; served merge decisions/apply accept a fork name, not an arbitrary mini file |
| File-backed mini fork registration | [mini_fork.rs](../../src/store/mini_fork.rs): home registry records fresh file identity, owner cut, exact writable/reference graph membership, base digest and pinned revisions. X1-X5 reject routed writer claims, partial sets, patterns, multiple writable home owners and nesting | Native `GraphSetOwner::record_mini_fork`, `mini_fork`, and legacy-owner functions. No lifecycle CLI/HTTP/MCP adapter found in the dispatch, route and definition surfaces inspected |
| Materialization and local writes | [mini_quipu_local.rs](../../src/store/mini_quipu_local.rs): new file identity/epoch, historical member copy, pinned shapes, `MiniQuipu::open/transact/head/at`; reference SQL backstops and identity-qualified cursors | Native `materialize_mini_quipu` / `materialize_on_legacy`; local `transact` checks writable membership. A raw file copy is refused as a mini. Not an exposed remote lifecycle |
| Mini merge-back | [mini_quipu_merge.rs](../../src/store/mini_quipu_merge.rs) and [mini_quipu_merge_plan.rs](../../src/store/mini_quipu_merge_plan.rs): read mini as theirs, verify home cut/digest/epoch/current authority/catalog, run the fork core under current home gates, return idempotent receipts | Native `GraphSetOwner::merge_mini_quipu` / `merge_on_legacy`. This is already implemented; the missing client surface must adapt it, not implement a new merge |
| Later mini heads and retirement | `later_base` checks the last merged mini head/digest, holds a new head while a remainder is pending, and preserves home-only changes. [mini_quipu_retire.rs](../../src/store/mini_quipu_retire.rs) fences local writes before closing home registration and verifies receipts | Native retire/receipt APIs; no ordinary file deletion as a substitute. Original home cut stays fixed; subsequent planning can use the witnessed merged mini head |
| Full share / pendant export | [share.rs](../../src/share.rs), scope, manifest, queries and scrub helpers produce a content-checked graph artifact. A repository pendant is a share, not a writable SQLite DB. Current `export.nt` members must not be confused with future-format proposals | `share`, project share, `share diff`/review; read-only `POST /share` / `quipu_share` produce bounded payloads, not server-local output paths. Native internal export is explicit |
| Incremental share | [share_delta.rs](../../src/share_delta.rs) builds/materializes a delta against an exact parent; it is an artifact transport, not a new conflict policy | `share --since`, `import delta`; neither is an arbitrary two-store mini lifecycle command |
| Import and promotion | [share_import.rs](../../src/share_import.rs), [share_promotion.rs](../../src/share_promotion.rs): verify/stage a share, then explicitly promote eligible content under normal write gates and local-retraction safeguards | `import`, `import promote`; `POST /import`, `/import/promote` via [snapshot_upload.rs](../../src/server/snapshot_upload.rs); corresponding MCP publication tools. Snapshot upload `/knot/promote` is a separate guarded publication operation |
| Share reconnect | [share_merge.rs](../../src/share_merge.rs), [share_merge_core.rs](../../src/share_merge_core.rs): verified incoming/parent plus current ROOT, common plan, ordered receive/decide and admission gate | `status <share>`, `merge <share>`; served `/merge/decisions`, `/merge/resolve`, `/merge/apply`, and `quipu_merge_*`. Decisions/resolve are reads/pure editing; apply is the writer |
| Git pendant merge | [git_merge_core.rs](../../src/git_merge_core.rs), CLI Git merge, driver and mergetool modules: common per-slot plan projected into artifact content. Git supplies history; no fabricated fact clocks or store transactions | `git-merge`, `merge-driver`, `git-mergetool`; explicit staged decisions/pendant checks. DataBook merge/driver are document projections, not mini DB writers |
| Reconcile/profiled merge sessions | [merge_ingress.rs](../../src/merge_ingress.rs), [merge_adapters.rs](../../src/merge_adapters.rs), [merge_session.rs](../../src/merge_session.rs), pending receipts: bind choices to exact inputs/profile and staleness, report holds and resume remainders | Existing CLI decisions flow and served `quipu_merge_*` profile/resume path. They do not implicitly accept an external mini path |
| Acquisition, bootstrap and replication | [asof_share.rs](../../src/asof_share.rs), acquisition and applier modules: bounded consistent cut, declaration carriage, bootstrap then source-log replay. Graph-set routing/composition selects an authoritative owner | `/acquire`, `/acquire/composed`, `/acquire/eligibility`, `/share/asof`, replication routes. These are read/bootstrap/replica facilities, not authority to merge speculative client edits |

## What “one write core” means on this main

The three merge adapters already share `merge_core` value planning:
`forks_merge` calls `plan_merge`/selection; `share_merge_core` calls
`plan_merge` and persists ordered steps through the ordinary write gate;
`git_merge_core` calls `plan_slot` and projects receive/decide into a Git
artifact. The mini path deliberately calls the fork planner. It does not route
mini proposals through snapshot promotion or a second share writer.

That is not a claim that every write operation is a merge, or that the whole
`aegis-karb` rollout/acceptance is finished. Explicit profiled sessions and the
live shadow census have separate gates. Snapshot import/promotion, signed
client admission and replay are distinct operations; none should be substituted
for mini merge-back merely because it can write facts.

Source controls already cover oracle C1-C8 plan parity, partial modes, a
sabotage path with share inputs, current-shape refusal, later-head/remainder
handling, carried writer versus authenticated applier and retirement. See
`src/store/mini_quipu_merge_tests.rs`, `mini_quipu_merge_later_tests.rs`,
`mini_quipu_merge_carriage_tests.rs`, and `mini_quipu_retire_tests.rs`.
M1 (`aegis-2g7f`), M2 (`aegis-6kf`), M3 (`aegis-abt`), M5 (`aegis-7i2m`)
and provenance carriage (`aegis-2ndq.1`) are recorded closed. Do not file them
again based on the older “proposed child slices” wording in the lifecycle note.

There is a known outstanding multi-member correction: PR #1389
(`aegis-i2h4`, M6) scopes decisions to each member before applying them and
adds the generic lifecycle walkthrough. At this inventory it is OPEN at
`b8e7ffed6dc5aecab306b8bcedcde5b1845228fc`, not part of the pinned main.
Without the fix, a decision for one member can be rejected by an unchanged
member, holding an otherwise resolvable whole-set merge. Native API presence
therefore does not establish readiness for a per-agent whole-board client.
The adapter must take this correction; the later Seeds acceptance reuses M6's
generic fixture rather than filing or implementing it again.

## What #1328 / 2ndq.2 added

Merge `fe32bc9d22469665268da812f414f122316a1908` is contained in the pinned
main. It added structural outward scrub of transaction declarations, as-of
carriage, manifest disclosure and receiver refusal, not a Seeds mini client:

- `asof_share::Request.destination` defaults outward. The cut carries stored
  declaration rows through `support.rs`; `share_scrub.rs` removes `host` and
  `session` for non-internal destinations before serialization.
- The manifest reports `declarations_scrubbed`; explicitly internal cuts retain
  those fields. `applier_bootstrap.rs` rejects an outward artifact carrying
  the forbidden fields before importing its records.
- `src/asof_share/declarations_tests.rs` inspects serialized records, imports a
  valid outward cut, retains internal declarations, and refuses a relabelled
  internal cut without changing the replica digest.
- Limits remain: no free-text actor/source scrub policy is inferred, frozen
  records lack carried declarations and remain unknown, and this as-of path
  does not establish a regex scrub contract for arbitrary content.

## Seeds integration gap and next source work

Seeds main `196fb44a0e7e0d4593aec0b30610e0953aa184ed` already supports an
explicit local `--store` and a Quipu-backed graph. Its
`src/quipu_backend.rs::writable` can register/replace the shipped Seeds shapes;
using that constructor unmodified on a mini could replace its pinned local
validation contract. `MiniQuipu::store()` is borrowed, whereas the Seeds
backend owns a `Store`: the membership-checked write seam needs an explicit
adapter. Reopening the path as an unrestricted ordinary store is not that
adapter.

Seeds `src/sync.rs` also has a field-level snapshot `merge3`, sync/push plans
and revision-guarded commits. That is an existing Seeds transport feature,
not evidence that it invokes Quipu mini fork promotion or preserves its
receive/decide/provenance semantics. The mini mode must select the Quipu core
path explicitly, with no silent fallback to the old sync path.

See the [one-page per-agent design](per-agent-seeds-mini.md). Next slices are
an owner-bound generic lifecycle adapter, explicit Seeds mini-store integration,
and a two-agent disposable acceptance fixture, with dependencies recorded on
`aegis-2ndq`, including the existing M6 correction before the adapter.
Remote delivery reuses the existing `aegis-s24.4` work and its
existing signing-registry trust anchor; this inventory grants no activation.
