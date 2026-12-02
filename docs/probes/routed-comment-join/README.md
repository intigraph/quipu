# Routed comment join repair

The original successful empty comment read is repaired. Broader Seeds routing
acceptance remains incomplete. [Results](results.json) retain the exact captured
client query bodies, binary hashes, controls and outstanding failures.

At source `31e5631d`, the endpoint regression returned legacy HTTP 200/count 6
and composed HTTP 200/count 0. Fixed object resolution used the legacy-only
dictionary lookup: an item IRI present only in the owner became `Ref(-1)`.
The repair uses `lookup_all`; write-side `lookup` remains local-only. This is
an object lookup failure, not evidence of per-member query evaluation.

The repaired server returns six rows in both lab arms. The regression also
joins the comment parent variable to an item in a second routed member graph,
asserts the selected plan, and checks unavailable-owner refusal as HTTP 503
with `incomplete-read`. All seven composed endpoint tests and eleven existing
term-alias tests passed. The source build uses `--no-default-features --features
full`; the Seeds client is built at the exact source pin in the ledger.

The fixture is the disposable loopback/TLS lab from PR #1439, augmented with a
loopback forwarding proxy that captures `/query` bodies without credentials.
`sd comments list` reads project and ephemeral families, then archive; the
ledger contains the actual SPARQL rather than an assumed simplified query.
The source regression can be repeated with:

```sh
just test --no-default-features --features full --bin quipu-server query_endpoint::composed::tests
just test --no-default-features --lib store::alias
```

## Duplicate dictionary review control

The review of `06f87424` asked whether selecting a representative object ID
loses references from other dictionaries. The added endpoint regression
interns `urn:item` in ROOT as well as the respaced owner and asserts that the
IDs differ. Both the fixed-object query and the variable join across member
graphs still return the same six rows as legacy, before any evaluator change.
All eight composed endpoint tests pass, including the 503 refusal control.

The existing SQL leaf in `src/sparql/triple.rs` resolves the representative
reference back to its IRI and expands **all** dictionary IDs through
`sql_ref_in`. Its direct-reference shortcut is disabled when attachments
exist. The status pushdowns decline aliased IDs and the resident model is
disabled for attached stores. The review's proposed single-ID restriction
therefore does not occur on this path; no further evaluator change is needed.

`rerun.py` repeats the matrix and both timed arms independently of a history
refusal. It records terminal publication replies and counts ROOT payload facts
afterward, including after a write error. Extract `probe.py`, `matrix.py` and
`witness.py` from `1fabbd54:docs/probes/seeds-routed-lab/` into a scratch
directory, build the server and CLI with the flags above, and build Seeds at
the source pin in `results.json`. Then run:

```sh
just --command python3 docs/probes/routed-comment-join/rerun.py \
  --probe-dir PROBE_DIR --binaries TARGET/debug \
  --seeds-client SEEDS_TARGET/debug/sd --output local-results.json \
  --scratch .work/lab
```

The remaining matrix was rerun: dependencies, readiness, list, CAS races and
close passed. History succeeded on legacy and exited 1 on routed with
`no committed transaction covers the next version`. An earlier run also saw
that history error on legacy; history qualification is not complete.
Main's existing routed substring refusal remains unchanged (the separate
substring repair was not included).

A timed pair attempted a synthetic 30,000-fact ROOT `/knot` concurrently with
item updates after ten idle samples. The first legacy loaded update exceeded
the client's 60-second timeout. ROOT publication completion is UNKNOWN and
the routed timing arm was not reached; no timing acceptance or p95 claim is
made. These outstanding rows must be completed before declaring the broader
Seeds routing pilot qualified. No production configuration was changed.
