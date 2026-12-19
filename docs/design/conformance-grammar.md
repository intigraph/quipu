# Conformance grammar: the versioned step-matching contract

> **Implementation status (checked against current source):** 🟨
> **Specified and versioned. The producer is built, the consumer is not.**
> `src/path/grammar.rs` implements `gp-grammar/1` matching, and the trajectory
> backtest (`src/path/backtest.rs`) evaluates with it and stamps the version on
> every report, per [golden-paths-blessing.md](./golden-paths-blessing.md) §4.
> The backtest is a **producer**: it writes a version and never reads one.
> Nothing in this repository consumes a backtest report or a projected path,
> so the version-refusal rule below has no code or test here. The projection
> to yupana is not built either. The consumer and live follower, yupana's
> conformance guard (FR-40/FR-41 in yupana's `docs/golden-path-guard.md`), is
> still design-only and is bound by the carry/refuse rules below from its
> first cut. Sections that describe only the guard are marked
> **intended behaviour**.
>
> Created: 2026-08-20
> Status: SPECIFIED (v1). Producer (backtest) built, consumer (guard) pending
> Related: [golden-paths-blessing.md](./golden-paths-blessing.md), camayoc
> `docs/design/golden-paths.md` (the ontology the step signature reads from).

## Why one contract

"Trajectory T conforms to golden path P" is decided in two places that must
never disagree: quipu's **backtest** (which justifies a promotion by replaying
a candidate path over history) and yupana's **guard** (which serves live
conformance verdicts against the promoted path). If the two implement even
slightly different matching, a promotion justified by the backtest enforces
something else at the guard — invisibly, because each side looks internally
consistent. So the definition lives here once, versioned, and every artifact
that used it says which version it used.

## Version identifier

A grammar version is the string `gp-grammar/<major>`, starting at
`gp-grammar/1`. Major only: any change to matching semantics is a new major
version, because there is no such thing as a backwards-compatible change to
what "conforming" means — a verdict under the new rules is not comparable to
a backtest under the old ones.

## The carry rules (binding on every consumer)

Of these rules, only the backtest-report carry is implemented here, and only
on the producer side: `BacktestReport.grammar` is always `gp-grammar/1`. The
projected-path carry, the verdict carry and both refusal rules are
**intended behaviour** for the guard and the projection, neither of which
exists in this repository.

- Every **projected path** carries the grammar version its promotion was
  backtested under.
- Every **backtest report** carries the grammar version it evaluated with.
- Every **conformance verdict** carries the grammar version it applied, and
  it must equal the projected path's — a guard holding a path backtested
  under `gp-grammar/1` while implementing only `gp-grammar/2` REFUSES, and
  the path lands in the verdict's `unevaluated` list with the version
  mismatch named. Silent cross-version evaluation is the drift this document
  exists to prevent.
- A consumer receiving a version it does not implement reports the artifact
  as **unevaluated, never silently skipped** — the same rule yupana already
  applies to `selectorLang "sparql"`.

## gp-grammar/1

### Step signature

A trajectory step's signature under v1 is the pair:

```text
(actionKind, targetClass)
```

- `actionKind` — the step's `aegis:actionKind` string, compared exactly
  (case-sensitive).
- `targetClass` — the class of the step's `aegis:actionTarget` when the
  target is an IRI in the graph: the lexicographically smallest of its
  `rdf:type` IRIs (a deterministic pick when several), or the reserved word
  `untyped` when it has none. When the target is a literal, the reserved
  word `literal`; when the step has no target, the reserved word `none`.

A step with no `aegis:actionKind` has **no v1 signature** and is
**unevaluable**. It never counts as a match and never counts as a
deviation — an unrecorded action kind is missing data, not misconduct. The
shipped backtest reports these per row as a **count**, `unevaluated_steps`,
not as a list of step IRIs, and a row whose steps are all unevaluable is
`CannotEvaluate`. A kept step of the *exemplar* with no action kind is a
different case: the backtest refuses to compile the pattern at all
(`src/path/backtest.rs`). The guard's per-verdict `unevaluated` list is
intended behaviour and is not implemented here.

### Path pattern

A golden path's v1 pattern is the ordered list of signatures of its kept
steps: the exemplar trajectory's steps in `aegis:stepOrder`, minus the steps
named by its `aegis:omitsStep` rulings. Dead-end steps (`aegis:deadEnd`) are
not part of the pattern; matching one is reported as a hazard note, never a
deviation by itself.

In the shipped backtest, the pattern is the exemplar's steps in order minus
the step IRIs the caller passes as omitted. The backtest does not read
`aegis:omitsStep` or `aegis:deadEnd` from a drafted path: a dead-end step is
left out of the pattern only when the caller also passes it as omitted, and
no hazard notes are produced. Hazard reporting is intended behaviour for the
guard.

