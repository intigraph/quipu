# Seeds 0.44.10 routed-store probe

## Reproduction

Use Quipu 0.19.28 from main at
`3506d1297f5958d9f787336013b0e61029233152` (both CLI and server)
and the release build of Seeds with `native,shacl` from
`seeds-ai-v0.44.10`, peeled commit
`ee5f9c3e082c94d2b077f8e40ee1f682fb7c1a0a`.
The packaged client reports a null commit. The release tag supplies
its source identity. Check the versions and tag before running.

Use a quiet slot, no concurrent builds, and a disposable directory on
a volume with 20 GiB free. From the repository root, with both Quipu
binaries in the same directory on PATH and Python 3.11 or later:

```sh
quipu --version
quipu-server --version
sd version --json
git ls-remote --tags --sort=-v:refname https://github.com/intigraph/seeds.git \
  'seeds-ai-v*' | head -2
mkdir .lab
probe=docs/probes/seeds-routed-lab
env -i PATH="$PATH" TMPDIR="$PWD/.lab" HOME="$PWD/.lab" \
  just --command python3 -B "$probe/acceptance.py" --current \
  --binaries "$(dirname "$(command -v quipu)")" --seeds-client "$(command -v sd)" \
  --seeds-sha ee5f9c3e082c94d2b077f8e40ee1f682fb7c1a0a \
  --quipu-sha 3506d1297f5958d9f787336013b0e61029233152 \
  --output .lab/run.json
just --command python3 -B "$probe/evidence.py" .lab/run.json
```

The first command that runs the lab records measurements even when parity
fails. The evidence checker exits 1 on failed checks. Add `--matrix-only`
to the harness for an untimed diagnostic. The lab uses loopback servers,
generated fixture credentials and synthetic records. The harness stops
its servers and removes the temporary stores on exit.

## Reading the evidence

The control keeps everything in one store. With `central_reads` enabled,
the routed server keeps ROOT in the legacy file and the project, ephemeral,
provenance and associated archive and operations graphs together in the
Seeds owner file. Standard operations use the central endpoints. The named
reader is registered with both read paths. For owner history and the
additional profile pin checks, the routed client uses
`SEEDS_GRAPH_SET_PROFILE` and the named reader as its primary token.

Matrix entries index the zero-based `commands` and `requests` arrays.
Each pair puts legacy first. Race commands are grouped by server in
completion order. JSON comparisons retain revisions and array order,
normalize the lab URL, clock fields and physical transaction numbers,
and compare racing actors by winner and loser. History separately requires
the routed owner and epoch, increasing transactions, and revisions 1–8.
Stored project triples are compared as unordered sets with clock values
normalized, including the creation time embedded in dependency origins.
Raw replies retain those values. Neither metadata nor status equality
alone proves that the other graphs have identical contents.
