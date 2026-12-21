# The Temporal Model

Every fact in Quipu has two time dimensions:

1. **Transaction time** — when the fact was recorded in the database
2. **Valid time** — when the fact was true in the real world

This is called a **bitemporal model**, and it means you can always answer:

- "What did we know at time T?" (transaction time)
- "What was true at time T?" (valid time)
- "What did we know at time T1 about what was true at T2?" (both)

## Why Bitemporality Matters

Say you record on April 1 that korimako has 4 CPU cores. `quipu knot` reads a
Turtle file by path (`knot -` would look for a file named `-`), so write each
version to a file first:

```bash
cat > cores-4.ttl <<'EOF'
@prefix hw: <http://example.org/homelab/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
hw:korimako hw:cpuCores "4"^^xsd:integer .
EOF
quipu knot cores-4.ttl --db homelab.db --timestamp 2026-04-01
```

On April 3 you upgrade to 8 cores and record the change:

```bash
quipu retract "http://example.org/homelab/korimako" \
  --predicate "http://example.org/homelab/cpuCores" \
  --db homelab.db --timestamp 2026-04-03

cat > cores-8.ttl <<'EOF'
@prefix hw: <http://example.org/homelab/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
hw:korimako hw:cpuCores "8"^^xsd:integer .
EOF
quipu knot cores-8.ttl --db homelab.db --timestamp 2026-04-03
```

Now you can time-travel:

```bash
# What's the current state?
quipu read "SELECT ?cores WHERE {
  <http://example.org/homelab/korimako> <http://example.org/homelab/cpuCores> ?cores
}" --db homelab.db
# → 8

# What was true on April 2?
quipu read "SELECT ?cores WHERE {
  <http://example.org/homelab/korimako> <http://example.org/homelab/cpuCores> ?cores
}" --db homelab.db --valid-at 2026-04-02
# → 4
```

These results assume a fresh `homelab.db` and that every write above
succeeded.

## The EAVT Fact Log

Under the hood, each write appends rows to the fact log (all of these are in
the ROOT graph, `g = 0`):

| E (entity) | A (attribute) | V (value) | T (tx) | valid_from | valid_to | op | retracted_tx |
|------------|---------------|-----------|--------|------------|----------|-----|-----|
| `hw:korimako` | `hw:cpuCores` | 4 | 1 | 2026-04-01 | 2026-04-03 | Assert | 2 |
| `hw:korimako` | `hw:cpuCores` | 4 | 2 | 2026-04-01 | *null* | Retract | *null* |
| `hw:korimako` | `hw:cpuCores` | 8 | 3 | 2026-04-03 | *null* | Assert | |

Nothing is deleted, but the rows are not all immutable. The retraction appends
its own `op = 0` row **and** updates the asserted row in place, setting its
`valid_to` and recording the closing transaction in `retracted_tx`. Here `quipu retract` copies the original
`valid_from` into its audit row and leaves that row's `valid_to` open. A read as of transaction 1 uses
`retracted_tx` to see that row as it stood before the close. Do not read an
audit row's `valid_to` as the time the database learned of the close; use
`retracted_tx` and the transaction's timestamp.

## Transaction Time vs Valid Time

| Dimension | What it tracks | Set by | Queryable via |
|-----------|---------------|--------|---------------|
| **Transaction time** | When the database learned about the fact | System (auto-incremented tx ID) | `--tx` flag, `tx` field on `POST /query` |
| **Valid time** | When the fact was true in reality | You (`--timestamp` flag) | `--valid-at` flag, `valid_at` parameter |

Transaction time is monotonic and system-controlled. Valid time is
user-supplied and can refer to the past or future.

## Querying Through Time

### Current state (default)

```sparql
SELECT ?host ?cores WHERE {
  ?host <http://example.org/homelab/cpuCores> ?cores .
}
```

Returns only currently-asserted facts (op=Assert, valid_to is null).

### Valid-time travel

```bash
quipu read "SELECT ?host ?cores WHERE {
  ?host <http://example.org/homelab/cpuCores> ?cores
}" --db homelab.db --valid-at 2026-04-02
```

Returns facts that were valid at the specified point in time.

### Transaction-time travel

```bash
quipu read "SELECT ?host ?cores WHERE {
  ?host <http://example.org/homelab/cpuCores> ?cores
}" --db homelab.db --tx 1
```

Returns assertions open at transaction 1, including the 4-core assertion
closed later. Add `--valid-at` to check a [valid-time window at that transaction](../architecture/eavt.md#bitemporal-model).

For a transaction pin with no later assertions or retractions in the read
snapshot, Quipu can scan a single named graph by predicate using the current
facts index. Older pins and explicit valid times use the temporal filters.
The first writable open of a regular store builds `idx_current_gaev`. Allow
extra startup time and disk space proportional to the current named-graph
facts. Read-only stores without this index keep the existing query plan.

### REST API

```bash
curl -s localhost:3030/query -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "query": "SELECT ?host ?cores WHERE { ?host <http://example.org/homelab/cpuCores> ?cores }",
    "valid_at": "2026-04-02"
  }'
```

## Contradiction Detection

`Store::detect_contradictions` reports, for one entity and attribute, pairs of
ROOT assertions with **different** values whose valid-time windows overlap. It
takes the entity and attribute term IDs (`i64`) and returns the overlapping
pairs:

```rust
let pairs = store.detect_contradictions(entity_id, attribute_id)?;
```

It is a query you run, not a write-time check: nothing prevents overlapping
assertions from being written, and other graphs are not examined.

## Design Principles

- **Never deleted**: Facts are superseded, not removed; a close updates only the
  closed row's `valid_to` and `retracted_tx`
- **Full audit trail**: Every change is a transaction with metadata
- **Time-travel by default**: Any query can add a temporal context
- **Contradiction-aware**: Overlapping valid-time windows can be found on request
