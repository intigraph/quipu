# Restore a store with enforced ownership in 0.20.0

Packet for the record `enforced-restore-explicit-recovery`. It is a runbook, not
an authorization. Tested on Linux x86-64 with invented stores, with the 0.19.27
release and a development build of 0.20.0. macOS was not tested.

**Windows:** these steps cannot succeed there. Ownership needs a stable host
identity, which Quipu reads only on Linux and macOS. On Windows, step 3 stops
with `disk ownership requires a supported stable host identity`, with or without
the option. 0.19.27 has the same limit. Run the steps and the restored store on
Linux or macOS. This comes from the code; it was not tried on Windows.

In the commands, `snapshot.db` is a consistent copy of the store, such as one
made with `sqlite3 store.db ".backup snapshot.db"`.

## Check

```sh
sqlite3 "file:snapshot.db?mode=ro" \
  "SELECT count(*) FROM sqlite_master WHERE name = 'ownership_enforcement'"
```

- `0`: not affected. `quipu store restore` works as before.
- `1`: affected. 0.20.0 refuses this snapshot unless you follow the steps below.
- An error: unknown. Do not continue with this file.

A store is enforced after any of these commands:

- `quipu store adopt`
- `quipu store restore`
- `quipu restore`, which restores a full pack
- `quipu db respace`, for the new file that it writes

So a store can be affected even if nobody ever ran `adopt`. `quipu restore` and
`quipu db respace` themselves still work as before. What 0.20.0 refuses is a
later `quipu store restore` of a copy of their result.

## Correct

1. Find the store that the snapshot came from, and every store restored from it
   or moved from it since. If one of them is healthy, keep using it and stop here.
2. Stop all of them, and make sure that no service manager starts them again.
   Quipu cannot check this for you.
3. Restore to a path that does not exist yet:

   ```sh
   quipu store restore --independent-recovery snapshot.db --db restored.db
   ```

   Exit status 0 and `"exclusive":false` in the output are the expected result.
   The warning on standard error is expected too.
4. Check the result. It must print `{"ownership":"ENFORCED"}`:

   ```sh
   quipu store status --db restored.db
   ```

5. If you use scoped write grants, store each of them again. A restore gives every
   graph a new `generation`, so the server answers 403 `scoped writer denied` to
   the old grants. For each graph, read the new values:

   ```sh
   quipu graph writer-instance GRAPH_IRI --db restored.db
   ```

   Put the output into the grant file as `instance`, raise `revision`, check
   `valid_until`, and store the grant:

   ```sh
   quipu graph writer-grant grant.json --db restored.db
   ```

   The same `revision` as before is refused.
6. Start the server on `restored.db`.
7. Start every follower again with an empty database. `quipu follow` on an old
   follower stops with exit status 3 and `rebuild the follower`.

If you used `quipu store adopt` on a copied file, use step 3 instead. 0.20.0
refuses to adopt a copy with `cannot adopt an enforced copy or unverified
placement`.

Change scripts that run `store restore` without a person. Let them stop and
report the refusal. Do not let them try again with `--independent-recovery`.

## Roll back

1. If the restored store has `cas` write grants, also revoked ones, replace them
   first. Otherwise 0.19.27 refuses all scoped writers with 403.
   [Going back](../other-breaking-changes-0.20.0.md#going-back) has the
   commands, and more settings that 0.19.27 does not accept.
2. Stop the server and install the earlier release.
3. Remove `--independent-recovery` from your commands. 0.19.27 does not know the
   option and exits with status 2.
4. Start the earlier release on the same database. 0.19.27 opened, read and
   wrote a store that the new version had restored.

The earlier release restores and adopts copies without a question again. Check
by hand that no other writer for the same store is running.

Rolling back does not undo a restore. If two copies were written to, stop both
and keep both databases with their `.ownership.json` files. Compare them before
you choose one. Writes that exist only in the other copy are lost unless you
carry them over.
