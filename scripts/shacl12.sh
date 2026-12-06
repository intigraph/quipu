#!/usr/bin/env bash
set -euo pipefail
command=${1:-test}
shift || true
case "$command" in
  test)
    python3 -m unittest discover -s benchmark/public -p 'test_shacl12*.py'
    ;;
  build)
    cargo build --locked --no-default-features --features shacl,dev-tools --bin quipu-shacl-conformance
    ;;
  checkout)
    suite=${1:-target/shacl12-suite}
    revision=$(python3 -c 'import sys; sys.path.insert(0,"benchmark/public"); import shacl12; print(shacl12.SUITE_REVISION)')
    git clone --quiet --filter=blob:none --no-checkout https://github.com/w3c/data-shapes "$suite"
    git -C "$suite" sparse-checkout set shacl12-test-suite
    git -C "$suite" checkout --quiet "$revision"
    ;;
  measure)
    suite=${1:-target/shacl12-suite}
    output=${2:-target/shacl12-results.json}
    target=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
    python3 benchmark/public/shacl12.py --suite "$suite/shacl12-test-suite/tests" \
      --adapter "$target/debug/quipu-shacl-conformance" --revision "$(git rev-parse HEAD)" \
      --output "$output" --earl "${output%.json}.ttl" --batch-only --jobs 2 --timeout 30
    ;;
  check|update|control)
    python3 benchmark/public/shacl12_ratchet.py "$command" "$@"
    ;;
  *) echo "usage: just shacl12 test|build|checkout|measure|check|update|control" >&2; exit 2 ;;
esac
