# Search context demo

A private in-memory store contains one entity, so every query has a nearest
neighbour. The missing-subject query uses an explicit embedding with similarity
0.28, below the 0.52 floor. The API preserves that diagnostic hit but admits zero
context. The present-subject control has similarity 1.0 and keeps one admitted hit.
The missing-subject query shares two words with the entity; they do not admit it.

This demonstrates diagnostic versus admitted views in the candidate, not two
live server runs. The retained pre-change API baseline had ranked hits and no
context decision. The toy embedding intentionally isolates admission from an
embedding model's quality. It is not a calibration or a whole-store absence proof.

Recorded at source: d54be959d76b9c3392dfdb047c818f2cd578bebd. An earlier version
gave both queries the same embedding and relied on missing subject words for the
refusal. Similarity at or above the floor is now enough without shared words, so
that version would admit both queries.

[Terminal recording / transcript](output.txt), [timing](timing.txt).
Repeat with `bash docs/probes/search-context/run-demo.sh`. Replay here with:

```sh
scriptreplay --log-out output.txt --log-timing timing.txt
```

This is a terminal recording, not an inline video. No production data, external
HTTP, notification, installation or deployment is involved. The small recording
is retained in Git with its reproducer.
