# Verify a pilot backup pair before offline reverse

Use this check on two closed, standalone SQLite backup copies before
[reverse reconciliation](per-graph-ingest-pilot.md). Keep the original fence.
The check neither opens live stores nor authorizes a reverse or a lift.

## Required evidence

Obtain the SHA-256 of the exact evidence file from an independent trusted
review of the coordinated freeze. Each participant's capture record must
come from the same writer pause, including **both** file hashes taken while
writes were stopped. Check the legacy and authoritative owner identities,
epochs, graph, catalog revision and route generation against the reviewed
current catalog. Resolve relative catalog paths from the server working
directory.

The following JSON illustrates the verifier's version 1 input contract.
Replace placeholders with the original capture evidence. Each SHA-256 is
64 lowercase hex characters over the complete standalone database file.

```json
{
  "version": 1,
  "legacy": {
    "graph": "urn:example:pilot", "freeze_tx": "shared-barrier-id",
    "catalog_revision": 7, "generation": 2, "head_tx": 81,
    "store_id": "legacy-store", "log_epoch": "legacy-epoch",
    "sha256": "<legacy file hash>"
  },
  "owner": {
    "graph": "urn:example:pilot", "freeze_tx": "shared-barrier-id",
    "catalog_revision": 7, "generation": 2, "head_tx": 4,
    "store_id": "owner-store", "log_epoch": "owner-epoch",
    "sha256": "<owner file hash>"
  }
}
```

`freeze_tx` identifies the coordinated freeze in both capture records.
`head_tx` is the positive local maximum transaction ID at that barrier.
Quipu transaction IDs are store-local. Neither equal IDs nor a fence row
prove simultaneous capture. These records are external evidence. The tool
cannot authenticate their origin or reconstruct a missing barrier from
old files. Without trusted capture records, stop. Never generate replacement
pins from the copies being checked.

## Run from the repository root

```sh
python3 scripts/verify-pilot-freeze.py --graph urn:example:pilot \
  --legacy copies/legacy.db --owner copies/owner.db \
  --evidence reviewed.json --evidence-sha256 "$REVIEWED_SHA256"
```

Keep copies isolated from writers. SQLite immutable reads ignore journals,
so the tool refuses WAL, shared-memory and journal sidecars. Preserve them
and obtain clean backups if present. Do not delete them to pass this check.

Exit 0 and JSON `PASS` confirm matching markers, store identities and epochs,
the legacy fence and committed owner graph, and unchanged local heads and
file bytes relative to the reviewed capture. The byte comparison also
detects changes outside the transaction log. It cannot speak to subsequent
writes on live stores. Retain the report with the reviewed evidence.
A nonzero exit, `FAIL` or missing report stops rehearsal. Digests appear
as available. Graph parity after reconciliation needs a separate check.

Run the offline fixtures with `python3 scripts/test-verify-pilot-freeze.py`.
