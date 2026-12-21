# Per-agent Seeds DB on a mini-Quipu

One-page design, `aegis-ya9`, 2026-11-28. Proposed integration only: no new
live store, board switch, credential, signer, route or deployment is authorized.
The [pinned inventory](mini-quipu-main-inventory.md) distinguishes existing
native primitives from the missing client adapters. The generic lifecycle and
refusals remain those of [mini-Quipu](mini-quipu.md); Quipu learns no Seeds rules.

**Topology and scope.** Home remains the authoritative board and scheduler.
One agent gets one private, single-writer mini file with fresh store identity
and epoch. Fork the complete explicitly declared board graph set from one
physical home owner at one strict cut, plus read-only validation/reference
graphs. IRIs remain unchanged; term IDs and transaction numbers are local.
This is an isolated proposal branch, not the routed Seeds owner file of
`aegis-n0wc.5`, a replica attachment, or another live writer for home graphs.
The first implementation/acceptance uses disposable files on one host; remote
admission is a subsequent dependency on the existing signed-client path.

**Local work.** Seeds explicitly selects this mini and displays its identity,
base cut and “local proposal” status in machine-readable output. Read and edit
items/comments/dependencies in declared writable graphs through a
membership-checked `MiniQuipu` backend adapter. Preserve pinned home shapes;
do not invoke the ordinary writable constructor's shape replacement or open
an unrestricted fallback store. Credentials, private signer keys, live replay
ledgers and derived facts are outside the merge set. Local claims, close
operations and CAS succeed only locally: they reserve no home work and trigger
no home notifications, scheduling, signed decision, credential or external
side effect. New item identities remain proposals until home admission; an
existing home identity collision must conflict/refuse, never rename silently.

**Return to home.** Freeze/select a mini head and present base/ours/theirs
through the existing fork/merge core. Home checks current authority, graph-set
owner/catalog generation, base digest and epoch, then current shapes/policy.
Default atomic mode either admits the full proposal or holds it; no timestamp
wins by itself. Competing single-valued assignee/status edits require an
explicit decision. Partial modes are an explicit later choice, with held rows
reported and kept locally. Reuse merge IDs, original receipt read-back and
later-head digest/remainder rules; an unknown response is reconciled before
resending. Advance UI acknowledgement only after a verified home receipt.
Retire by fencing local writes, closing the home fork entry and verifying
receipts; retained home history must not depend on the mini file.

**Provenance and privacy.** Home authenticates the applier afresh. Local writer
and persisted declarations are carried evidence, never imported authority;
missing historical fields remain unknown. Keep per-fact origins and the
receive/decide lineage. Reuse P5/P6 carriage and structural destination scrub:
non-internal artifacts omit host/session and declare the omission, and the
receiver refuses unsanitized carriage. Do not infer that this scrubs arbitrary
free text. Remote changesets must use the existing signing registry and
`s24.4` admission; neither a copied client credential nor this design grants
home authority or a new trust root.

**Delivery and proof.** The owner-bound CLI adapter can reuse M6. PR #1389
merged the fix that scopes merge decisions to each writable member, as the
[pinned inventory](mini-quipu-main-inventory.md) records. The
[generic walkthrough](../examples/mini-quipu.md) runs the same lifecycle with
original and renamed graph IRIs using native APIs.

Seeds still needs a separate two-agent acceptance test through its explicit
mini backend. Exercise disjoint changes, competing claims, an atomic conflict
with zero home writes, deliberate resolution, forged carriage, lost reply/retry,
subsequent head/remainder, reference/nonmember writes, pin drift and retirement.
Repeat the Seeds test with renamed graph IRIs. Source acceptance needs both
correct merge receipts and an unchanged authoritative scheduler before merge.
Live rollout needs its own owner, admission, rollback and timing proof. The
existing routed-store pilot and remote trust-anchor work keep their own gates.

Live-board rulings (what stays at home, fork scope, merge cadence, reader
visibility, rollback): [Per-agent Seeds minis on a live board](per-agent-seeds-mini-live.md).
