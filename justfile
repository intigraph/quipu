# quipu
# Run `just --list` to see available recipes

# Quiet by default to save context; use verbose=true for full output
verbose := "false"

# Default recipe - show available commands
default:
    @just --list

# === Setup ===

# Install pre-commit hooks and verify dependencies
setup:
    pre-commit install
    @echo "Setup complete."

# === Quality ===

# Run all quality checks (pre-push gate)
check:
    pre-commit run --all-files

# Standing source proof; deployment consumers read the single JSON prefix list.
deploy-skip cmd="check":
    @if [ "{{cmd}}" = "check" ]; then python3 scripts/check-deploy-skip-prefixes.py; \
    elif [ "{{cmd}}" = "test" ]; then python3 scripts/test-deploy-skip-prefixes.py; \
    elif [ "{{cmd}}" = "demo" ]; then python3 docs/demos/deploy-skip-prefixes/demo.py; \
    elif [ "{{cmd}}" = "census" ]; then python3 scripts/deploy-skip-census.py; \
    elif [ "{{cmd}}" = "census-test" ]; then python3 scripts/test-deploy-skip-census.py; \
    else echo 'Use: just deploy-skip check|test|demo|census|census-test' >&2; exit 2; fi

# Query performance gate controls (offline; no fixture or server required).
test-query-perf:
    python3 scripts/quipu-query-perf.py self-test
    python3 scripts/ci/test-query-perf.py
    python3 scripts/ci/test-load-string-filters.py



# === Rust ===

# Build the project
build:
    cargo build

# Install the CLI/server pair and the relative qp command name.
install bin_dir="":
    #!/usr/bin/env bash
    set -euo pipefail
    bin={{quote(bin_dir)}}
    root=${QUIPU_INSTALL_ROOT:-${CARGO_INSTALL_ROOT:-$HOME/.local}}
    bin=${bin:-"$root/bin"}
    cargo build --locked --release --features full --bin quipu --bin quipu-server
    target=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
    "$target/release/quipu" install-alias --bin-dir "$bin" --check
    mkdir -p "$bin"
    stage=$(mktemp -d "$bin/.quipu-install.XXXXXX")
    trap 'rm -rf -- "$stage"' EXIT
    install -m 755 "$target/release/quipu" "$stage/quipu"
    install -m 755 "$target/release/quipu-server" "$stage/quipu-server"
    mv -f -- "$stage/quipu" "$bin/quipu"
    mv -f -- "$stage/quipu-server" "$bin/quipu-server"
    "$bin/quipu" install-alias --bin-dir "$bin"

# Build + deploy quipu-server with the fail-loud feature gate. Use THIS, never a
# bare `cargo build`, to ship the server: quipu-server has required-features and
# a plain build silently skips it, shipping a stale binary. Override targets via
# env (INSTALL_TARGETS, SERVICE, HEALTH_URL, BUILD_DIR); NO_DEPLOY=1 to gate only.
deploy-server:
    bash scripts/build-deploy-server.sh

# Run tests
shadow-census mode="test" *args="":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{mode}}" in
        test) python3 -W error::ResourceWarning scripts/test_merge_shadow_census.py ;;
        inspect) python3 scripts/merge-shadow-census.py {{args}} ;;
        *) echo "usage: just shadow-census [test|inspect <snapshot arguments>]" >&2; exit 2 ;;
    esac

test *args="":
    cargo test {{args}}

# Needs `cargo install --locked kani-verifier --version 0.69.0 && cargo kani setup`.
# Pass a harness name to run some of them: `just kani trust::`.
# Prove the label-lattice and authority laws (docs/design/kani-lattice-proofs.md).
kani harness="":
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p target
    filter=()
    if [ -n {{quote(harness)}} ]; then filter=(--harness {{quote(harness)}}); fi
    cargo kani --lib --no-default-features -Z stubbing -Z unstable-options \
        --jobs 4 --output-format terse --harness-timeout 10m "${filter[@]}" 2>&1 | tee target/kani-report.txt
    # A run that found no harness proved nothing.
    grep -Eq '^Complete - [1-9][0-9]* successfully verified harnesses, 0 failures' target/kani-report.txt

# Focused shard diagnostics controls and an explicit offline scale probe.
search-phases command="test":
    @case "{{command}}" in \
        test) cargo test --lib search_parallel::tests::phases && cargo test --lib search_trace:: ;; \
        bench) cargo test --lib large_records_phase_probe -- --ignored --nocapture ;; \
        *) echo 'Use: just search-phases test|bench' >&2; exit 2 ;; \
    esac

