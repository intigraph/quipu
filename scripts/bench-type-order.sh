#!/usr/bin/env bash
# Time examples/type_order_bench.rs on several revisions and print one
# Markdown table: rows and median milliseconds per case.
#
#   scripts/bench-type-order.sh [REVISION...]
#
# Without arguments: before the selectivity order, with it, and HEAD.
# NODES (default 3000) and RUNS (default 21) set the fixture and the sample.
# Each revision is built in its own temporary worktree with the example of the
# current checkout, so every revision runs the same fixture and queries.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
example="$root/examples/type_order_bench.rs"
if [ "$#" -eq 0 ]; then
    set -- 994e04dde^ 994e04dde HEAD
fi

work=$(mktemp -d)
cleanup() {
    for tree in "$work"/tree-*; do
        [ -d "$tree" ] && git -C "$root" worktree remove --force "$tree"
    done
    rm -rf "$work"
}
trap cleanup EXIT

n=0
for revision in "$@"; do
    sha=$(git -C "$root" rev-parse --verify "$revision^{commit}")
    tree="$work/tree-$n"
    git -C "$root" worktree add --quiet --detach "$tree" "$sha"
    cp "$example" "$tree/examples/type_order_bench.rs"
    (cd "$tree" && CARGO_TARGET_DIR="$work/target" \
        cargo run --quiet --release --example type_order_bench -- \
        "${NODES:-3000}" "${RUNS:-21}") >"$work/result-$n"
    n=$((n + 1))
done

python3 - "$work" "$@" <<'PY'
import pathlib
import sys

work, revisions = pathlib.Path(sys.argv[1]), sys.argv[2:]
columns = []
for n, _ in enumerate(revisions):
    lines = (work / f"result-{n}").read_text().splitlines()
    columns.append([line.split("\t") for line in lines])
print("| case | rows | " + " | ".join(f"{r} (ms)" for r in revisions) + " |")
print("|---|---|" + "---|" * len(revisions))
for cells in zip(*columns, strict=True):
    rows = {(name, count) for name, count, _ in cells}
    if len(rows) != 1:
        sys.exit(f"the revisions disagree on the rows: {cells}")
    name, count = rows.pop()
    print(f"| {name} | {count} | " + " | ".join(c[2] for c in cells) + " |")
PY
