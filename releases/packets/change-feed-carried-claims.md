# Upgrade a source whose followers may have lost values

Packet for the record `change-feed-carried-claims`. It applies only if pull
request #2042 is part of the release. It is a runbook, not an authorization.
Tested on Linux x86-64 with invented stores, with the 0.19.27 release and a
development build of #2042. The other platforms were not tested.

## Check

You need this if both are true:

- You read from a follower or a relay, or your own program reads the change feed.
- More than one source can state the same fact in your store.

For your own program, feed it this record. It must accept the unknown field
`carried`, apply records in the order of `sequence`, and end with the value
present:

```json
{"tx": 6, "sequence": 0, "op": "retract", "graph": "urn:graph:board", "entity": "urn:x:b", "attribute": "urn:x:p"}
{"tx": 6, "sequence": 1, "op": "assert", "graph": "urn:graph:board", "entity": "urn:x:b", "attribute": "urn:x:p", "value": "v", "carried": true}
```

## Correct

1. Change your own feed readers first, so that they accept `carried`. Followers
   and relays of earlier releases already do.
2. Upgrade the source. Upgrading only a follower changes nothing.
3. On the source, list the transactions that earlier versions sent incompletely:

   ```sh
   quipu changes --from 0 --limit 10000 --db source.db \
     | jq -r '.records[] | select(.carried) | "\(.tx) \(.graph) \(.entity) \(.attribute)"'
   ```

   Repeat with `--from` set to `next_tx` from the output, until a page has no
   records. An earlier version always lists nothing, so this check works only on
   the upgraded source.
4. If a follower passed one of these transactions before the upgrade, stop it and
   set its database aside, with the files beside it that start with the same
   name. Start it with an empty database. Do this for the children of a relay
   too, after the relay itself.
5. Ask the source and the new follower for the listed facts. Both must have them.

## Roll back

1. If the source store has `cas` write grants, also revoked ones, replace them
   first. Otherwise 0.19.27 refuses all scoped writers with 403.
   [Going back](../other-breaking-changes-0.20.0.md#going-back) has the
   commands, and more settings that 0.19.27 does not accept.
2. Start the earlier release on the same source database. The facts are stored in
   the same form in both versions.
3. Followers keep what they have. But the next time one of several sources takes
   a fact back, they lose it again, and so does every follower that starts from
   transaction 0. Read such facts from the source until you upgrade again.