# Explicit offline comparison against the frozen pre-change SQLite scan.
vector-scan command:
    #!/usr/bin/env bash
    set -euo pipefail
    case {{quote(command)}} in
        benchmark) cargo test --release --lib vector::scoring::benchmark::paired_sqlite_vector_scan -- --ignored --nocapture ;;
        shared) cargo test --release --no-default-features --lib vector::current_cache::benchmark::baseline_candidate_control -- --ignored --nocapture ;;
        cold) cargo test --release --no-default-features --lib cold_start -- --ignored --nocapture ;;
        neighborhood) cargo test --release --no-default-features --features owl --lib neighborhood_vector_profile -- --ignored --nocapture ;;
        graphs) cargo test --release --no-default-features --lib five_graph_vector_probe -- --ignored --nocapture ;;
        split) cargo test --release --no-default-features --lib scan_phase_split -- --ignored --nocapture ;;
        resolution) cargo test --release --no-default-features --lib resolution_vector_phase -- --ignored --nocapture --test-threads=1 ;;
        *) echo 'Use: just vector-scan benchmark|shared|cold|neighborhood|graphs|split|resolution' >&2; exit 2 ;;
    esac

# Offline replay controls: restart, deduplication, corruption and private files.
test-search-outcome-replay:
    python3 -B scripts/test_search_outcome_replay.py

# Run linter
lint:
    cargo clippy -- -D warnings -A missing-docs

# Format code
fmt:
    cargo fmt


# === Wasm ===

# Browser harness (quipu-qd2/ajz/2l5): just wasm <cmd>
# Commands: check (compile the lib for wasm32), build (harness + JS glue),
# test (Playwright scenarios incl. OPFS reload persistence), bench (the
# wasm half of the §5.5 throughput comparison; pair with the
# wasm_native_baseline example at the same episode count), roundtrip
# (.db interchange: browser export → quipu CLI/sqlite3, browser pack →
# native attach, native .db → browser import).
# Prereqs for build/test/bench: wasm-bindgen-cli matching
# wasm/harness/Cargo.lock, and a `playwright` resolvable from wasm/harness
# (see wasm/harness/README.md).
wasm cmd="check" n="1000":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{cmd}}" in
        check) RUSTFLAGS='--cfg getrandom_backend="wasm_js"' \
               cargo check --target wasm32-unknown-unknown --no-default-features --lib ;;
        explorer-build) cd wasm/explorer && cargo build --locked --release ;;
        explorer-lock) cd wasm/explorer && cargo generate-lockfile --offline ;;
        replica-snapshot-test) just wasm explorer-node && node wasm/explorer/replica-snapshot-test.cjs ;;
        verified-snapshot-test) just wasm explorer-node && node scripts/test-verified-explorer-snapshot.cjs wasm/explorer/pkg-node "${EXPLORER_SNAPSHOT_PACK:?set EXPLORER_SNAPSHOT_PACK to the repository pack}" ;;
        explorer-node) just wasm explorer-build && cd wasm/explorer && \
               target=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])') && \
               wasm-bindgen --target nodejs --out-dir pkg-node \
                   "$target/wasm32-unknown-unknown/release/quipu_wasm_explorer.wasm" ;;
        build) cd wasm/harness && cargo build --release && \
               wasm-bindgen --target web --out-dir www/pkg \
                   target/wasm32-unknown-unknown/release/quipu_wasm_harness.wasm ;;
        test)  just wasm build && cd wasm/harness && node run.mjs ;;
        bench) just wasm build && cd wasm/harness && node bench.mjs {{n}} ;;
        roundtrip) just wasm build && cd wasm/harness && node roundtrip.mjs ;;
        *)     echo "unknown wasm command: {{cmd}} (check|explorer-build|build|test|bench|roundtrip)"; exit 1 ;;
    esac

# === Fixtures ===

# Generate test-fixtures/test-store.db from static assets
seed *args="":
    cargo run --bin seed-fixtures --features dev-tools -- {{args}}

# Serve the test fixture database on localhost:3030
serve-fixtures:
    cargo run --bin quipu-server --features shacl,onnx,server -- --db test-fixtures/test-store.db

