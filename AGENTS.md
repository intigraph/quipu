# quipu - Agent Instructions

## Project Overview

AI-native knowledge graph with strict ontology enforcement — Bobbin's knowledge module

## Conventions

### Query Quipu before repository-wide discovery

Use configured Quipu MCP tools first for semantic context, SPARQL, stored
queries, and guarded writes. Use the native `quipu` CLI second when operating on
a local database. Raw HTTP is the fallback, with request shapes and
authentication in `docs/book/src/reference/rest-api.md`; do not invent an
endpoint from an MCP tool name.

For scoped knowledge, preserve Quipu's dataset semantics: ROOT is the default;
named graphs and datasets are selected explicitly with `FROM` / `FROM NAMED` or
the query `graph` field. Do not replace an explicit application or tenant
dataset with an accidental all-graph query.

- **Always use `just` instead of raw commands.** The justfile is configured with quiet output by default to save context — you only see errors and warnings.
- **Prefer subcommands over separate recipes.** Group related operations under a single recipe with a subcommand argument (e.g., `just docs build`, `just docs lint`) rather than creating separate top-level recipes (e.g., `just docs-build`, `just docs-lint`).
- **Keep source files small.** `scripts/check-file-size.sh` warns at 400 lines
  and fails at 500 (tests exempt). It is a **ratchet**: files already over the
  limit are grandfathered in `.file-size-baseline` at their current size and may
  shrink freely, but growing past that size fails. A new file over 500 fails
  outright. When a baselined file shrinks, run
  `scripts/check-file-size.sh --update-baseline` and commit — it never loosens
  an entry.

## Build Commands

```bash
just --list          # Show available commands
just setup           # Install pre-commit hooks
just check           # Run all quality checks
```

For verbose output when debugging:

```bash
just check verbose=true
```

## Documentation Commands

```bash
just docs build      # Build the book
just docs serve      # Serve locally with hot reload
just docs lint       # Lint markdown files
just docs check      # Full docs quality gate
```

## Quality Requirements

### Before Every Push

For code or mixed changes, you MUST run and pass the full quality gate before
pushing:

```bash
just check
```

This runs all pre-commit hooks including:

- Trailing whitespace and EOF checks
- YAML/JSON validation
- Merge conflict detection
- Markdown linting
**Do NOT push if any check fails.** Fix the issues and re-run.

For a docs-only diff restricted to `docs/**` and `*.md`, with no code,
configuration, generated executable assets or other behavior changes, run
`pre-commit run --files <all changed files>` and `just docs check` locally.
No Cargo build is required for that diff. The full native CI remains required
before landing through the normal queue. A mixed or code diff still requires
`just check`; this exception does not waive a failed applicable check, branch
protection, queue order or deployment holds.

### Test Requirements

- All existing tests must pass before pushing
- New functionality must include corresponding tests
- Tests are part of the `just check` quality gate
- **A test that spawns a binary must be gated on that binary's
  `required-features`.** Any file under `tests/` that uses
  `env!("CARGO_BIN_EXE_quipu")` must start with `#![cfg(feature = "shacl")]`
  (`quipu-server` needs `#![cfg(all(feature = "shacl", feature = "onnx",
  feature = "server"))]`), as `tests/pack_cli.rs` does. CI's `Test (default)`
  job builds with `--no-default-features`, so the binary is absent there, and
  `tests/cli_test_feature_gates.rs` fails the run. A leftover binary in your
  local `target/` hides the failure, so check before pushing with
  `cargo test --no-default-features --test cli_test_feature_gates`. It reads
  files only and needs no feature build. See `CONTRIBUTING.md` § Testing.

### Documentation Requirements

- User-facing changes MUST include documentation updates
- Run `just docs build` to verify the book builds cleanly
- Run `just docs check` to verify linting passes
- Update README.md if the change affects quick-start or usage

## Git Workflow — trunk-based, straight to `main`

**Work on `main` and push to `main`.** Do not create feature branches, and do
not open pull requests, unless you are explicitly asked for one. Stated by
Stiwi, 2026-08-18.

