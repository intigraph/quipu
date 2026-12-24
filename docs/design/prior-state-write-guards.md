# Design: opt-in write guards over prior and proposed state

> **Implementation status (2026-12-24):** 🟦 **Decided, not built.** This
> document records a design decision and the fixtures that would prove it.
> It changes no runtime behaviour. The write gate described in
> [policy-edit-hooks.md](policy-edit-hooks.md) is unchanged until the backlog
> entry `Q-PRIOR-SELECT` lands.

## Status

- **Date:** 2026-12-24
- **Status:** Decision recorded; implementation backlogged.
- **Related:** [paper-principles.md](paper-principles.md) (GS1),
  [policy-edit-hooks.md](policy-edit-hooks.md) (the write gate and its
  backlog), [shape-versioning.md](shape-versioning.md) (as-of replay).

## 1. The gap, measured against current main

The action-boundary write gate chooses which policies apply by reading the
**post-state** `rdf:type` set of every touched entity.
`PolicyRegistry::evaluate_write` (`src/governance/guard.rs`) collects the
entity ids named by the transaction's datums, asserts and retracts alike, and
calls `entity_type_iris`. That reads only rows that are still asserted and
open (`op = 1 AND valid_to IS NULL`) in the entity's graph or ROOT, as the
open savepoint sees them. Only types in that set are looked up in the
registry.

Three kinds of write therefore leave a governed type and are never judged
by the policies attached to it:

1. **Deletion.** A transaction retracts every fact of an entity, including its
   `rdf:type`. The post-state type set is empty, so the gate runs no claim.
2. **Reclassification.** A transaction retracts `rdf:type ex:Contract` and
   asserts `rdf:type ex:Draft`. Only `ex:Draft` policies run. The
   `ex:Contract` policies never see the change that took the entity out of
   their scope.
3. **Type-only strip.** A transaction retracts only the `rdf:type`, leaving
   the rest of the record in place but ungoverned. A later write can then
   change the record freely.

Existing tests cover a retraction that breaks a claim while the type stays
in place (`retracting_a_required_fact_is_denied` in
`src/governance/guard_tests.rs`, `retraction_breaks_claim` in
`src/governance/guard_golden_tests.rs`). No test covers a retraction of the
selecting type itself. These were observed only in isolated fixtures.
Nobody has measured whether production graphs are exposed.

This is a hole in *selection*, not in *evaluation*. GS1 is still met for
every policy the gate selects. The gap is that a write can make the gate
select nothing.

## 2. Scope: what this is not

- **Not `Q-TRANSITION`.** `Q-TRANSITION` puts `boundary:"transition"`
  policies at workflow step transitions. It is keyed to a workflow run and
  its signed `TransitionEvent`, and it needs a workflow definition. This
  design stays on `boundary:"action"`. It applies to any write to any
  governed entity, with no workflow present. A class change is not a
  workflow step, and a workflow step need not change a class.
- **Not a replacement for post-state validation.** GS1 is kept unchanged
  (§3.2).
- **Not the workflow gate's pre-write capture.** `governance::workflow::capture`
  already snapshots run state before staging. This design reuses that
  *pattern* (capture before staging, compare after), not its data.

## 3. Decision

### 3.1 The rule

A policy may opt in to **prior-or-post selection**. For such a policy the
gate also selects every touched entity that **held the policy's target type
in the prior state and does not hold it in the post-state**. This is an
*exit* from the class. For each exit the gate evaluates the policy's
**exit claim** against the post-state, with `$target` bound to the entity.

- Opting in is per policy, through a new single-valued property
  `aegis:selectsOn` with values `"post"` (the default when the property is
  absent) and `"prior-or-post"`.
- The exit claim is a new property, `aegis:exitClaim`. It is a SPARQL ASK
  with the same `$target` convention and the same meaning (satisfied means
  compliant) as `aegis:claim`. It states what must be true *after* an entity
  has left the class: for example, that a correction record cites it, that a
  superseding entity exists, or that a decision authorises the removal.
- **An opted-in policy with no `exitClaim` treats every exit as
  unsatisfied.** The policy's effect then decides the outcome. `deny`
  refuses the exit. `require-approval` and `escalate` send it through the
  existing router (`src/governance/router.rs`), which is the path a
  legitimate correction takes when no correction record can be written in
  the same transaction. Advisory effects stay advisory and run no ASK, as
  they do today.
- Entry into a class (the type is present after, absent before) needs no
  new rule. Post-state selection already covers it.

### 3.2 Post-state validation is still mandatory