# Build the paper PDF (docs/paper/): just paper [clean]
paper cmd="build":
    @if [ "{{ cmd }}" = "build" ]; then \
        cd docs/paper && \
        if command -v tectonic >/dev/null 2>&1; then tectonic main.tex; \
        elif command -v latexmk >/dev/null 2>&1; then latexmk -pdf -interaction=nonstopmode main.tex; \
        elif command -v pdflatex >/dev/null 2>&1; then pdflatex -interaction=nonstopmode main.tex && bibtex main && pdflatex -interaction=nonstopmode main.tex && pdflatex -interaction=nonstopmode main.tex; \
        else echo "no TeX engine found (install tectonic, latexmk, or pdflatex)"; exit 1; fi; \
    elif [ "{{ cmd }}" = "clean" ]; then \
        cd docs/paper && rm -f main.aux main.bbl main.blg main.log main.out main.pdf main.fls main.fdb_latexmk; \
    else echo "unknown paper command '{{ cmd }}' (available: build, clean)"; exit 1; fi

# Build the merge paper PDF (docs/paper-merge/): just paper-merge [clean]
paper-merge cmd="build":
    @if [ "{{ cmd }}" = "build" ]; then \
        cd docs/paper-merge && \
        if command -v tectonic >/dev/null 2>&1; then tectonic main.tex; \
        elif command -v latexmk >/dev/null 2>&1; then latexmk -pdf -interaction=nonstopmode main.tex; \
        elif command -v pdflatex >/dev/null 2>&1; then pdflatex -interaction=nonstopmode main.tex && bibtex main && pdflatex -interaction=nonstopmode main.tex && pdflatex -interaction=nonstopmode main.tex; \
        else echo "no TeX engine found (install tectonic, latexmk, or pdflatex)"; exit 1; fi; \
    elif [ "{{ cmd }}" = "clean" ]; then \
        cd docs/paper-merge && rm -f main.aux main.bbl main.blg main.log main.out main.pdf main.fls main.fdb_latexmk; \
    else echo "unknown paper-merge command '{{ cmd }}' (available: build, clean)"; exit 1; fi

# Run a paper benchmark: census, merge, agent-branches, memory, schema (and their report generators).
# just bench agents [--models fake,claude:<m>,codex:<m>] [--tasks ...] [--trials N] [--seed S]
#   The default model is the scripted `fake` writer: zero spend. A real model
#   spends budget; see benchmark/census/agent/README.md before running one.
bench name *args:
    @if [ "{{ name }}" = "census" ]; then \
        cargo run --quiet --release --example census -- {{ args }}; \
    elif [ "{{ name }}" = "merge-load-build" ]; then \
        cargo build --locked --example merge_load --bin quipu; \
    elif [ "{{ name }}" = "merge" ]; then \
        cargo run --quiet --release --example mergebench --features shacl -- {{ args }}; \
    elif [ "{{ name }}" = "memory" ]; then \
        uv run --project benchmark/memory python benchmark/memory/run.py {{ args }}; \
    elif [ "{{ name }}" = "memory-report" ]; then \
        uv run --project benchmark/memory python benchmark/memory/render.py {{ args }}; \
    elif [ "{{ name }}" = "schema" ]; then \
        cargo run --quiet --release --example shape_e --features shacl -- {{ args }}; \
    elif [ "{{ name }}" = "schema-report" ]; then \
        python3 benchmark/shapes/render.py {{ args }}; \
    elif [ "{{ name }}" = "agent-branches" ]; then \
        python3 benchmark/agent-branches/run.py {{ args }}; \
    elif [ "{{ name }}" = "merge-note" ]; then \
        python3 benchmark/merge-note.py; \
    elif [ "{{ name }}" = "agents" ]; then \
        cargo build --quiet --release --example census && \
        python3 benchmark/census/agent/run_agents.py {{ args }}; \
    else \
        echo "unknown benchmark '{{ name }}' (available: census, merge, agent-branches, agents, memory, memory-report, schema, schema-report, merge-note)"; exit 1; \
    fi