```bash
git pull --rebase origin main     # before starting, and again before pushing
# ... work, with `just check` green ...
git add -A && git commit && git push origin main
```

**What this costs, stated plainly, because the cost is the reason the rules
below exist.** There is no review step between a commit and the history
everyone else pulls, so **the quality gates are the only gate**. A red `main`
is immediately everyone's problem and there is no pull request standing
between you and it.

- **Run the gates before every push, not once at session end.** Use `just check`
  or the docs-only gate defined above.
  The pre-push gate this file specifies is not advisory here; it is the
  entire safety net.
- **Never force-push `main`.** If a push is rejected the remote has work you do
  not have; `git pull --rebase` and resolve it. A force-push discards someone
  else's commits silently, which is exactly the failure that has no undo.
- **Prefer small complete commits to one large end-of-session commit.** Each
  one lands live, so each one has to stand on its own.
- **Work that cannot pass the gates does not get pushed.** There is no branch
  to park it on — finish it, or leave it uncommitted and say so at handoff.

**On the managed "Agent Context Profiles" block below.** It sets a
Conservative default that forbids commits and pushes without explicit
instruction, and its Session Completion steps say to report proposed commands
and wait for approval. **Where that block and this section disagree, this
section governs** — the standing instruction above IS the explicit authority
that block asks for, given once so it does not have to be re-granted every
session. Everything else in that block still holds: an active "do not commit"
or "do not push" from the current user still wins, and a blocked push is still
reported with its exact command and error rather than worked around.

## Landing the Plane (Session Completion)

**When ending a work session**, complete ALL steps below. Work is NOT complete until `git push` succeeds.

1. **Run quality gates** — `just check` or the docs-only gate above must pass
2. **Build docs** — `just docs build` must succeed (if docs changed)
3. **Commit and push**:

   ```bash
   git add <files>
   git commit -m "<type>: <description>"
   git push
   ```

4. **Verify** — All changes committed AND pushed

**CRITICAL RULES:**

- Work is NOT complete until `git push` succeeds
- NEVER stop before pushing — that leaves work stranded locally
- NEVER say "ready to push when you are" — YOU must push
- If push fails, resolve and retry until it succeeds

## Beads: no tracker in a fresh checkout

**Do not run `bd init` here, and do not create a Dolt database.**

`.beads/` is not part of the public source tree: `.gitignore` excludes it and
`git ls-tree HEAD .beads` is empty. A fresh clone therefore has no
`.beads/metadata.json`, no `.beads/issues.jsonl` and no Dolt store, and the
remote carries no `refs/dolt/*` to hydrate one from. `CLAUDE.md` and
`GEMINI.md` are symlinks to this file, so the same rules apply to every agent.

What that means in practice:

- **Fresh checkout (the default).** There is no in-repo tracker. `bd` reports
  "no beads database found" and cannot read or write anything, and
  `scripts/beads-jsonl.py` has no file to operate on. Track work wherever the
  operator or orchestrator directs; do not create `.beads/` to satisfy the
  managed blocks below.
- **A local `.beads/` you were given.** Some maintainer workspaces keep a
  local, untracked `.beads/issues.jsonl`. When it exists and no Dolt store
  exists, that JSONL file is the tracker, not an export of one. `bd` 1.2.2
  still refuses to operate without a database, including with `no-db: true`
  in `.beads/config.yaml`, and `bd init` would mint a second identity
  alongside any `project_id` already in `.beads/metadata.json`. Edit it only
  through the script:

  ```bash
  scripts/beads-jsonl.py list [--status open]
  scripts/beads-jsonl.py create "Title" [--description ...] [--priority 3]
  scripts/beads-jsonl.py close <id> --reason "..."
  scripts/beads-jsonl.py note  <id> --text   "..."
  ```

  It refuses any write that loses information — a record disappearing, a
  closed issue reopening, notes or comments shrinking — because the file has
  no schema enforcement. `note` appends and never replaces. It writes with
  `json.dumps` defaults, so a one-record edit is a one-line diff rather than a
  whole-file reformat. Because `.beads/` is ignored, these edits stay local and
  are never committed.

