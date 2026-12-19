#!/usr/bin/env bash
# Scratch-store measurement of ordinary write latency while POST /ontology
# derives entailments: inline load, deferred load, and action=materialize.
# Writes only to throwaway stores under a fresh temporary directory, through
# servers bound to 127.0.0.1. Requires quipu and quipu-server built with `owl`.
#
#   bash docs/probes/ontology-write-latency/run-probe.sh [N_ENTITIES]
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
n="${1:-60000}"
QUIPU="${QUIPU:-quipu}"
SERVER="${QUIPU_SERVER_BIN:-quipu-server}"
work="$(mktemp -d)"
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$work"; }
trap cleanup EXIT

python3 - "$work" "$n" <<'PY'
import sys
work, n = sys.argv[1], int(sys.argv[2])
with open(f"{work}/seed.nt", "w") as f:
    for i in range(n):
        f.write(f"<urn:e:{i}> <urn:p> <urn:e:{(i * 7919 + 1) % n}> .\n")
        f.write(f"<urn:e:{i}> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <urn:C{i % 50}> .\n")
with open(f"{work}/ont.ttl", "w") as f:
    f.write("@prefix owl: <http://www.w3.org/2002/07/owl#> .\n"
            "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n"
            "<urn:p> owl:inverseOf <urn:pinv> .\n"
            "<urn:p> owl:equivalentProperty <urn:q> .\n"
            "<urn:p> rdfs:subPropertyOf <urn:r> .\n")
    for i in range(50):
        f.write(f"<urn:C{i}> rdfs:subClassOf <urn:Top> .\n")
PY

ts=2026-01-01T00:00:00Z
# inline and deferred start from the same seeded store without the ontology.
"$QUIPU" knot "$work/seed.nt" --timestamp "$ts" --db "$work/inline.db" >/dev/null
cp "$work/inline.db" "$work/deferred.db"
# materialize needs the ontology loaded before the facts, so the scheduled
# action has the whole derivation still to do.
"$QUIPU" ontology load scratch "$work/ont.ttl" --db "$work/materialize.db" >/dev/null
"$QUIPU" knot "$work/seed.nt" --timestamp "$ts" --db "$work/materialize.db" >/dev/null

port=38410
for mode in inline deferred materialize; do
  port=$((port + 1))
  mkdir -p "$work/run-$mode/.bobbin"
  printf '[quipu.server]\nread_pool_size = 4\n' > "$work/run-$mode/.bobbin/config.toml"
  (cd "$work/run-$mode" && exec "$SERVER" --db "$work/$mode.db" --bind "127.0.0.1:$port" \
     > server.log 2>&1) &
  pid=$!; pids+=("$pid")
  for _ in $(seq 1 120); do curl -sf "127.0.0.1:$port/health" >/dev/null && break; sleep 1; done
  python3 -I "$here/measure.py" "$mode" "$port" "$work/ont.ttl"
  kill "$pid"; wait "$pid" 2>/dev/null || true
done