# Load the fictional demo graph and serve the explorer on localhost:3030.
# This is the dataset behind the README screenshot — see examples/demo-graph.
demo name="explorer":
    #!/usr/bin/env bash
    set -euo pipefail
    case {{quote(name)}} in
        writer-lock) cargo run --quiet --locked --no-default-features --example writer_lock_demo ;;
        mini-refresh-cost) cargo test --release --no-default-features --lib refresh_production_copy_cost -- --ignored --nocapture ;;
        comment-cohort) cargo run --quiet --locked --example comment_cohort ;;
        scoped-reads) cargo run --quiet --no-default-features --example scoped_reads ;;
        strict-new) cargo run --quiet --locked --no-default-features --example episode_strict_new ;;
        merge-risk-plan) cargo run --quiet --locked --offline --no-default-features --example merge_risk_plan ;;
        key-identity-guards) cargo run --quiet --locked --no-default-features --example key_identity_guards -- --expect-guards ;;
        ownership-handoff-model) cargo run --quiet --locked --offline --no-default-features --example ownership_handoff_model ;;
        transition-trust-root) cargo run --quiet --locked --offline --no-default-features --example transition_trust_root ;;
        ownership-startup-boundary) cargo run --quiet --locked --offline --no-default-features --example ownership_startup_boundary ;;
        cast-filter) cargo run --quiet --locked --no-default-features --example cast_filter_profile -- examples/cast-filter-profile.rq 6000 ;;
        explorer)
            rm -f /tmp/quipu-demo.db
            cargo run --bin quipu --features shacl -- knot examples/demo-graph/demo.ttl --db /tmp/quipu-demo.db
            cargo run --bin quipu-server --features full -- --db /tmp/quipu-demo.db
            ;;
        *) echo "unknown demo" >&2; exit 2 ;;
    esac

# Re-run the two-store transcript embedded in the Sharing & Federation chapter.
sharing-demo:
    cargo build --bin quipu
    examples/sharing-demo/run.sh --check

# The alignment half: what sharing does NOT move — an opinion about identity.
align-demo:
    cargo build --bin quipu
    examples/align-demo/run.sh --check

# Load the SMAC datalinks tech tree and serve the 3D Datalinks view.
# The graph lives in NeuralAmplifier (scbrown/NeuralAmplifier), which owns and
# regenerates it — point `datalinks` at a checkout rather than vendoring a copy.
# Then open http://localhost:3030/#datalinks
datalinks graph="../NeuralAmplifier/datalinks/thinker/alphax.ttl":
    rm -f /tmp/quipu-datalinks.db
    cargo run --bin quipu --features shacl -- knot {{graph}} --db /tmp/quipu-datalinks.db
    cargo run --bin quipu-server --features full -- --db /tmp/quipu-datalinks.db

# Ingest the sibling repos as code + doc entities, then serve them.
# Produces CodeModule / CodeSymbol / Document / Section against the
# shapes/code-entities.ttl vocabulary, validated on load.
ingest-repos +repos="../quipu ../yupana ../NeuralAmplifier ../thinker":
    ./scripts/ingest-repos.py {{repos}} -o /tmp/quipu-code.ttl
    rm -f /tmp/quipu-code.db
    cargo run --bin quipu --features shacl -- knot /tmp/quipu-code.ttl --db /tmp/quipu-code.db
    cargo run --bin quipu-server --features full -- --db /tmp/quipu-code.db

# === Documentation ===

# Documentation management: just docs <cmd>
# Commands: build, serve, lint, fix, fmt, vale, check

# Stage the 3D Datalinks demo's runtime assets into the book source.
# COPIED, not committed twice: ui/ owns these files and the demo is a second
# deployment of the same module. mdbook copies non-markdown files in src/
# verbatim, so they land at /quipu/datalinks/. Gitignored — regenerate with
# this recipe (`just docs build` runs it for you).
docs-assets:
    ./scripts/stage-datalinks.sh