### Matching

Trajectory T conforms to path P under v1 iff the sequence of T's evaluable
step signatures contains P's pattern as a **subsequence** (in order, gaps
allowed). Formally: there exist indices `i1 < i2 < … < ik` into T's
evaluable steps such that `sig(T[ij]) = P.pattern[j]` for all `j`.

- **Gaps are allowed** because real work interleaves the path with local
  detail the path does not legislate; v1 constrains order, not exclusivity.
- **The first deviation point** — what FR-41/FR-42 report — is the position
  of the first pattern element that can no longer be matched by any
  remaining trajectory step, together with the earliest trajectory step
  after the last match (the follower's `aegis:deviatesAt` anchor).
- A **prefix in progress** (some but not all pattern elements matched, with
  trajectory still open) is *conforming so far*, distinct from both
  conformance and deviation; the guard reports it as such.

**What the matcher in this repository computes.** `match_pattern`
(`src/path/grammar.rs`) returns only `Conforms` or
`DeviatesAt { pattern_index, matched }`, where `pattern_index` is the first
unmet pattern element. It carries no trajectory-step anchor and has no
open-prefix state. The backtest replays recorded history, so a partial match
is a deviation at the first unmet element, whether or not the work item is
still open. The `aegis:deviatesAt` trajectory anchor and the *conforming so
far* state belong to the live follower (the guard), so those two bullets are
**intended behaviour**, not behaviour of the backtest.

### What v1 deliberately does not do

- No similarity, no embeddings, no model judgment — signatures match exactly
  or not at all. Softer matching is a future major version, and lands in the
  inferred plane until it is one.
- No branching or optional pattern elements: one exemplar, one linear
  pattern. Multi-exemplar paths (pattern merge) are future work and will be
  a new major version, because merging changes what "the pattern" is.
- No time or actor constraints. `aegis:actor` is recorded and queryable but
  does not affect v1 matching.

## Serialization

### Proposed projection shape (not yet produced)

The projection to yupana is not implemented in this repository. The shape
below is the proposed wire form for a projected path; no code here emits or
parses it. Dead ends are not computed: `quipu path draft --dead-end
<step-IRI>` only records steps an operator names as `deadEnd` triples in its
Turtle policy draft (`src/path/draft.rs`), and nothing serializes them as a
`deadEnds` JSON array:

```json
{
  "grammar": "gp-grammar/1",
  "path": "<GoldenPath IRI>",
  "pattern": [
    {"actionKind": "edit", "targetClass": "literal"},
    {"actionKind": "run", "targetClass": "literal"},
    {"actionKind": "verify", "targetClass": "literal"}
  ],
  "deadEnds": [
    {"actionKind": "edit", "targetClass": "literal", "note": "<hazard label>"}
  ]
}
```

Unknown top-level keys are ignored (a minor addition is allowed to *add*
information); an unknown `grammar` value is the refuse case above.

### Backtest report (shipped)

The backtest report is a different, shipped shape. It is the `serde`
serialization of `BacktestReport` in `src/path/backtest.rs`. Field names are
snake_case, the pattern uses `action_kind` / `target_class`, and there is no
`path` or `deadEnds` key. The same object is returned by the MCP tool
`quipu_path_backtest`, by `POST /path/backtest`, and by
`quipu path backtest <trajectory-IRI> --omit <step-IRI>... --json`. An
abridged example:

```json
{
  "grammar": "gp-grammar/1",
  "exemplar": "<exemplar trajectory IRI>",
  "pattern": [
    {"action_kind": "edit", "target_class": "literal"},
    {"action_kind": "verify", "target_class": "literal"}
  ],
  "topics": ["<about topic>"],
  "rows": [
    {
      "trajectory": "<trajectory IRI>",
      "workitem": "<work item IRI>",
      "outcome": "done",
      "result": "Conforms",
      "unevaluated_steps": 0
    },
    {
      "trajectory": "<trajectory IRI>",
      "workitem": "<work item IRI>",
      "outcome": null,
      "result": {"DeviatesAt": {"pattern_index": 1}},
      "unevaluated_steps": 2
    }
  ],
  "conformers_done": 1,
  "conformers_total": 1,
  "deviators_done": 0,
  "deviators_total": 1,
  "cannot_evaluate": 0
}
```

`result` is one of `"Conforms"`, `{"DeviatesAt": {"pattern_index": n}}` or
`"CannotEvaluate"`; `outcome` is the work item's close disposition, or `null`
while it is open.

**Producer versus consumer.** The backtest is a *producer*: it stamps
`grammar` on every report. Nothing in this repository *consumes* a report or
a projected path, so the refuse-on-unknown-version rule above is not
exercised by any code or test here. It binds the guard when that is built.
