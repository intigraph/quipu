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

### G1 Key custody (decision needed)

A changeset is signed today with an Ed25519 key the caller holds. A browser
has two places to hold one:

- **A (REC): passkey (WebAuthn) per decision.** Quipu already verifies
  WebAuthn assertions for verdicts (`verdict_schemes::webauthn`: pinned
  credential key, RP ID and origin, user presence and user verification,
  signature counter). The challenge would be derived from the changeset's
  canonical signing message, so one user-verified tap signs one decision.
  It works offline: the platform authenticator needs no network. It needs a
  WebAuthn signature scheme on changeset admission, beside Ed25519. That is
  a change to the authority model, so it needs dearing or sattler.
- **B: a non-extractable WebCrypto Ed25519 key in browser storage**,
  registered once through owner enrollment. Admission is unchanged, but the
  key lives with the browser profile and a tap proves no user presence.
- Not acceptable: a server-held key, or reusing a crew bearer. Either would
  make the decision the server's, not the decider's.

Either way the key is registered in the existing signing registry and the
grant is issued by the home owner; no new trust root. Real issuance stays
behind the s24.4 trust-anchor gate (aegis-u5fv).

### G2 Offline storage

- The app shell and wasm engine are cached by a service worker, so the page
  opens with no network.
- The decision graph snapshot, its base journal and the pending proposals
  persist in IndexedDB (or OPFS). Proposals are stored as their exact signed
  wire bytes, so a reload never re-signs or changes an operation.
- Private key material is never written to that storage (G1-A keeps it in
  the authenticator; G1-B keeps it non-extractable).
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
tap under G1-A). There is no silent last-writer-wins, and no signed conflict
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
2. quipu#1617 (2ndq.13) landed; decision on G1.
3. Home projection of one decider's open Asks into the decision graph, and a
   grant for it (owner-issued, after u5fv).
4. wasm bindings (G5) and offline storage (G2), with fixture tests using FAKE
   keys.
5. Admitted transport (G4), then the board writer reading admitted choices.
6. Acceptance: Stiwi decides one real Ask with the network off, reconnects,
   and sees the choice recorded on the seed, with a receipt.

## Open decisions

- G1: passkey per decision (REC) or a stored browser key.
- Projection owner: brief.svc or a chaski reaction writes the decision graph.
- Whether "Later" is a recorded choice or a local-only defer.