# Stage the "Explore this repository's graph" page's artifacts (aegis-tpqccc):
# just explorer [release|local]
#
#   release  (default) download the newest release's wasm bundle + repository
#            pack — what the docs workflow does, and the only mode that needs no
#            Rust. Requires `gh`.
#   local    build the wasm from THIS tree and mint a pack from the working
#            copy, for iterating on the page against uncommitted changes.
#            Requires a wasm32 toolchain, a wasm-bindgen-cli matching
#            wasm/explorer/Cargo.lock, and `bobbin` for the pack.
#
# Both write into docs/book/src/explore/, which is gitignored. Serve the built
# book (`just docs build` then a static server over docs/book/book) — the page
# needs a real origin for module workers, so file:// will not do.
explorer mode="release":
    #!/usr/bin/env bash
    set -euo pipefail
    DEST=docs/book/src/explore
    mkdir -p "$DEST/pkg"
    if [ "{{mode}}" = "local" ]; then
        REPO=$PWD
        cd wasm/explorer
        cargo build --release
        TARGET=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
        wasm-bindgen --target web --out-dir "$REPO/$DEST/pkg" \
            "$TARGET/wasm32-unknown-unknown/release/quipu_wasm_explorer.wasm"
        cd "$REPO"
        (cd wasm/explorer/runtime && npm ci --ignore-scripts && node build.mjs && node fetch-model.mjs)
        mkdir -p "$DEST/pkg/runtime"
        cp -R wasm/explorer/runtime/dist/. "$DEST/pkg/runtime/"
        echo "Built the bundle from this tree. Provide a pack yourself, or run"
        echo "  just explorer release   # to fetch the released one"
    else
        TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
        TAG=$(gh release view --json tagName --jq .tagName)
        echo "Staging from release $TAG"
        gh release download "$TAG" --pattern '*-wasm.tar.gz' --dir "$TMP" \
            && tar -C "$TMP" -xzf "$TMP"/*-wasm.tar.gz \
            && find "$TMP" -name 'quipu_wasm_explorer*' -exec cp {} "$DEST/pkg/" \; \
            || echo "warning: $TAG has no wasm bundle yet"
        for RUNTIME in "$TMP"/*-wasm/runtime; do
            if [ -d "$RUNTIME" ]; then cp -R "$RUNTIME" "$DEST/pkg/"; fi
        done
        # Releases cut before the pendant rename named it *-repository.qpack.tar.gz.
        gh release download "$TAG" --pattern '*-repository.pendant.tar.gz' --dir "$TMP" \
            && cp "$TMP"/*-repository.pendant.tar.gz "$DEST/repository.pendant.tar.gz" \
            || { gh release download "$TAG" --pattern '*-repository.qpack.tar.gz' --dir "$TMP" \
                && cp "$TMP"/*-repository.qpack.tar.gz "$DEST/repository.pendant.tar.gz"; } \
            || echo "warning: $TAG has no repository pendant"
    fi
    ls -la "$DEST" "$DEST/pkg"

# Browser acceptance of the built demo, including a damaged-pack control.
docs-demo-test:
    node scripts/smoke-datalinks.cjs

# Map acceptance against the staged real browser engine and repository pack.
explorer-navigation *args:
    node scripts/test-explore-navigation.cjs {{args}}
    node scripts/test-explore-cords.cjs {{args}}

# Staged loader and retry acceptance against the real browser engine.
explorer-loading *args:
    bash scripts/check-explorer-published.test.sh
    node scripts/test-explore-loading.cjs {{args}}

# Presentation acceptance against the same staged browser engine.
explorer-presentation *args:
    node scripts/test-explore-presentation.cjs {{args}}

# Author a canonical demo share from explicit data, shapes and reviewed policy.
docs-data graph shapes policy:
    ./scripts/export-datalinks.sh {{quote(graph)}} {{quote(shapes)}} {{quote(policy)}}

docs cmd="build":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{cmd}}" in
        build)    just docs-assets && mdbook build docs/book ;;
        serve)    just docs-assets && mdbook serve docs/book --open ;;
        lint)     npx markdownlint-cli2 "docs/book/src/**/*.md" "README.md" "CONTRIBUTING.md" ;;
        fix)      npx markdownlint-cli2 --fix "docs/book/src/**/*.md" "README.md" "CONTRIBUTING.md" ;;
        fmt)      npx prettier --write "docs/book/src/**/*.md" --prose-wrap preserve ;;
        vale)     vale docs/book/src/ ;;
        check)    just docs lint && just docs build ;;
        generate) cargo run --locked --features docgen --bin quipu-docgen ;;
        generated-check) cargo run --locked --features docgen --bin quipu-docgen -- --check ;;
        references-test) python3 scripts/test-repository-knowledge.py ;;
        competency-test) python3 scripts/test-repository-share-query.py ;;
        *)        echo "Unknown: {{cmd}}. Try: build serve lint fix fmt vale check generate generated-check references-test" ;;
    esac

# === Public benchmarks ===

# Linux library-consumer identity control; synthetic in-memory stores only.
validator-observation command="embedding" *args="":
    @if [ "{{command}}" = "embedding" ]; then python3 scripts/test-validator-observation-embedding.py {{args}}; else echo 'Use: just validator-observation embedding' >&2; exit 2; fi

# Regenerate the public conformance page and shields badge endpoints from the
# committed ledgers under benchmark/public/results/.
conformance-report:
    python3 benchmark/public/conformance_report.py

