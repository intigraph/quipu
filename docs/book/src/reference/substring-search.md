# Explicit substring search

An optional SQLite FTS5 trigram index accelerates current, local subject-only
projections of plain-string substring matches. Queries do not create or backfill
the index. Without a required-index header, unsupported expressions and
historical reads retain the ordinary evaluator.
Central composed reads use per-file substring candidates when every
mounted file has a complete index at the captured current cut.

Pass `--kind substring` explicitly because the default is `keyword`. The default
batch size is 500. During the protected ingest window, including both boundary
minutes, backfill stops before opening or creating the index.

Prepare an owned, quiescent database copy with the matching binary:

```sh
quipu search-index backfill --kind substring --batch-size 10000 --db COPY.db
quipu search-index status --kind substring --db COPY.db
```

Each backfill invocation processes one bounded batch; an operator decides whether to run
another. The CLI retains its existing protected ingest-minute refusal: backfill
refuses during UTC minutes 10 through 20 of every hour. Always name the action.
A bare `quipu search-index` means `status`, but `quipu search-index --kind
substring` without an action is refused, because the parser reads `--kind` as
the action. `status`
opens the store through the maintenance path; it is not a promise of a file-free
observation. A complete, supported schema is required for `ready: true`.

A new owner file for a graph-set move gets its index from
[`quipu pilot set-prepare`](../recipes/graph-set-preparation.md#substring-index).

The derived tables and transaction triggers track current inserts, retractions
and rollbacks. They are omitted from logical exports; receivers prepare their own
index. Exact RDF equality is checked after fingerprint collisions. Language and
typed literals retain ordinary SPARQL semantics.

Clients requiring this path send `X-Quipu-Require-Substring: v6` on `/query`.
The server checks completeness before evaluation, pins readiness and facts in
one SQLite read snapshot, and echoes `X-Quipu-Substring-Index: v6` on success.
An unsupported header value, a missing or incomplete index, or a historical
read (`tx`, including an owner pin, or `valid_at`) returns HTTP 400 without
the success header. The server does not retry with a scan. Federated and
ordinary attached-provider reads also fall outside this contract.
Opt-in [central composed reads](central-composed-reads.md#substring-contract)
check every mounted file and retain their shared admission memory budget.
On the legacy path, the connection-local SQLite cache is capped at 8 MiB, preserving smaller caller
budgets; cache and mmap policies are restored after success, error or unwind.
This bounds that cache, not the whole query's memory or result size.

To remove the optional index, first stop dependent full-field consumers and
quiesce the database, then use the matching binary:

```sh
quipu search-index drop --kind substring --db COPY.db
```

Remove the derived triggers before rolling back to a binary that lacks their
codecs. Facts remain intact, and requiring clients then refuse until preparation
is explicitly restored. Production adoption is a separate operator decision.

See the [synthetic before/after demo](https://github.com/intigraph/quipu/blob/main/docs/probes/pr-demos/substring-search/README.md).
