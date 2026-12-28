# Your first contribution

This page is for someone outside the project who wants to land a first change in
[intigraph/quipu](https://github.com/intigraph/quipu). It gives the steps, one
change not to start with, and what the project does not yet provide. The rules are in
[CONTRIBUTING.md](https://github.com/intigraph/quipu/blob/main/CONTRIBUTING.md).

## From fork to pull request

1. **Say what you plan to do.** Open a
   [discussion](https://github.com/intigraph/quipu/discussions) or an
   [issue](https://github.com/intigraph/quipu/issues) before any change to
   behavior. The [docs map](../docs-map.md) lists the design notes; check whether
   one already covers your idea.
2. **Fork the repository and make a branch.** You need Git, a Rust toolchain,
   Python 3, [just](https://github.com/casey/just) and
   [pre-commit](https://pre-commit.com/). Docs also need Node.js, `mdbook` and
   `mdbook-mermaid`. Run `just setup` once.
3. **Make one focused change.** New behavior needs a test. A change that users can
   see needs an update under `docs/book/src/`.
4. **Run the checks for your change:**

   | Change | Run |
   |---|---|
   | Documentation only | `pre-commit run --files <changed files>` and `just docs check` |
   | Code, or a mix | `just check`, `just test` and `just lint` |

5. **Open a pull request against `main`.** Title it `type(scope): description`, for
   example `docs(reference): fix a broken link`. Leave `CHANGELOG.md` alone; it
   is generated. A maintainer reviews the change, and CI must pass.

`AGENTS.md` tells agents to push straight to `main`. That applies to maintainers'
own agents. If you use a coding agent, tell it to work on your fork.

## Not a first change: groups for read grants

A [read grant](scoped-reads.md) names one exact principal. Adding group
membership may look like a small change, but Quipu
[has no users, groups or roles](../concepts/security-and-access.md#limiting-what-an-agent-can-read)
and leaves them to an external system. Please don't start a pull request for this.
To limit what an agent can read, give it a store that holds only what it needs.

## What is still missing

As of 2026-12-24, a first-time contributor will run into these gaps:

- `CONTRIBUTING.md` does not describe the fork and pull request steps, or how to
  propose a change. It does not link the design notes or list Rust as a
  prerequisite.
- Its section on re-deriving conformance ledgers is out of date. CI no longer has
  the check it names, and the workflow it runs now needs a release tag. Skip that
  chore; the
  [benchmark README](https://github.com/intigraph/quipu/blob/main/benchmark/public/README.md)
  describes the current process.
- The `good first issue` and `help wanted` labels exist, but no open issue has
  either.
- No starter task is named at present.
- There are no issue templates, no code of conduct, and no security policy that
  says how to report a vulnerability in private.