# Fast expectation/inventory controls against historical fixtures. CI's
# derive_expected.py also runs the actual pinned suites against its build.
conformance-check:
    python3 benchmark/public/expected_results.py --results-dir benchmark/public/results
    python3 -m unittest discover -s benchmark/public -p 'test_*.py'

# Pinned SHACL 1.2 suite and passing-ID ratchet (see benchmark/public/README.md).
shacl12 command="test" *args:
    @bash scripts/shacl12.sh {{command}} {{args}}

# === Release ===

# Verify the newest CHANGELOG.md section matches git-cliff EXACTLY — no commit
# missing, and none that belongs to another release. Catches both shapes of
# release-plz's commit mis-selection. Run before merging any release-plz PR.
changelog-verify *args:
    ./scripts/verify-changelog.sh {{args}}

# Prove changelog-verify can still fail in BOTH directions. It shipped able to
# fail in only one, and passed a section holding 221 commits against 1 expected.
changelog-verify-test:
    python3 scripts/test_report_untagged_release.py
    python3 scripts/release_commit_guard.py --self-test
    python3 scripts/test_release_commit_guard.py
    ./scripts/test-verify-changelog.sh
    python3 scripts/test_release_window.py
    python3 scripts/test_changelog_history.py
    python3 scripts/test_changelog_scrub.py
    python3 scripts/test_changelog_check_scope.py

# Repository contributor graph: generate, prove the receiver, or build the release share.
contributor cmd="generate" output="/tmp/contributor-knowledge.ttl":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{cmd}}" in
        test) scripts/check-contributor-knowledge.sh ;;
        receiver-test) python3 scripts/test-receiver-decision.py; python3 scripts/test-repository-share-publication.py ;;
        names-test) python3 scripts/test_repository_share_receiver.py ;;
        generate) node scripts/build-contributor-knowledge.mjs . "{{output}}" ;;
        verify) node scripts/verify-contributor-knowledge.mjs "${QUIPU_BIN:?}" "{{output}}" ;;
        pack) scripts/build-repository-share.sh "${QUIPU_BIN:?}" "$(command -v bobbin)" "$PWD" "{{output}}" "$(git rev-parse HEAD)" ;;
        *) echo "unknown contributor command" >&2; exit 2 ;;
    esac

# Native protocol acceptance on temporary stores (no production configuration).
mcp action="test":
    #!/usr/bin/env bash
    set -euo pipefail
    test "{{action}}" = test || { echo 'usage: just mcp test' >&2; exit 2; }
    cargo build --features full --bin quipu --bin quipu-server
    cargo test --features full --lib mcp_transport
    target=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
    timeout 120 python3 scripts/test-native-mcp.py "$target/debug/quipu-server"
    timeout 120 python3 scripts/test-named-graph-recipe.py "$target/debug/quipu-server"

# Judged search evaluation; test is offline and CI-runnable.
search-eval cmd="test" *args="":
    @if [ "{{cmd}}" = "test" ]; then python3 scripts/test_search_eval.py && python3 -B scripts/test_fixed_set_trial.py; \
    elif [ "{{cmd}}" = "fixed-set" ]; then python3 scripts/fixed_set_trial.py {{args}}; \
    elif [ "{{cmd}}" = "run" ]; then python3 scripts/search-eval.py {{args}}; \
    elif [ "{{cmd}}" = "latency" ]; then python3 -B scripts/latency_windows.py {{args}}; \
    elif [ "{{cmd}}" = "latency-test" ]; then python3 -B scripts/test_latency_windows.py; \
    elif [ "{{cmd}}" = "agents" ]; then cargo test --lib agent_search_tests -- --include-ignored --nocapture; \
    elif [ "{{cmd}}" = "admission" ]; then \
        QUIPU_ADMISSION_REPLAY="{{args}}" cargo test --lib -q judged_admission_replay -- --ignored --nocapture; \
    else echo "unknown search-eval command: {{cmd}}" >&2; exit 1; fi

# Scratch follower: actual start, 100 reads, write refusals, lag and no DB writes.
replica-test server cli:
    python3 scripts/test-replica-server.py {{quote(server)}} {{quote(cli)}}

# Scratch-only process isolation and failure controls using owned binary copies.
read-process-test server cli:
    python3 scripts/test-read-process-pool.py {{quote(server)}} {{quote(cli)}}

