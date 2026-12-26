# arXiv submission card

**Status: submitted.** arXiv identifier
[2611.34870](https://arxiv.org/abs/2611.34870)
(DOI [10.48550/arXiv.2611.34870](https://doi.org/10.48550/arXiv.2611.34870)),
v1 submitted 2026-11-25, primary category `cs.DB`, cross-listed to `cs.AI` and
`cs.SE`. The title and author on the abstract page match `main.tex`. The
sections below are the metadata prepared before submission and are kept as
the record.

**Submission is Stiwi's action.** This file is the prepared metadata so the
walk-through is a form-fill, not a research task. Nothing here has been sent
anywhere.

Prepared by arnold, 2026-08-30, against `main.tex` at this commit. If the source
changes, rebuild and re-read the abstract below — it is a transcription of the
PDF, not a second draft of it.

Re-transcribed by kelly, 2026-08-30, after the pre-submission review changed the
abstract's third paragraph (it reported 105 and 93 for the same quantity four
lines apart). The abstract below is a fresh extraction from the rebuilt PDF and
was diffed against it.

Re-transcribed by ian, 2026-10-22: the rebuilt PDF abstract is 1,549
characters including spaces (typographic ligatures normalized for the form).
The plain-text abstract below matches the current paper source and rebuilt
PDF. The schema-evolution study retains its datatype detector miss caught by
post-merge validation. The accepted public-history ruling remains in force.

Revised 2026-10-27: the introduction's contributions and the conclusion's paragraph order were revised; the abstract is unchanged.

Revised 2026-11-04: the replay arm no longer claims to remove the oracle circularity, a scope paragraph opens the limitations, and the abstract and conclusion qualify every correctness figure as judged by the same shapes. The rebuilt PDF is 16 pages; its abstract extracts to 1,758 characters including spaces. The abstract below was updated to match.

Revised 2026-11-11 after an independent referee read: section 3 now states the evaluated conflict rule (any declared cardinality bound, plus delete/modify), the Arm A outputs for the five seeds and an overlap sweep are committed under `benchmark/mergebench/results/`, per-seed and per-class tables were added, the Context Merge arm is named as a per-slot reimplementation, and the replay arm is described as scenarios built from recorded incidents. No Arm A number changed: the five seeds were rerun and reproduce the table. The rebuilt PDF is 17 pages; its abstract extracts to 1,885 characters including spaces. The abstract below was updated to match.

Revised 2026-11-11 (second change): the artifact address in the title footnote and in the comments field below is now `github.com/intigraph/quipu`, the repository's current home (the old address redirects). No other text changed; still 17 pages and the abstract is unchanged.

Revised 2026-11-25 after a final read: the three regenerate commands now print their double hyphens (the typewriter font had been joining `--` into a single dash, so a copied command failed), Table 3 and three paragraphs no longer run into the margin, and the bibliography shows the arXiv identifiers of the two preprints, a link for TerminusDB, and the SHACL year once. No number, claim or abstract text changed; still 17 pages.

---

Revised 2026-11-25 (second change), after the benchmarks were re-run on main `57a28398`: every published figure in Arms A, B, C and E reproduces (the replay and schema harnesses needed two small adaptations to run on main). Added Arm F, a use-case oracle that reads no shapes, run against the shipped share-merge and fork-promote paths: facts and history agree on every reachable case, with four trace differences reported as measured. Section 5 gains a paragraph on one slot where the shipped planner differs from the reference arm, and a table re-judging Arm A under deliberately wrong shapes. The limitations add a sampled count of overwrite pairs in the production history (20.7% of transactions; not a census, and not evidence of lost updates). The abstract, limitations and conclusion now state this bounded evidence in place of "follow-up work". The rebuilt PDF is 19 pages; its abstract extracts to 1,905 characters including spaces. The abstract below was updated to match. `arxiv-scrub-gate.sh` was re-run on a fleet host against this revision before submission.

## 1. Public-history decision — resolved 2026-09-24

`8b369b2:benchmark/replay/corpus/corpus.json` is on the public GitHub remote and
is **still fully reversible** — the labels were `sha256(salt + iri)[:10]` with
the salt committed in the public build script, so any candidate IRI can be
confirmed by recomputing the digest. Re-measured after the fix: 24 of 27 probe
names recovered from that blob. Host names, service names and the crew roster.

The current tree is clean (resealed from a CSPRNG, map discarded, gate PASS).
**A later scrub commit does not fix history**: a push publishes every object, and
the blob stays reachable by sha.

The repository owner decided on 2026-09-24: **do not rewrite this history**.
Exposure of internal hostnames and crew or agent names is accepted and is not
a publication blocker. Secrets, credentials and personal data still require
scrubbing. This decision resolves the history question; it does not authorize
an agent to submit the paper or choose the publication licence.

Rechecked on 2026-09-25: GitHub still resolves commit `8b369b2`; the accepted
historical exposure has not been mistaken for a removed object. The current
artifact passes the full scrub gate at repository revision `f15b28d`.

---

## 2. Form fields

**Title**

    Shape-Aware Three-Way Merge for RDF Knowledge Graphs:
    The schema defines the conflict — an implementation and evaluation

**Authors**

    Steve Brown (ORCID 0009-0009-1720-1785)

The `\thanks` block in `main.tex` carries the acknowledgement of implementation
and drafting assistance from Claude (Anthropic) and Codex (OpenAI), and the
artifact-availability statement. The additional research assistance is recorded
in the October revision.

**Primary category** — recommended: `cs.DB` (databases).
The paper's contribution is a merge operator and its evaluation in a store.

**Cross-lists** — recommended: `cs.SE` (the structured-merge lineage the paper
places itself in) and `cs.AI` (multi-agent knowledge graphs, which is where the
replay corpus comes from). Add `cs.DC` only if a reviewer asks; the paper is not
about distribution.

**Comments field** — suggested:

    20 pages. Artifact, benchmark and replay corpus at
    https://github.com/intigraph/quipu ; every table names the command that
    regenerates it.

**License** — recommend `CC BY 4.0`. The artifact is already public; a
non-commercial or no-derivatives license would sit oddly beside it. This is a
one-way door on arXiv: the license cannot be loosened after announcement.

**Abstract** (plain text for the web form — no LaTeX, transcribed from the built
PDF):

Merging RDF serializations creates ordering conflicts and misses semantic ones. We describe and evaluate a three-way merge in which the schema defines a conflict: set algebra combines canonical triples, and a slot is contended only where a SHACL shape bounds its cardinality and both sides’ changes cannot stand within that bound. Unbounded predicates union; contended slots go to a person. The same shapes graph validates the result. We do not claim the first three-way merge for RDF. Our contribution is an implementation in a production multi-agent store and an evaluation against a reimplementation of Quit Store’s Context Merge overlap rule, which it extends rather than replaces, and six other strategies. Across five synthetic seeds, the shape-aware operator raised 33 conflicts, all true positives as judged by the same shapes that define them, with no triples lost or fabricated and no SHACL violations admitted. The context-overlap baseline, counted per slot, detected the same 33 conflicts but asked 845 questions. A replay built from recorded production incidents covers 105 human alias repairs (93 after excluding 12 chained pairs) and 939 duplicate-value incidents. It reproduces a triple-level limit: different names for one entity remain invisible (0 of 93 alias repairs detected, matching 0 of 21 synthetic cases). In a study of evolving shape contracts, merging shape declarations first handles the tested cardinality changes, while datatype evolution exposes a detector blind spot caught by post-merge validation. An oracle that reads no shapes agrees with the shipped operator on the facts and history of all 23 reachable single-slot cases. Under wrong shapes, a missing bound loses data silently and a spurious one only adds questions. The supported claim is fewer human decisions with nothing silently lost, for cardinality conflicts in one deployment, not general merge correctness.

---

## 3. What to upload

arXiv prefers LaTeX source over a PDF. Upload the source; it builds there.

    main.tex  references.bib  sections/*.tex

`main.bbl` is **not** committed. arXiv runs BibTeX, so source-only is fine — but
if the build fails on their side, generate `main.bbl` locally and add it, which
is the standard remedy. Do not upload `main.pdf` alongside the source; arXiv
takes one or the other.

---

## 4. Verification state at hand-off

On 2026-12-20, `pdfinfo docs/paper-merge/main.pdf` reported 20 pages for
the tracked PDF. The table below records the earlier 19-page build.
Rebuild with `just paper-merge` and repeat the checks before submission. The full
`scripts/arxiv-scrub-gate.sh` checks its declared artifact components and proves
the identifier and corpus-reversibility controls.

| check | result |
|---|---|
| `arxiv-scrub-gate.sh` | **PASS**, exit 0 — whole declared artifact and every positive control |
| bibliography | All entries cited; 0 unresolved citations |
| BibTeX warnings | **0** |
| build | tectonic, 19 pages; abstract checked against source/PDF |
| Arm E | Real library/schema fixtures; counts and tables regenerate |
| bead ids in the artifact | **0** — the one advisory (`examples/replay/main.rs`) is gone |
| policy projection | the gate was run against the config that the pre-push guard's own selftest **passes**; see the note below |

**Note on the policy projection, because it is the one thing a reader should not
take on trust.** Regenerating the pattern config on 2026-08-30 produced a config
that **breaks its consumers**: the private-IPv4 arm contained `\d`, which
`grep -E` reads as a literal `d`, so it matched nothing. The gate caught it and
refused to report (exit 2, "CONTROL FAILED"); the pre-push guard's selftest
caught it independently. The working config was restored and re-verified by
selftest — failing under the bad config, passing under the good one, both
observed — before the gate result above was taken.

The cause was **not** a defect in the generator. It was that the generator was
run from a checkout 426 commits behind its origin; the current one translates the
construct and refuses to emit anything `grep -E` would misread. The installed
config was then proven byte-identical to a fresh generation from current source,
so the projection behind the verdict above is current, not merely working.

None of this touches the artifact. It is recorded because "the gate passed" is
worth exactly as much as the instrument behind it, and for four minutes that
instrument was provably dead — which is the situation this gate's controls exist
to make visible rather than survivable.

---

## 5. Rebuilding

    just paper-merge          # tries tectonic, latexmk, then pdflatex

`tectonic` is installed at `~/.local/bin/tectonic` as of 2026-08-30. Before that
no TeX engine existed on any fleet host and each rebuild fetched one into a
session scratchpad, which is why two builds of this paper report two different
tectonic versions.