**On the managed blocks below.** The `BEGIN BEADS INTEGRATION` and
`BEGIN BEADS CODEX SETUP` blocks are generated by `bd setup`; edit them only by
regenerating, never by hand. They describe a Dolt-backed tracker with
`refs/dolt/data` sync and call hand-editing the JSONL an anti-pattern. That
guidance applies only *when a Dolt store exists*. In a fresh checkout it does
not apply at all, and with only a local JSONL file this section governs. The
sibling repos scbrown/bobbin and scbrown/camayoc carry the same script.

<!-- BEGIN BEADS INTEGRATION v:1 profile:minimal hash:46cd31e7 -->
## Beads Issue Tracker

This project uses **bd (beads)** for issue tracking. Run `bd prime` to see full workflow context and commands.

### Quick Reference

```bash
bd ready              # Find available work
bd show <id>          # View issue details
bd update <id> --claim  # Claim work
bd close <id>         # Complete work
```

### Rules

- Use `bd` for ALL task tracking — do NOT use TodoWrite, TaskCreate, or markdown TODO lists
- Run `bd prime` for detailed command reference and session close protocol
- Use `bd remember` for persistent knowledge — do NOT use MEMORY.md files

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See <https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md> for details and anti-patterns.

## Agent Context Profiles

The managed Beads block is task-tracking guidance, not permission to override repository, user, or orchestrator instructions.

- **Conservative (default)**: Use `bd` for task tracking. Do not run git commits, git pushes, or Dolt remote sync unless explicitly asked. At handoff, report changed files, validation, and suggested next commands.
- **Minimal**: Keep tool instruction files as pointers to `bd prime`; use the same conservative git policy unless active instructions say otherwise.
- **Team-maintainer**: Only when the repository explicitly opts in, agents may close beads, run quality gates, commit, and push as part of session close. A current "do not commit" or "do not push" instruction still wins.

## Session Completion

This protocol applies when ending a Beads implementation workflow. It is subordinate to explicit user, repository, and orchestrator instructions.

1. **File issues for remaining work** - Create beads for anything that needs follow-up
2. **Run quality gates** (if code changed) - Tests, linters, builds
3. **Update issue status** - Close finished work, update in-progress items
4. **Handle git/sync by active profile**:

   ```bash
   # Conservative/minimal/default: report status and proposed commands; wait for approval.
   git status

   # Team-maintainer opt-in only, unless current instructions forbid it:
   git pull --rebase
   bd dolt push
   git push
   git status
   ```

5. **Hand off** - Summarize changes, validation, issue status, and any blocked sync/commit/push step

**Critical rules:**

- Explicit user or orchestrator instructions override this Beads block.
- Do not commit or push without clear authority from the active profile or the current user request.
- If a required sync or push is blocked, stop and report the exact command and error.
<!-- END BEADS INTEGRATION -->

<!-- BEGIN BEADS CODEX SETUP: generated by bd setup codex -->
## Beads Issue Tracker (codex)

Use Beads (`bd`) for durable task tracking in repositories that include it. Use the `beads` skill at `.agents/skills/beads/SKILL.md` (project install) or `~/.agents/skills/beads/SKILL.md` (global install) for Beads workflow guidance, then use the `bd` CLI for issue operations.

### Quick Reference

```bash
bd ready                # Find available work
bd show <id>            # View issue details
bd update <id> --claim  # Claim work
bd close <id>           # Complete work
bd prime                # Refresh Beads context
```

### Rules

- Use `bd` for all task tracking; do not create markdown TODO lists.
- Run `bd prime` when Beads context is missing or stale. Codex 0.129.0+ can load Beads context automatically through native hooks; use `/hooks` to inspect or toggle them.
- Keep persistent project memory in Beads via `bd remember`; do not create ad hoc memory files.

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See <https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md> for details and anti-patterns.
<!-- END BEADS CODEX SETUP -->

## Generated changelog

Ordinary PRs must not edit `CHANGELOG.md`. Use a conventional PR title
(`type(scope): description`); git-cliff generates entries on the release PR.
For immutable nonconventional history, add an exact subject correction to
`cliff.toml`. Breaking changes require versioned records under `releases/`;
`just breaking render --check` verifies the generated correction links.