Prior-or-post selection **only adds evaluations**:

- Every policy whose target type is in an entity's post-state type set still
  runs its ordinary `claim` against the post-state, exactly as now. Opting in
  does not change that path.
- A satisfied exit claim never excuses an unsatisfied post-state claim. The
  two outcomes combine with AND. A reclassification that leaves
  `ex:Contract` must satisfy `ex:Contract`'s exit claim *and* every
  `ex:Draft` policy's ordinary claim.
- The prior state is used **for selection only, never as evidence**. Both
  claims evaluate against the pending post-state, so GS1 still holds word
  for word: every predicate the gate evaluates reads the pending post-state.
  The prior state decides *which* predicates must pass. It is never a reason
  a predicate passes.

The effect is monotone. For a fixed write and policy set, the writes
admitted with opt-in policies are a subset of those admitted without them.
Opting in can only tighten.

### 3.3 Why the exit claim does not read the prior state

A claim that could read the prior state would let a write be justified by
facts that the same write removes. That is the accept-then-clean pattern
GS1 exists to prevent, applied to deletion. A claim that needs the history
of the entity it guards can still query it through the store's bitemporal
read path, which keeps retracted rows. The gate does not need a second
evaluation context for that.

### 3.4 Rejected alternatives

- **Always select on the union of prior and post types (default on).**
  Existing claims are written for live members of their class, such as
  "has a label" or "has an owner". Run against a deleted entity they would
  refuse every deletion, legitimate ones included, on every deployment that
  has turned on `enforce_on_write`. That is a breaking change with no
  migration path, so this design rejects it.
- **Evaluate the ordinary claim against the prior state on exit.** The
  prior state passed the gate when it was written, so this check almost
  always passes and proves nothing. It would also make the prior state
  evidence, against §3.3.
- **Model class exits as workflow transitions (`Q-TRANSITION`).** Every
  governed class would need a workflow definition and every deletion a
  signed transition event. That cost is right for real workflows and wrong
  for a plain class rule.
- **Ask applications to use a tombstone class instead of retracting.** That
  is a convention, and nothing enforces it. A writer that retracts anyway
  gets through the gap.

## 4. Compatibility defaults

| Setting | Default | Effect of the default |
|---|---|---|
| `aegis:selectsOn` absent | `"post"` | The policy is selected exactly as it is today. |
| `aegis:exitClaim` absent on an opted-in policy | every exit is unsatisfied | Fails closed, or is routed for `require-approval`/`escalate`. |
| `[quipu.governance] enforce_on_write` | `false` (unchanged) | Prior-or-post selection is inert while the gate is off. |
| New global flag | none | A policy-level opt-in is enough, and a second switch would just be one more setting to get wrong. |

Further compatibility requirements for the implementation:

- **Registry digest stability.** `PolicyRegistry::digest` must add the new
  fields only when they are present, so the digest of a policy set with no
  opted-in policy is byte-identical before and after the change.
- **Shape.** `shapes/governance.ttl` gains `aegis:selectsOn` (`sh:in ( "post"
  "prior-or-post" )`, `sh:maxCount 1`) and `aegis:exitClaim`
  (`sh:maxCount 1`, a string). It should also add a warning-severity rule:
  an `exitClaim` on a policy that is not opted in is ignored, and saying so
  is better than silently ignoring it.
- **Invalidation.** `is_governance_write` must treat both new attributes as
  governance-defining, so adding one rebuilds the cached registry on the next
  write.
- **Shadow gate, backtest and replay.** The as-of context (`EvalCtx::as_of`)
  must use the same rule. For historical transaction `t`, the prior state is
  the view as of `t - 1` and the post-state is the view as of `t`. Without
  this, a historical verdict could differ from the live gate's verdict on the
  same write.
- **Verdicts.** An exit evaluation records a verdict like any other
  (`Q-VERDICT-PERSIST`), with a marker that it was selected on exit. A
  refused deletion must then leave evidence of why it was refused, because
  the refused write itself leaves none.

## 5. Transaction cost bound

Notation for one transaction: `R` is the number of distinct entities named by
a retract datum, `T` is the number of prior types per such entity (usually
1–3), `X` is the number of (entity, type) exit pairs, and `P(x)` is the
number of opted-in blocking policies on exit type `x`.

1. **Zero-cost abstention is kept.** The registry carries one boolean: does
   any policy opt in? If none does, the gate captures no prior state and runs
   no extra lookup. A store with no opted-in policy pays nothing.
