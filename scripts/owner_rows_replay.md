# Cold owner reads on a disposable server

Build the server with `just build`. Pass the absolute path to the resulting
`quipu-server` binary. Use the same binary, profile, size and concurrency for
each comparison.

```sh
python3 scripts/owner_rows_replay.py "$SERVER" --size 1000 --copies 3 > baseline.json
python3 scripts/owner_rows_replay.py "$SERVER" --size 1000 --copies 3 --owner-first > variant.json
```

The probe accepts no service URL. It starts a loopback child with a temporary
home, configuration and database, writes two synthetic graphs, and reads
reference answers. It stops that child and opens the same database in a new
process. The first synchronized burst measures a cold process. The second
measures reuse. The OS page cache may remain warm.

Each copy issues three HTTP queries once, with no retries. The query shapes
follow Shantytown revision `610abdd8547ce8d86e6f6fb4207382c2cb42342e`
(candidate selection and field hydration from seeds_plate, counts from
seeds_inbox_window). The fixture substitutes synthetic IRIs and includes
literal and IRI owners, shared subjects across graphs, closed items and
messages. The variant puts the owner pattern before status in each candidate
branch. Both runs compare sorted row multisets against the default query order.

Check that fixture and answer hashes agree before comparing timings. A run
exits nonzero for incomplete timing coverage, errors or changed answers.
Per burst the JSON reports successful reads per second, nearest-rank p95
in milliseconds for all responses and successes, status counts and correctness.
The timing records separate admission, store acquisition and store-held
work. Admission is combined on servers without separate queue timings.
SQLite counts include the cost of opening cold statement paths.

This is a synthetic burst of independent reads. It does not emulate caller
backoff, the entire board rendering sequence or a host memory-pressure event.
Use repeated paired runs before drawing conclusions about an optimization.
