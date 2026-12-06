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

## Carried-shape integrity

`quipu mini plan` and `quipu mini merge` compare the mini's current active
shapes with the revision pinned at materialization. Edited, added or removed
shapes refuse with `shape-pin-drift` before a home transaction or receipt is
written. The check reads the live registry in the same snapshot as planning;
shape rows beyond the latest data transaction cannot hide from admission.
Preserve a changed mini for inspection and create a fresh fork from home.

Run both process-level integrity controls with:

```sh
just test --locked --no-default-features --features shacl --test cli_mini merge_refuses_changed
```

## Private main-store HTTP conformance

The process-level conformance test materializes two disposable minis through
`quipu mini materialize` and serves each as a server's main database with
`read_auth = "bearer"` and distinct synthetic bearers. It checks `/knot`,
`/knot/status`, `/validate`, transaction-pinned `/query`, and `/watermark`;
anonymous requests and the other store's bearer receive 401, while `/health`
and `/version` remain public.

A retained `X-Quipu-Write-Id` is a no-replay fence: a repeated write returns
400 without advancing the watermark. Recover a lost answer using
[`/knot/status`](../reference/rest-api.md#completion-evidence-after-a-lost-response) with the original
request and write ID. The test also verifies that a pinned read stays unchanged
after a later write while the current read and watermark advance.

Run the focused test with:

```sh
just test --locked --test cli_mini --no-default-features --features shacl,onnx,server materialized_mini_main_supports_private_orchestrator_surface
```