2. **Candidates come from retract datums only.** A type can leave an entity
   only through a retraction, so entities named only by asserts are never
   candidates. The capture runs *before staging*, as
   `governance::workflow::capture` does, and costs `R` indexed
   `(e, rdf:type)` lookups on the existing facts index.
3. **Exit detection** is a set difference per candidate, done after the
   existing post-state type read the gate already makes. It needs no
   extra query.
4. **Claim evaluations added:** the sum of `P(x)` over the `X` exit pairs,
   one cached-claim ASK each. Advisory effects add nothing.

**Bound:** at most `R` added indexed lookups plus `Σ P(x)` added ASKs, each
taken over exits only. A deletion of `n` governed entities adds the same
order of work as inserting `n` of them adds today. There is no new
asymptotic class and no full-graph scan. A bulk source retraction that
removes many governed entities pays per entity, as a bulk insert does.
Batching those ASKs belongs with the `Q-CLAIM-AST` refactor, not this
change.

## 6. Fixture expectations

Fixtures use invented vocabulary (`ex:Record`, `ex:Draft`,
`ex:correctionOf`) and a `deny` policy `P` on `ex:Record` whose ordinary
claim needs an `ex:owner`. In opt-in fixtures, `P` has
`selectsOn "prior-or-post"` and an exit claim needing an entity that
`ex:correctionOf` the target. Each fixture states the expected outcome and
what must be readable afterwards.

| ID | Case | Expected |
|---|---|---|
| PS-1 | **Deletion, post-only policy.** Retract every fact of a compliant `ex:Record`. | **Admitted**, now and after the change, because a policy that does not opt in keeps today's selection. This fixture pins the default. |
| PS-2 | **Deletion, opted in, no correction.** Same write under opt-in `P`. | **Refused** (`PolicyDenied`). Every fact is still readable after rollback. One `write.refused` event. One unsatisfied verdict marked exit-selected. |
| PS-3 | **Reclassification.** Retract `rdf:type ex:Record`, assert `rdf:type ex:Draft`. | **Refused** under opt-in `P`. Any `ex:Draft` policy still runs its own post-state claim. |
| PS-4 | **Legitimate correction.** PS-3, plus a correction entity in the same write that `ex:correctionOf` the target. | **Admitted.** The exit verdict is satisfied. `ex:Draft` post-state claims still apply. |
| PS-5 | **Correction routed for approval.** PS-3 under a `require-approval` variant of `P` with no `exitClaim`. | **Refused with a routed decision request.** A retry after an approval bound to the same evidence is admitted. A timeout denies. |
| PS-6 | **Correction that keeps the class.** Change `ex:owner` on an `ex:Record`, with the type unchanged. | Only the ordinary claim runs. **Zero exit ASKs.** |
| PS-7 | **Mandatory post-state.** A reclassification to a type whose ordinary claim fails, with the exit claim satisfied. | **Refused.** A satisfied exit claim cannot excuse an unsatisfied post-state claim. |
| PS-8 | **Rollback of a refused exit.** After PS-2 and PS-3. | The prior type set and every fact are unchanged, with no partial retraction. The verdict and the refusal event are written *after* the savepoint resolves. |
| PS-9 | **Rollback by restoring the class.** Re-assert `rdf:type ex:Record` on an entity that left it earlier under an admitted correction. | This is an entry, so **only the ordinary post-state claim runs**. No exit ASK runs. |
| PS-10 | **Abstention.** Retract facts of an ungoverned entity while opted-in policies exist, then again with no opted-in policy. | Zero exit ASKs in both runs. Zero prior-state lookups in the second. |
| PS-11 | **Write-surface parity.** Repeat PS-2 through SPARQL Update `DELETE DATA`, triple retraction, episode retraction and source retraction. | The same outcome as through `transact` on every surface. A surface that skips the gate is a defect. |
| PS-12 | **Replay parity.** Shadow gate and backtest over the PS-2, PS-4 and PS-9 transactions. | The same verdict as the live gate (§4, as-of rule). |
| PS-13 | **Digest stability.** Build the registry from a policy set with no opted-in policy. | The digest equals the digest before the change. |

PS-1 and PS-6 describe behaviour current main already has. All the others
need the implementation.

## 7. Backlog entry

The implementation is tracked as `Q-PRIOR-SELECT` in the
[policy-edit-hooks.md backlog](policy-edit-hooks.md#backlog-beads). It is
done when PS-1 through PS-13 hold and the shape, invalidation, digest and
as-of requirements of §4 are met.
