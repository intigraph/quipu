# Same-transaction description comments

This source-only, in-memory example searches an indexed entity whose label and
three comments jointly cover seven query terms. The actual retained base
`21547f5a206dfc81788e7f70eef92f7f06051890` regression response reports 3/7
coverage and NO CONTEXT at similarity 1.0. The candidate must report coverage
1.0 and CONTEXT for the same input. The PR identifies the exact demonstrated
candidate revision.

Two controls show what decides admission. The toy provider returns fixed vectors:

| Query | Similarity | Term coverage | Outcome |
| --- | --- | --- | --- |
| Paraphrase with no shared words | 0.80 | 0 | CONTEXT |
| Unrelated subject that shares two words | 0.28 | 2/3 | NO CONTEXT |

A similarity at or above the 0.52 floor is enough without shared words. The
unrelated query falls below the floor, so its shared words do not admit it. An
unrelated query that a real model scores above the floor would be admitted.

The unit regression also checks the shorter `<label> automation container`
lookup and requires all three terms to be retained. This isolates text retention
from model quality; it does not establish live ranking against other entities.

Run `just demo comment-cohort`. The example displays the measured
[base response](base-result.json), extracted from the guarded failing regression;
it does not rerun the base. The candidate and both controls are actual local
calls with a deterministic embedding provider. No live store, model, network,
index refresh or configuration change is involved. Search thresholds are unchanged.
The unchanged original regression independently ran RED on the base and GREEN
on the candidate. Existing indexed text still needs an admitted refresh; this
demonstration cannot establish deployment or live retrieval acceptance.

The small terminal output and timing are retained in this directory with the
source. Download `output.log` and `timing.log`, then use util-linux:

```sh
scriptreplay --log-out output.log --log-timing timing.log
```

This requires terminal replay; no inline video player is claimed.
