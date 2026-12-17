# Projection page validity across a transaction change

Status: option A implemented behind `validity = true` on a projection
declaration (off by default). Not enabled on any deployment.

## Problem

`POST /projections` `rows` pages through a projection one read snapshot at a
time. Each page carries `tx`. The contract says a page whose `tx` differs from
the first page's is another snapshot, so the client restarts rather than
splicing. A board client that loads several listings at startup pays for the
restart whenever any write lands mid-load. That includes a write to a graph or
predicate its pages never read. The client cannot prove that pages read at
transaction N are still the pages it would read at N+k, so it re-reads them.

## Options

**A. Validity proof.** A page states a token that changes whenever anything
the page could read changes. Two pages with the same token splice. A cheap
check answers whether held pages are still valid.

**B. Pinned snapshot.** A read pins transaction N. Later page requests read as
of N across requests until the pin expires.

| | A: validity token | B: pinned snapshot |
|---|---|---|
| Read cost | One indexed counter lookup per selected graph, plus an indexed row check if a known graph lacks a counter | None per page, but each pin is a held SQLite read transaction or a rebuilt as-of view |
| Write cost | One counter upsert per matching fact write per enabled projection. Bulk freeze uses one per enabled projection for the whole graph | None directly |
| Memory and WAL | One row per (projection, graph). Nothing is retained between requests | A held read transaction stops WAL checkpointing past N, so the WAL grows with every write for the pin's lifetime. Each pin also holds a pooled read connection |
| Memory-constrained hosts | No new resident state and no WAL retention | Needs TTL, per-client count caps and a global cap, plus a fail-closed path when any is hit |
| Failure mode | False "changed" costs a re-read. An equal token for different rows is never issued | Expired or evicted pin. The client must detect it and fail closed to a full re-read |
| Existing primitives | The write-maintained projection triggers and their in-transaction commit and rollback, plus `tx` ids on each answer | `tx` ids and `/share/asof` cut bounds (time and WAL ceilings). The projection table holds only current state, so as-of reads of it do not exist yet |
| API | `validity` on `rows` and `aggregate` answers, plus `{"action": "validity"}` | A pin id on the first page, a pin TTL, and pin refusals |

The change stream (`GET /changes`) could answer "did anything this projection
reads change between N and M" without new write work. It would cost a scan of
every transaction in that range per check, filtered by graph and predicate,
and the projection's predicate set would have to be reconstructed client-side.
The trigger counter answers the same question in one point read.

## Decision: A

A is smaller and adds no retained state. Pinned snapshots are the risk the
item names: a WAL that cannot checkpoint while any pin lives. Projection rows
are current state only, so B would also need a new as-of read path for them.
A reuses the one place every projected write already passes through.

## Design

- **Opt-in:** `validity = true` on a `[[quipu.projections]]` entry, `false` by
  default. An off declaration keeps its definition hash and trigger body
  exactly, so upgrading rebuilds nothing. Turning it on or off changes the
  hash, so install rebuilds that projection's triggers.
- **Counter:** `projection_versions(name, g, v)`. Each projection trigger
  (insert, update, delete on `facts` for the projected predicates) also runs
  `INSERT … ON CONFLICT DO UPDATE SET v = v + 1` for the touched graph. It runs
  in the writing transaction, so a rolled-back or refused write bumps nothing.
  During set-based freeze, the store replaces per-row triggers with one
  counter upsert per enabled projection for the deleted graph, even if no
  projected facts match. Unknown triggers still force per-row deletion.
- **Epoch:** every build or rebuild of a validity projection bumps a
  per-projection epoch row (graph id `-1`, never a real graph). A token from
  before a rebuild, or from before validity was toggled back on, never equals
  one from after it. Installation seeds counters for all populated graphs.
  Deleting a graph counter advances the epoch in that transaction, so even
  the next fact write cannot recreate a previously issued token. Reinstalling
  repairs missing counters and advances the epoch on repair. If the epoch
  itself was lost, installation starts with a fresh random epoch.
- **Token:** opaque string built from the epoch and each selected graph's
  counter, in request order. Only an empty or unknown graph can
  use zero for an absent counter. Its first projected write sets the counter to 1
  or more. The token is read in the same snapshot as the page or aggregate.
- **Conservative:** a counter covers the whole graph of that projection,
  regardless of the page's `where`, `key_in` or window. Any write to a
  projected predicate bumps it, even one that leaves the row unchanged.
- **Fail closed:** a missing counter table, epoch or populated graph counter,
  or a declaration without the flag, yields no token (`validity` absent on rows
  and aggregates, `null` from
  the check). The client then has no proof and re-reads.

## API

- `rows` answers from a validity projection carry `"validity": "<token>"`.
  The same applies to `aggregate`, including empty and grouped results.
  Compare tokens only for the same store, projection and ordered graph list.
  Equal tokens prove the underlying rows agree across pages and aggregates
  even when their filters or `tx` differ. If any token is missing or differs,
  restart the full read. A certificate also reads class membership outside
  the projection, so its counts are outside this proof.
- `{"action": "validity", "name", "graph" | "graphs"}` returns
  `{"validity", "tx"}` from one snapshot. A client holding pages compares the
  token and reuses them when it is unchanged. It refuses an uninstalled or
  stale declaration, as the other actions do.
- `list` reports `validity` per declared projection and advertises the
  `validity` action.

## Not in this change

No deployment enables the flag, and no admission limit changes. Adoption
belongs to the client: keep pages whose token matches, and re-read only on a
mismatch. The separate `summary` action does not carry a token.
