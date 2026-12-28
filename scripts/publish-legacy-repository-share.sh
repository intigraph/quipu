#!/usr/bin/env bash
# Trusted-host producer. Its environment and working directory are private.
set -euo pipefail
umask 077

if [[ $# != 6 || ( $1 != --prepare && $1 != --publish ) ]]; then
    echo "usage: $0 <--prepare|--publish> <tag> <quipu-bin> <index-adapter> <source-repo> <new-output-dir>" >&2
    exit 2
fi
MODE=$1
TAG=$2
QUIPU_BIN=$(readlink -f "$3")
ADAPTER=$(readlink -f "$4")
SOURCE=$(readlink -f "$5")
OUTPUT=$6
[[ "$TAG" =~ ^quipu-ai-v[0-9]+\.[0-9]+\.[0-9]+([.-][a-zA-Z0-9.-]+)?$ ]] || exit 2
# The adapter owner pins the indexer binary; this producer never sees that file.
INDEXER_SHA256=${QUIPU_SHARE_INDEXER_SHA256:-}
if [[ ! "$INDEXER_SHA256" =~ ^[0-9a-f]{64}$ ]]; then
    echo 'QUIPU_SHARE_INDEXER_SHA256 must be the 64 lowercase hex character SHA-256 of the indexer binary that the adapter runs' >&2
    exit 2
fi
test ! -e "$OUTPUT" || { echo 'output already exists' >&2; exit 2; }
REVISION=$(git -C "$SOURCE" rev-parse HEAD)
test "$REVISION" = "$(git -C "$SOURCE" rev-parse "refs/tags/$TAG^{commit}")"
test -z "$(git -C "$SOURCE" status --porcelain --untracked-files=no)"

PRIVATE=$(mktemp -d "$(dirname "$OUTPUT")/.quipu-publisher.XXXXXX")
trap 'rm -rf "$PRIVATE"' EXIT
# Keep private decision evidence outside the temporary packaging subtree.
export QUIPU_SHARE_IMPORT_RECEIPT=${QUIPU_SHARE_IMPORT_RECEIPT:-"${OUTPUT}.receiver-import-decision.json"}
# Keep the deployed --prepare interface, but use the qualified builder and
# flat, allowlisted package contract rather than the pre-recipe shell builder.
python3 "$SOURCE/scripts/build-repository-share.py" \
    "$REVISION" "$SOURCE" "$SOURCE" "$QUIPU_BIN" "$ADAPTER" "$PRIVATE/share"
mkdir "$PRIVATE/artifacts"
PACK="quipu-${TAG}-repository.pendant.tar.gz"
python3 - "$SOURCE" "$PRIVATE/share" "$PRIVATE/artifacts/$PACK" <<'PACKAGE'
import importlib.util
import sys
from pathlib import Path
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("publisher", Path(sys.argv[1]) / "scripts/publish_repository_share.py")
publisher = importlib.util.module_from_spec(spec)
spec.loader.exec_module(publisher)
publisher.package(Path(sys.argv[2]), Path(sys.argv[3]))
PACKAGE
(cd "$PRIVATE/artifacts" && sha256sum "$PACK" > "$PACK.sha256")
python3 - "$PRIVATE/artifacts/$PACK" "$QUIPU_BIN" "$REVISION" "$TAG" "$ADAPTER" "$INDEXER_SHA256" <<'PY'
import datetime
import hashlib
import json
from pathlib import Path
import sys

pack, binary = map(Path, sys.argv[1:3])
proof = {
    "schema": "quipu.repository-share-producer/v1",
    "source_repository": "scbrown/quipu",
    "source_revision": sys.argv[3],
    "release_tag": sys.argv[4],
    "archive_sha256": hashlib.sha256(pack.read_bytes()).hexdigest(),
    "quipu_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
    "engine_source_revision": sys.argv[3],
    "adapter_sha256": hashlib.sha256(Path(sys.argv[5]).read_bytes()).hexdigest(),
    "indexer_sha256": sys.argv[6],
    "quipu_server_sha256": hashlib.sha256(binary.with_name("quipu-server").read_bytes()).hexdigest(),
    "destination": "outward",
    "verified_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
}
pack.with_name(pack.name + ".provenance.json").write_text(json.dumps(proof, indent=2) + "\n")
PY
# DEPRECATED ALIAS, ONE RELEASE (aegis-fxpbys.3). Every release cut before the
# pendant rename published this asset as *-repository.qpack.tar.gz, and older
# docs builds and scripts download it by that name. Publish byte-identical
# copies under the old name for one release, then drop this block.
LEGACY="quipu-${TAG}-repository.qpack.tar.gz"
cp "$PRIVATE/artifacts/$PACK" "$PRIVATE/artifacts/$LEGACY"
(cd "$PRIVATE/artifacts" && sha256sum "$LEGACY" > "$LEGACY.sha256")
cp "$PRIVATE/artifacts/$PACK.provenance.json" "$PRIVATE/artifacts/$LEGACY.provenance.json"
mv -T "$PRIVATE/artifacts" "$OUTPUT"
if [[ "$MODE" == --publish ]]; then
    # Explicit filenames only: neither source/index nor catalogue nor private
    # diagnostics can enter the release upload. Never replace an existing pack.
    gh release upload "$TAG" --repo scbrown/quipu \
        "$OUTPUT/$PACK" "$OUTPUT/$PACK.sha256" "$OUTPUT/$PACK.provenance.json" \
        "$OUTPUT/$LEGACY" "$OUTPUT/$LEGACY.sha256" "$OUTPUT/$LEGACY.provenance.json"
fi
