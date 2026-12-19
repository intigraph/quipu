# Decisions on an in-browser mini Quipu (design)

Status: DESIGN ONLY (aegis-x6g2). No build until brief.svc phase 1
(aegis-i5c7, the server-side `/choice` writer) is accepted. Phase 1 stays as
it is; this document does not change it.

Directive (Stiwi, 2026-12-12, `om-20261212T002901Z-cdc72d8f67364846`): "I want
it to use a mini Quipu embedded in the browser, and for me to be able to make
my decisions offline and merged back. It's okay if that's not our phase one,
but that's where eventually I want to take this."

## Where it sits

| Layer | Item | State |
|---|---|---|
| One merge core for share, fork and pendant merges | aegis-karb | closed |
| Per-agent minis and same-host merge-back | aegis-2ndq (M1-M5, .1-.11, .14) | mostly closed; .12 pilot open |
| Remote merge-back: signed changeset export, scrubbed carriage, one exact named graph per grant | aegis-2ndq.13 (quipu#1617) | source in review |
| Configurable base row budget | aegis-2ndq.6.1 | in flight |
| **First non-agent mini consumer: Today decisions in the browser** | **aegis-x6g2** | this design |
| Remote Mac minis, sync mode, merge preview | aegis-y84 | epic |

The State column records the design date. Rechecked against main on
2026-12-19: the remote merge-back source has landed (quipu#1617), and so has
the configurable mini fork base row budget (quipu#1531).

Two different row limits apply, and only one of them is configurable:

- **Mini fork base row budget.** A mini's `base_row_budget` limits the rows
  it reads when it forks a member and when it prepares a proposal. It
  defaults to 10,000. The mini configuration file or `--base-row-budget` can
  change it (`src/store/mini_fork_base.rs`, `src/cli_mini_native.rs`).
- **Master admission cap.** `client_changeset::master::admit` refuses a base,
  current or merged graph over 10,000 rows (`MAX_ROWS` in
  `src/client_changeset/master.rs`). Nothing configures it.

Raising a mini's budget above 10,000 does not raise the master cap. Such a
mini can prepare a proposal that home then refuses.

x6g2 is the 2ndq.13 path with a person and a browser in place of an agent and
a host. It adds no merge semantics: the browser proposes, home admits through
`client_changeset::master::admit`, and the same write gate, SHACL check,
receipt and operation-id idempotency apply as for any mini.

## Shape

1. **Scope: one small decision graph per decider.** The browser does not
   fork the aegis project graph; that graph is far over the 10,000-row
   admission cap. Home projects the open Asks for one decider into one named
   graph (for example `urn:aegis:today:<decider>`): each Ask's id, revision,
   title and options as reference rows, plus an empty choice slot. That one
   graph is what the grant names (2ndq.13 D1 = A), with an explicit predicate
   allowlist covering only the choice predicates. A `sh:maxCount 1` shape on
   the choice predicate makes the slot single-valued, which is what turns two
   different choices into a merge conflict instead of two values.
2. **Fork.** On load (online), brief.svc fetches the home member journal of
   that graph at a cut and a verified snapshot of it (the explorer already
   exports and restores verified snapshots). The browser keeps both locally.
3. **Decide offline.** Each tap writes one choice into the local copy and
   prepares ONE signed `quipu-changeset-v1` proposal for that choice: its own
   operation id, bound to the Ask's revision. One decision per changeset, so
   a conflict on one Ask never holds the others.
4. **Merge back.** Online again, the browser submits pending proposals in
   order. Home admits each one under the grant and returns a
   `ChangesetReceipt`; the UI marks a choice "recorded" only on a verified
   receipt. A lost response is retried with the same bytes and gets the
   original receipt.
5. **Apply to the board.** An admitted choice is data in the decision graph,
   not yet a seed comment. The existing phase-1 writer semantics turn it into
   the `DECISION (...)` comment and `decided:<decider>` label on the seed,
   reading the admitted choice and its receipt. The seed write keeps phase 1's
   revision check (stale revision refuses).

## Reused from 2ndq.13

- Signed changeset export over a frozen base journal, with the base checked
  against the fork's recorded lineage, cut, shapes and digest.
- Carried writer declarations with `host` and `session` scrubbed and the
  manifest stating so; home refuses unscrubbed carriage.
- A grant for ONE exact named graph, matched by equality.
- Admission's replay, changed-payload and zero-write refusal guarantees.

## Browser-specific gaps

### G1 Key custody (ruled: A)

Sattler ruled A (recorded on aegis-x6g2 and #1618): a passkey (WebAuthn)
per decision, through the verifier aegis-kzt0ql.9.2 already planned and
built. No second WebAuthn verifier is written for this.

- **Verifier reused.** `src/verdict_schemes` (aegis-kzt0ql.9.2, quipu#343)
  verifies a WebAuthn assertion over `authenticatorData ||
  SHA256(clientDataJSON)`. Quipu derives the challenge from the signed
  message and never takes it from the caller. It checks the origin, the RP
  ID hash, user presence and user verification, and a non-regressing
  counter. A registration declares its scheme, and a signature verifies only
  against a registration that declares the scheme it names. The schemes are
  off by default (`[quipu.governance] hardware_verdict_schemes`).
- **Prerequisite S1 (aegis-kzt0ql.9.1, quipu#344, implemented).** Signatures
  verify against the registry as of the instant the store recorded them, so
  a lost or rotated phone does not invalidate decisions already admitted.
- **Prerequisite S3 (aegis-kzt0ql.9.4, `src/governance/trust_root.rs`,
  implemented).** Only an enrolled human-tier key may amend a human-tier
  `VerifierRegistration`, so an agent cannot register its own key as the
  decider's passkey. The first key is enrolled by the decider at the console
  (`quipu trust-root bootstrap`, runbook `trust-root-ceremony.md`); a second
  device is an amendment signed by the first. At 2026-12-12T01:5xZ the served
  store's default scope showed no `aegis:TrustRootBootstrap` record and no
  `trustTier "human"` registration, so the ceremony appears not to have run.
  That is a decider ceremony, not crew work.
- **What x6g2 adds.** Admission accepts the WebAuthn scheme for a changeset,
  beside Ed25519. The WebAuthn challenge is derived from the changeset's
  canonical signing message (which binds `body_sha256`), and the passkey
  must be a human-tier registration. The same verification point S3 names
  for hardware schemes is reused. Turning it on stays the operator decision
  that `hardware_verdict_schemes` already is.
- **Offline.** The platform authenticator needs no network: one
  user-verified tap signs one decision while offline, and the exact signed
  bytes wait in storage (G2).
- **Rejected:** B, a WebCrypto key in browser storage (no proof of presence,
  and the key lives with the browser profile). Also rejected: a server-held
  key or a reused crew bearer, either of which would make the decision the
  server's.

No new trust root and no key minting: the decider enrols their own passkey
through S3, and the grant is issued by the home owner. Real issuance stays
behind the s24.4 trust-anchor gate (aegis-u5fv).

### G2 Offline storage

- The app shell and wasm engine are cached by a service worker, so the page
  opens with no network.
- The decision graph snapshot, its base journal and the pending proposals
  persist in IndexedDB (or OPFS). Proposals are stored as their exact signed
  wire bytes, so a reload never re-signs or changes an operation.
- Private key material is never written to that storage: the passkey stays
  in the platform authenticator (G1).
- Size is small by construction: one decider's open Asks (dozens of rows).
- Clearing site data loses unsent decisions; the UI must show the pending
  count and warn before that is possible.

### G3 Merge conflicts on a decision

| Case at merge time | Result | UI |
|---|---|---|
| Ask unchanged, no other choice | admitted, receipt | "Recorded" |
| Same proposal resent (lost reply) | original receipt | "Recorded" |
| Ask got a new revision (options edited) | refused: the choice binds the old revision | "This Ask changed; decide again" |
| Ask already decided elsewhere (phone, phase-1 writer) | three-way conflict on the single-valued choice slot; nothing written | show both choices; keep or drop mine |
| Ask closed or withdrawn | refused: the reference row is gone | "No longer open" |

Re-deciding uses the existing `rebase`: catch up to the current graph,
prepare a new operation with a fresh id and nonce, and sign again (a new
passkey tap, G1). There is no silent last-writer-wins, and no signed conflict
resolution: resolver-signed decisions are still unsupported in admission.

### G4 Transport

Admission is a library with no route. Submitting needs a separately admitted
endpoint (a brief.svc relay or a Quipu route) that calls the same reserved
admission path and returns its receipt. That is a runtime admission of its
own, not part of this design.

### G5 Engine surface

The client changeset library (overlay, prepare, preview, rebase) already
builds for wasm with the same serializer as native. The 2ndq.13 mini export
is native-only, because the browser keeps a snapshot and an overlay rather
than a mini file. The wasm explorer needs bindings for: open an overlay over
the fetched journal, apply a choice, prepare the signing message, attach the
signature, and read a receipt.

## Order

1. Phase 1 (i5c7) accepted.
2. quipu#1617 (2ndq.13) landed. The decider's passkey enrolled through the
   S3 ceremony (G1); `hardware_verdict_schemes` turned on by the operator.
3. Home projection of one decider's open Asks into the decision graph, and a
   grant for it (owner-issued, after u5fv).
4. WebAuthn scheme on changeset admission (G1, reusing kzt0ql.9.2), wasm
   bindings (G5) and offline storage (G2), with fixture tests using FAKE keys
   and the spec's test vectors.
5. Admitted transport (G4), then the board writer reading admitted choices.
6. Acceptance: Stiwi decides one real Ask with the network off, reconnects,
   and sees the choice recorded on the seed, with a receipt.

## Open decisions

- Projection owner: brief.svc or a chaski reaction writes the decision graph.
- Whether "Later" is a recorded choice or a local-only defer.
