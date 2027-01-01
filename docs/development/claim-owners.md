# Co-owned claims (`claim_owners`)

Identical facts asserted by different sources keep independent ownership:
a value stays visible until its last owner retracts it
(`quipu_retract_source`, `quipu_retract_episode`). Every episode is its own
source, `episode:<name>`. Before co-owners existed, a producer that re-sent
an unchanged node in every delivery added one **current** `facts` row per
value per delivery. Five deliveries gave five current label rows for one
label. Every reader of that entity's current claims paid for all of them:
embedding text, SHACL post-state focus reads, entity history and index
maintenance.

## Write path

When an `episode:` source asserts a value that already has a current row in
the same graph, the store records the episode as a **co-owner** in
`claim_owners` instead of adding another `facts` row. Two other conditions
apply: the assertion's validity is open, and it starts no earlier than the
current row. Same-source re-assertions were already no-ops and still are.
A changed value is unaffected: it is a different value, so it gets its own
row, and whatever closes the old value closes it as before.

A transaction that ends another claim on the value and makes one of its own
also gets its own row, in place of the retraction record. `facts` has one row
per value and transaction, and the feed derives the end of the other claim from
the row it closed. A co-owner there would later need the slot of a record that
has been served.

| Event | Former layout | Co-owner layout |
| --- | --- | --- |
| Episode B re-asserts A's current value | new current row (tx B) | `claim_owners` row (tx B) |
| B retracts | B's row closes, plus a retraction record | B's co-owner row closes |
| A (row owner) retracts | A's row closes; B's row stays current | A's row closes; B moves into `facts` with tx B and B's `valid_from` |
| A retracts while a later row of another owner is current | A's row closes; B's row stays current | the same as above: B still moves into `facts`, or it would lapse |
| Unscoped retraction or supersede | every row closes | every row closes; co-owners lapse with them |

A co-owner is live while it is open **and** a current `facts` row with a
smaller transaction exists for the same `(e, a, v, g)`. Any path that closes
every current row therefore ends co-ownership without having to know about
the table. A later re-assertion, which always has a newer transaction, never
revives a closed co-owner.

### Promotion and the change feed

A promoted co-owner's row has its own, older transaction, which followers have
already read. Its `claim_owners` row is therefore kept, with `retracted_tx` set
to the promoting transaction and no `valid_to`. (A co-owner that was itself
retracted has both.) The change feed uses that record in two ways
(`src/store/changes_carry.rs`):

- the older transaction is still served without the promoted row;
- the retraction that caused the promotion also states the claim that now holds
  the value, as an `assert` marked `carried`.

Promotion never replaces a row. An older version could record a co-owner in a
transaction that also holds a retraction record of the same value. Retracting
the row owner then fails with `claim takeover refused`, names the transaction
and writes nothing. Retract the co-owner's claim first, and assert it again
afterwards if it still holds.

The second rule covers every scoped retraction that leaves another owner,
including owners with rows of their own, where nothing is promoted. See
[Change Feed](../book/src/architecture/change-feed.md).

Readers that resolve ownership by source also read co-owners:

- episode, source and snapshot retraction planning;
- identity retention (`has_surviving_reference`, `has_surviving_predicate`);
- the retraction shape gate;
- reasoner premise exclusion;
- description revision, which moves each owner's copy of a superseded
  description to that owner's episode.

Freeze turns a graph's co-owners back into ordinary rows before it writes the
pack, so the pack carries their ownership. Their `claim_owners` rows are deleted
only with the graph's `facts` rows, so a freeze that fails in between does not
change the served log.

## What changes, and what does not

Current state, valid-time reads and retraction outcomes are unchanged.
`co_owners_match_the_former_layout_except_for_dropped_rows` runs one scenario
through both layouts and compares them after every step. The scenario covers
re-sent values, a snapshot co-owner, a revised description and owners
retracting in turn. It compares:

