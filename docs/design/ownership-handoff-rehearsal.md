# Retained-writer rehearsal for two native hosts

Use this procedure to review the **Complete host handoff (A to B)** row in
[delivery evidence](multi-file-delivery-evidence.md). It covers part of
[P5](ownership-handoff-plan.md#discriminating-validation-matrix). Destination-bound
retirement and activation (P2 and P3) and separate runtime approval are
prerequisites for the physical run. Until then record that run as **unperformed**.
This procedure grants no authority for cutover, live stores or policy changes.

## Separate the claims

| Experiment | Decisive observation | Limit |
| --- | --- | --- |
| Copy without retirement | A still commits. If B can also take ownership, retain the counterexample. If B refuses adoption and writes, only the copy guard passed. | A has never been retired. |
| Local relocation, where available | A retained handle and a reopened writer both refuse after the barrier. A fresh destination accepts the sealed cut and advances it. | Both paths share one host. |
| Native handoff | The original A refuses after durable retirement and exactly one independently placed B commits under fresh authority. | Requires two real hosts and independent evidence below. |

A reversed pilot owner retiring to legacy ROOT has no remote successor. Record
that separately even when the entire WAL graph set was reversed together.

Run the offline baseline under the HOME guard on a supported native platform
in separate clean trees for each source revision.

```sh
just test --locked --offline --no-default-features --lib ownership_ -- --test-threads=1
```

Check executed names and counts. Zero matches, skips and a missing guard
verdict are gaps. Compare the same retained-writer probe on both revisions.
Preserve both the promotion result and the subsequent A write result even
when promotion fails. Check separately for local relocation, contention and
process interruption tests. Model crashes and injected witness observations
exercise ordering only.

## Independent physical run sheet

Use disposable native stores, independent disks and distinct actual host
identities. Keep an observer outside both stores. Record a run ID, exact source,
binary and profile, native identity checks, protected paths and HOME guard
results privately on each host. Reject shared paths, cloned host identities and
edited bindings. Use acknowledged barriers numbered by the observer so order
does not depend on clocks. Give each attempted fact a unique tag.

1. **Hold A.** Record lineage, generation, epoch, binding bytes and journal head.
   Keep the original process and connection open. Commit a tagged fact through
   it, confirm it from another reader, then park the writer between transactions.
   Record process and connection continuity across all subsequent barriers.
2. **Challenge a copy.** Export a consistent snapshot to an independent B path.
   Verify the same lineage and fact. Try a write before adoption, explicit
   adoption without retirement proof, then a write. Record each outcome. Release
   the held A connection for a real commit without changing the original files,
   binding or authority externally. Confirm the new fact on reopen and check
   both histories. If both writers succeeded, stop and quarantine this pair.
3. **Start fresh for transfer.** Repeat step 1 on a new pair. Race an in-flight
   A commit against retirement. Require either inclusion in the final cut or
   refusal with no effect. Record durable retirement read-back before releasing
   the destination receipt. Keep the original A binding intact. Verify the
   independent B artifact against the final cut, including the pre-barrier
   fact. An earlier snapshot alone cannot qualify.
4. **Activate once.** Challenge the same operation from a competing placement.
   Require the nominated B alone to activate with a fresh epoch and successor
   generation. Commit a tagged B fact and read it back. Only then release the
   original A handle for a tagged write. Capture the commit error and rollback.
   Check an unrelated writable store succeeds under the same conditions.
5. **Reopen independently.** Repeat the A write attempt after restart with fresh
   startup checks. Compare transaction heads, facts and emitted log entries
   before and after each refusal. Both A tags attempted after retirement must
   be absent, A must remain at the sealed cut, and B must contain exactly its
   expected extension. Verify B can commit again after fresh admission. A busy
   lock, dead process or missing transport response cannot establish fencing.

## Fault runs and evidence

Repeat on fresh lineages, changing one condition per run. Retain the last
acknowledged barrier and the first durable state read after each process kill.
Keep the original A writer alive when killing a separate coordinator. A run
that kills A itself tests restart only.

| Interruption or challenge | Required observation |
| --- | --- |
| Before durable retirement | No B admission. Only a confirmed still-active A may resume. |
| After retirement before receipt, then after receipt before activation | A remains fenced across reopen. B cannot write pending admission. Exact recovery uses the same operation and cut or stays closed. |
| After activation before acknowledgement | A remains fenced. Retrying cannot mint a second generation or duplicate the B commit. |
| Replay a consumed proof at another path, change destination or present a stale head | No new admission or data effects. Compare with the exact current proof on its intended path. |
| Restore old A data and sidecar with current journal, then separately test stale journal against current witness | Fresh startup refuses each stale placement. Without independently current authority, leave recovery unverified. |

Retain one private row per observation with run, barrier, host, handle, operation,
proof identity, cut, journal head, epoch, tag, result, independent read-back and
artifact reference. Preserve refusal reasons and positive controls together.
For each source counterfactual in the plan record the actual failing assertion
or mark it unrun. Missing observations leave the claim open. Publish only
redacted outcomes by experiment.

On ambiguity stop both fixture writers and preserve data, sidecars, journals
and witness evidence. Never delete retirement records to restart A. Returning
ownership requires another admitted handoff with a new generation and epoch.
The follower, compatibility, signing and rollout gates in the plan remain separate.
