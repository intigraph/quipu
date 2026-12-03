# Mini transaction declarations

`quipu mini register` and `quipu mini materialize` create a private mini with
write-time declaration bindings. Each local transaction binds its canonical
declaration map, including the distinction between an absent declaration row
and an empty map. The binding commits or rolls back with the local write.

`quipu mini merge` verifies the complete declaration set before planning or
writing at home. Verification and carriage use the same SQLite read snapshot.
Successful merges keep the home applier's identity and carry the mini's original
declarations in the receipt.

Merge exits with code **43** and a typed JSON error when verification refuses:

| Error code | Meaning | Recovery |
| --- | --- | --- |
| `declaration-binding-mismatch` | Declarations differ from the recorded bindings, are malformed, or contain an extra row. | Preserve the mini for inspection and create a fresh fork. |
| `declaration-binding-missing` | A binding is absent, or the mini uses an older or unsupported binding format. | Create a fresh fork from home. |

A declaration refusal writes no home transaction or receipt. Old minis are
refused by default; opening them with a newer writer does not backfill historical
bindings. Preserve their proposed changes and reapply them through the ordinary
write path of a fresh mini before merging.

Bindings use SHA-256 over versioned canonical JSON in the existing transaction
records; the mini identity record names the binding version. They detect changes
to stored declarations relative to those records. They do not authenticate a
writer or protect against replacement of both declarations and bindings by
someone with unrestricted write access to the entire database. Continue to
protect mini files and use the normal home admission gates.
