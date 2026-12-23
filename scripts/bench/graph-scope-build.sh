#!/usr/bin/env bash
# Run at the repository root with the merge and its first parent available.
set -euo pipefail
merge=$(git rev-parse '010b60d65^{commit}')
out=target/graph-scope
mkdir -p "$out"
for side in before after; do
    ref=$merge
    if [[ $side == before ]]; then ref=$merge^; fi
    tree=$(mktemp -d "$out/src.XXXXXX")
    trap 'rm -rf "$tree"' EXIT
    git archive "$ref" | tar -x -C "$tree"
    # Only test code is backported. The original phase probe needs sample_ms.
    if [[ $side == before ]]; then
        git show "$merge:src/metrics/search_phases.rs" > "$tree/src/metrics/search_phases.rs"
        printf '\n#[path = "scope_probe.rs"]\nmod scope_probe;\n' >> "$tree/src/search_parallel/tests.rs"
    fi
    cp src/search_parallel/scope_probe.rs "$tree/src/search_parallel/"
    just test --manifest-path "$tree/Cargo.toml" --locked --release --lib --no-default-features \
        --no-run --message-format=json-render-diagnostics > "$out/$side.json"
    binary=$(python3 - "$out/$side.json" <<'PY'
import json, sys
with open(sys.argv[1]) as stream:
    [binary] = [row["executable"] for row in map(json.loads, stream) if row.get("executable")]
print(binary)
PY
)
    cp "$binary" "$out/$side"
    "$out/$side" quota_fixture_covers_all_graphs | grep '1 passed'
    rm -rf "$tree"
    trap - EXIT
done
