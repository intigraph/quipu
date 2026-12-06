# Explorer snapshots

`verifiedSnapshot()` returns a JS-owned `Uint8Array` after the normal receiving
and promotion checks. SQLite's serialization buffer is copied directly into JS
memory, avoiding another full database image in the limited wasm32 heap. The
returned bytes remain valid after the Explorer is freed.

Run the real-engine snapshot acceptance with a repository pack:

```sh
EXPLORER_SNAPSHOT_PACK=/path/to/repository.pendant.tar.gz just wasm verified-snapshot-test
```

It checks 50 consecutive snapshots and restores the retained bytes after freeing
the original Explorer. It also transfers the retained buffer to a new worker and
restores it in a fresh Wasm engine, checking both its digest and query result.
This covers a reload without relying on the producer's remaining heap space.
Rust panics are logged to the console before trapping;
allocation failures may still trap without invoking the panic hook.
