# EAVT Fact Log

> **Implementation status:** implemented. The schema below matches
> `INIT_SQL` in `src/schema.rs`, plus the `retracted_tx` column and `idx_geav`
> index that `src/store/migrate.rs` adds. (A 2026-07-23 status note listed
> `idx_eavt` among the shipped indexes; that index has since been removed.)

The core of Quipu is a bitemporal fact log stored in SQLite. Facts are not
deleted by ordinary writes; they are superseded. A retraction or a
functional-property supersede appends an `op = 0` row **and** closes the
asserted row in place: it sets that row's `valid_to` and `retracted_tx`
(`src/store/gate.rs`, `src/store/source_claims.rs`). The log is therefore
append-only in its rows' identity and assertion content, but the open
`valid_to` / `retracted_tx` columns of a current row are physically updated
when it ends. As-of-transaction reads use `retracted_tx` to see the row as it
stood before that close.

## Schema

```sql
CREATE TABLE facts (
    e         INTEGER NOT NULL,  -- entity (dictionary-encoded IRI)
    a         INTEGER NOT NULL,  -- attribute (dictionary-encoded IRI)
    v         BLOB    NOT NULL,  -- value (tagged encoding)
    g         INTEGER NOT NULL DEFAULT 0,  -- named graph (0 = default/root graph)
    tx        INTEGER NOT NULL REFERENCES transactions(id),  -- transaction ID
    valid_from TEXT   NOT NULL,  -- when fact became true
    valid_to   TEXT,             -- when fact stopped being true (NULL = current)
    op        INTEGER NOT NULL DEFAULT 1,  -- 1 = assert, 0 = retract, 2 = tombstone (overlay absence)
    PRIMARY KEY (e, a, v, tx)
);
-- added by migration on every store:
-- ALTER TABLE facts ADD COLUMN retracted_tx INTEGER;  -- tx that closed this row
```

This is the column order of `src/schema.rs`; `retracted_tx` is added by
`src/store/migrate.rs`.

The physical indexes on `facts` are `idx_aevt (a, e, v, valid_from)`,
`idx_vaet (v, a, e, valid_from)`, `idx_tx (tx)` and the graph-scoped
`idx_geav (g, e, a, v)`, plus the primary key's own index on
`(e, a, v, tx)`. There is no `idx_eavt`: it was dropped from new and existing
stores because every hot entity-first read also binds `g` and is served by
`idx_geav`, and the rare entity-only probe uses the primary-key index.
`idx_geav` supports named-graph reads (the `g` column; graph 0 is the default/root graph — writes target it
unless `transact_to_graph` names another). `op = 2` (tombstone) marks a specific
`(e, a, v)` absent in an overlay's composed view, distinct from a retract.

### Term Dictionary

IRIs are stored once in the `terms` table and referenced by integer ID
everywhere else. This keeps the fact table compact and makes integer
comparisons fast.

```sql
CREATE TABLE terms (
    id  INTEGER PRIMARY KEY,
    iri TEXT NOT NULL UNIQUE
);
```

### Transactions

Every write is wrapped in a transaction with metadata:

```sql
CREATE TABLE transactions (
    id        INTEGER PRIMARY KEY,
    timestamp TEXT NOT NULL,
    actor     TEXT,     -- who made the change
    source    TEXT      -- provenance (episode, file, etc.)
);
```

`actor` and `source` are caller-declared or historical. Credential evidence is
kept apart from them: `transaction_auth` records the authenticated principal,
credential ID and authentication class for a transaction, and
`transaction_declarations` records the caller's structured declarations.

## Index Permutations

These are the logical Datomic-style access patterns. Each is served by one of
the physical indexes above, not necessarily by an index of the same name:

| Access pattern | Use Case |
|-------|----------|
| EAVT  | "What are all facts about entity X?" |
| AEVT  | "What entities have attribute Y?" |
| VAET  | "What entities reference value Z?" (reverse lookup) |
| TX    | "What changed in transaction T?" |

## Bitemporal Model

Every fact has two time axes:

- **Transaction time** (`tx`): when the fact was recorded in the system
- **Valid time** (`valid_from`, `valid_to`): when the fact was true in the world

For current ROOT assertions use `WHERE g = 0 AND op = 1 AND valid_to IS NULL`.
To ask what transaction `:cut` knew about valid time `:at`, use both bounds:

```sql
SELECT e, a, v FROM facts
WHERE g = 0 AND op = 1 AND tx <= :cut
  AND valid_from <= :at
  AND (valid_to IS NULL OR valid_to > :at OR retracted_tx > :cut);
```

The last condition ignores a close recorded after the cut. An explicit
finite end with no closing transaction still applies. In the
[CPU example](../concepts/temporal-model.md#the-eavt-fact-log), a query
about April 4 sees 4 cores at transaction 1 and 8 at transaction 3.

## Value Encoding

Values are stored as tagged BLOBs with a single-byte type discriminant:

| Tag | Type | Encoding |
|-----|------|----------|
| 0   | Ref  | i64 term ID (little-endian) |
| 1   | Str  | UTF-8 bytes |
| 2   | Int  | i64 (little-endian) |
| 3   | Float | f64 (little-endian) |
| 4   | Bool | single byte (0/1) |
| 5   | Bytes | raw bytes |
| 6   | Lang | language tag + lexical form (`Value::Lang { lexical, lang }`) |
| 7   | Typed | datatype IRI + lexical form (`Value::Typed { lexical, datatype }`) |

This preserves type fidelity across round-trips without external schema lookups.
