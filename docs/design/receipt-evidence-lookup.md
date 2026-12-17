# Bounded current execution evidence by exact receipt

Status: source-stage library read. No server route, MCP tool, stored query,
graph, executor or access grant is added. Nothing here was run against live
data.

## Question

For one fixed committed named graph and one exact receipt, at one current
snapshot: which single entity carries the receipt, and what result and target
revision did a trusted writer record for it? The answer is either complete
and unique, or a refusal. There is no partial answer and no "latest wins".

## Contract

`Store::receipt_evidence(&ReceiptEvidenceRequest)` in
`src/store/receipt_evidence.rs`.

| Requirement | How the reader meets it |
|---|---|
| Fixed graph | The graph IRI must resolve, read-only and inside the pinned snapshot, to a registered `committed` named graph. ROOT (`g = 0`), overlays and unknown graphs refuse with `UnknownGraph`. Facts in ROOT or another graph are never read. |
| Exact receipt | The receipt is matched as the encoded plain string literal, byte for byte. No prefix, case folding or typed-literal equivalence. |
| One current snapshot | An existing caller transaction refuses with `InvalidRequest` to exclude stale snapshots and uncommitted writes. A fresh read transaction is pinned by the head read, which is the first database read of the call. Graph eligibility, term resolution, slot reads, provenance and value fetches all run inside it, bypassing the term cache. The answer carries that snapshot's `head_tx`. |
| Distinct slots | The three attribute IRIs must resolve to three different terms. Aliased attributes refuse with `InvalidRequest`, so one row can never supply two slots. |
| Trusted writer provenance | The `transaction_auth` principal of the writing transaction must be in the caller's `trusted_writers`. The declared `actor` and `source` columns are ignored, so a spoofed actor refuses with `UntrustedWriter`. |
| Unique result and target revision | The receipt, result and revision slots each read current facts (`op = 1 AND valid_to IS NULL`) and must each return exactly one row. Two rows refuse with `Conflict(slot)`, whatever their transaction order or valid time. |
| Explicit completeness | A missing result or revision refuses with `Incomplete(slot)`. Only a full three-slot answer is returned. |
| Freshness | The caller passes `fresh_from` and `now` as canonical whole-second UTC. The reader keeps no clock. Evidence before the window refuses with `Stale`. Evidence after `now` refuses with `NotYetValid`. A non-canonical stored instant refuses with `Stale`. |
| Stale newer facts | A later fact that changes a slot without being bound to the receipt is not taken as current truth. A second current value refuses with `Conflict`. A retract-and-replace in a later transaction refuses with `SplitProvenance`, because all three slots must share one transaction and one valid-from. |
| At most two candidate rows | The exact receipt probe and each slot read use `LIMIT 2` (`CANDIDATE_ROWS`): enough to tell unique from conflicting, and no more. |
| Indexed work | The receipt probe uses `INDEXED BY idx_active_vge (v, g, e)` on current facts. Slot reads seek `idx_current_gea (g, e, a, v)` on current facts, so slot history is never visited. A query-plan test pins both. |
| Byte bound | The UTF-8 byte count plus one tag byte is checked for overflow and against both byte limits before copying or encoding the receipt. The receipt slot consumes that budget once. Slot reads return `length(v)` only. Each unique row must fit `max_value_bytes` and what remains of `max_total_bytes` before the next slot is read. Only the two admitted values are then fetched, by row id and admitted length. Anything over refuses with `OverBudget(Bytes)`. |
| Work and time bounds | The deadline starts when the call starts. An SQLite progress handler is installed before the first read and counts every VM step of every statement, so short statements cannot escape accounting. It interrupts at `max_vm_steps` or the deadline. The deadline is checked again before success is returned. These refuse with `OverBudget(Work)` or `OverBudget(Time)`. The handler is removed before the read transaction ends. |

## Offline adversarial proof

`src/store/receipt_evidence_tests.rs`, run with
`cargo test --lib receipt_evidence`:

- unique, trusted, fresh evidence is complete at the pinned head;
- identical receipts in ROOT or another graph, a prefix, or a different case
  are `Absent`; unknown and overlay graphs are `UnknownGraph`;
- a second entity with the same receipt or a second literal on the same
  entity yields `Conflict(Receipt)` even when the later write is backdated.
- a reader pinned before a conflicting commit and a writer with an
  uncommitted receipt both get `InvalidRequest`. The caller retains control
  of its transaction.
- a newer result written by an untrusted principal is `Conflict(Result)`, not
  the winner;
- a trusted retract-and-replace of the result in a later transaction is
  `SplitProvenance`;
- a spoofed declared actor with no credential, and an authenticated but
  untrusted principal, are both `UntrustedWriter`;
- stale, future-dated and non-canonical windows refuse;
- a missing result or revision is `Incomplete`;
- oversized values and totals refuse before decoding;
- aliased attributes, including all three set to the receipt attribute, are
  `InvalidRequest` and never complete;
- a graph registered, or evidence terms interned, by a second connection
  after the head is pinned stay invisible to that call;
- a zero deadline, a step budget of 0, 1 or 8, and a deadline that passes
  mid-call all refuse a unique hit with no decoys;
- a receipt at the raw byte cap is over its encoded cap;
- a small total refuses two values that each fit `max_value_bytes`;
- 3,000 decoy rows that carry the receipt literal under another attribute
  exhaust a small step budget (`Work`) and a zero deadline (`Time`), and the
  progress handler does not outlive the lookup;
- query plans seek both index keys and never scan `facts`.

## Prerequisites the source does not supply

These gates stay open. The reader cannot close them itself:

1. **Evidence vocabulary.** No ontology in this repository defines the
   receipt, result or target-revision attributes, or names the graph that
   holds execution evidence. The caller passes IRIs. Choosing them, and
   shaping them in SHACL, is a separate governed change.
2. **Writer of record.** Nothing in this repository writes execution
   evidence. Writers must record all three slots in **one** authenticated
   transaction. Evidence written any other way is refused by design.
3. **Trusted principal set.** The caller supplies `trusted_writers`. Where
   that list lives and who may change it is an authorization decision that
   is not made here.
4. **Exposure.** The reader is a library call only. Adding a REST route, MCP
   tool or stored query would need its own read-authorization review and
   budget defaults. The existing stored-query and SPARQL paths do not give
   this contract: they have no trusted-writer join and no conflict refusal.
5. **Composed and attached stores.** The reader pins the main database only.
   Attached or mounted sources have no shared watermark
   (`query_composed_snapshot`), so evidence held there is out of scope.
6. **Mini-Quipu files.** These omit `idx_current_gea`. Slot reads still
   bind `(g, e, a)`, but may visit slot history until the work bound stops
   them.