# Verify the standalone installer using private release fixtures.
installer-check:
    sh -n install.sh
    python3 scripts/test-install-release.py

# Typed Python REST + JavaScript/WASM SPARQL builder controls.
clients action="test":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{action}}" in
        package) uv build python ;;
        types) npx --yes --ignore-scripts --package typescript@5.9.3 tsc --noEmit --strict --target ES2022 --module NodeNext --moduleResolution NodeNext tests/query-builder-types.mts ;;
        fmt) ruff format python/quipu_client python/tests/builder_cases.py python/tests/test_sparql.py ;;
        check) cargo check --locked --no-default-features --all-targets ;;
        lint) cargo clippy --locked --no-default-features --all-targets -- -D warnings -A missing-docs ;;
        test) python3 -m pytest python/tests -q
              node --test tests/query-builder.test.mjs
              cargo test --locked --no-default-features --test query_builder
              cargo test --locked --no-default-features --lib bindings::tests ;;
        *) echo 'Use: just clients package|types|fmt|check|lint|test' >&2; exit 2 ;;
    esac

# Focused stack prime contract checks (runtime tests use the crew HOME guard).
prime action="test":
    #!/usr/bin/env bash
    set -euo pipefail
    case {{quote(action)}} in
        check) cargo check --locked --no-default-features --features shacl --all-targets ;;
        test) cargo test --locked --no-default-features --features shacl --bin quipu cli_prime:: && cargo test --locked --no-default-features --features shacl --test prime_cli --test prime_sync ;;
        *) echo 'Use: just prime check|test' >&2; exit 2 ;;
    esac

# Qualify the published shared signing dependency and its nested consumer locks.
signing command:
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{command}}" in
        locks)
            for manifest in Cargo.toml bindings/python/Cargo.toml wasm/explorer/Cargo.toml wasm/harness/Cargo.toml; do
                cargo update --workspace --manifest-path "$manifest"
            done ;;
        package-controls) python3 scripts/ci/test_signing_package.py ;;
        *) echo "usage: just signing locks|package-controls" >&2; exit 2 ;;
    esac

# Offline PR-runner budget policy and mutation controls.
ci-pr-budget command:
    #!/usr/bin/env bash
    set -euo pipefail
    case {{quote(command)}} in
        check) python3 scripts/check-pr-runner-budget.py ;;
        test) python3 scripts/test-pr-runner-budget.py ;;
        *) echo 'usage: just ci-pr-budget check|test' >&2; exit 2 ;;
    esac

# Synthetic directional relationship projection and read bounds.
one-hop:
    python3 scripts/ci/test-one-hop.py

# Offline pendant neighborhood display controls (no build or service access).
pendant-graph:
    python3 scripts/ci/test-pendant-graph.py

# Offline workflow topology, release guards and native Actions syntax.
ci command="test":
    #!/usr/bin/env bash
    set -euo pipefail
    case {{quote(command)}} in
        test)
            python3 scripts/test_release_pr_refresh.py
            python3 scripts/test_arm_release_pr.py
            python3 scripts/test-windows-release.py
            python3 scripts/test-apt-dispatch.py
            python3 scripts/test_ci_fanout.py
            python3 scripts/test_release_ci_gate.py
            python3 scripts/test_release_ci_gate_controls.py
            python3 scripts/test_python_wheel_platforms.py
            python3 scripts/check-wasm-workflow-shared.py
            # The budget control validates queue:max; actionlint does not yet parse it.
            python3 scripts/check-pr-runner-budget.py
            actionlint -shellcheck= -ignore '^unexpected key "queue" for "concurrency" section' .github/workflows/*.yml
            ;;
        demo) python3 docs/demos/ci-fanout/compare.py ;;
        binding-sync) python3 scripts/test_sync_python_binding.py ;;
        release-refresh)
            python3 scripts/test_sync_python_binding.py
            python3 scripts/test_release_pr_refresh.py
            python3 scripts/test_arm_release_pr.py
            python3 scripts/test_release_schedule.py
            python3 scripts/test_release_ci_gate.py
            actionlint -shellcheck= .github/workflows/release-pr-daily.yml .github/workflows/release.yml
            ;;
        *) echo 'usage: just ci test|demo' >&2; exit 2 ;;
    esac

# Breaking-change records, generated corrections and read-only doctor plans.
breaking command="test" *args:
    python3 -B scripts/breaking-changes.py {{quote(command)}} {{args}}