- current statements;
- `valid_at` reads at every earlier step;
- the validity intervals of every value in entity history.

Entity history loses only the rows that no longer exist: a co-owner's own
assertion and the record of its closing. Those are kept in `claim_owners`
(`tx`, `valid_from`, `valid_to`, `retracted_tx`).

Known limits:

- Only `episode:` sources become co-owners. Snapshot producers already use
  one stable source. Reasoner, OWL and mapping sources keep their rows, so
  their own source-scoped readers did not change.
- Routed graph moves (`routed_reverse`) and copies that select `facts` rows
  directly (export, forks, `mini-quipu`) carry only the row owner of a
  co-owned value.
- Provenance listings that read `facts` by transaction source list a
  co-owner's assertion only once it has been promoted.

## Existing duplicates: proposed compaction (not run)

`scripts/claim-owners/compaction.sql` moves existing duplicate current claims
into `claim_owners`. These are rows that an earlier current row already
covers and that were written by an `episode:` source. The result is the
layout the write path now produces.
`the_proposed_compaction_reaches_the_new_layout` applies it to a store written
in the former layout. It checks that the store then reads exactly like one
written in the new layout, and that a second run finds nothing to move.

It also removes rows from transactions the change feed has already served. A
follower that is sent such a transaction again stops with a digest mismatch, so
plan a new start for the store's followers.

**Running it on a deployed store needs a separate go-ahead.** Procedure:

1. Back up the store.
2. Dry run (read-only): run only the first `SELECT COUNT(*)` statement.
3. Apply: stop the writer, then run the whole file in one transaction.

The validity comparison in the script compares timestamp strings
(`p.valid_from <= f.valid_from`). That is exact only when both stamps use the
uniform UTC `Z` spelling the episode path writes. The script does not filter
for that spelling: for other spellings (offsets, fractional seconds) string
order need not match time order, so a row may move or stay incorrectly.

The script's selection also differs from the write path. The script moves a
row when **any** earlier current row covers it (`EXISTS ... p.tx < f.tx`). The
write path compares only against the **oldest** current row
(`ORDER BY tx LIMIT 1` in `src/store/claim_owners.rs`). When the oldest row
starts later than the new one but another earlier row covers it, the script
moves a row that the write path would have kept in `facts`.

For example, take three open assertions of the same value in the same
graph. In transaction order their start dates are January 3, January 1
and January 2 of the same year. The script can compact the third assertion
against the second. The writer checks the first and keeps the third as a
separate fact.

Before approval, verify uniform UTC formatting and precision for both sides
of every comparison. Check mixed-order cases on a copy and rehearse the
reverse conversion below.

Rollback of the code change is a revert of its merge. After a revert, a
co-owner is invisible to the reverted code, so it behaves as the former
releases did for producers whose re-assertion was skipped.

To materialize live and retracted owners for the old reader, stop the
writer and run both statements in one transaction before reverting. This
conversion discards lapsed owners and skips conflicting inserts. Inspect
conflicts before clearing the table. Use the backup for exact restoration
to the pre-compaction state.

```sql
-- Lapsed co-owners (open, but no earlier current row) are dropped, not revived.
INSERT OR IGNORE INTO facts(e,a,v,g,tx,valid_from,valid_to,op,retracted_tx)
  SELECT c.e, c.a, c.v, c.g, c.tx, c.valid_from, c.valid_to, 1, c.retracted_tx
  FROM claim_owners c
  WHERE c.retracted_tx IS NOT NULL OR EXISTS (SELECT 1 FROM facts p
    WHERE p.g = c.g AND p.e = c.e AND p.a = c.a AND p.v = c.v
      AND p.op = 1 AND p.valid_to IS NULL AND p.tx < c.tx);
DELETE FROM claim_owners;
```

## Measurements

See [Re-sent unchanged values](episode-phase-metrics.md#re-sent-unchanged-values).
