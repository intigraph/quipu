"""Build from approved local inputs or launch a verified, unpacked skill."""

import hashlib
import json
from pathlib import Path
import re
import sys
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parent
SOURCES = ("pendant.py", "record.py", "snapshot.py")
WHEELS = ("rdflib-7.4.0-py3-none-any.whl", "pyparsing-3.3.2-py3-none-any.whl")
WRITE = {"quipu", "policy", "policy_shapes"}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def verified(path, pin):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or linked {path.name}")
    data = path.read_bytes()
    if digest(data) != pin:
        raise ValueError(f"{path.name} checksum mismatch")
    return data


def pins(path, pin):
    def unique(pairs):
        if len(dict(pairs)) != len(pairs):
            raise ValueError("duplicate pin")
        return dict(pairs)

    lock = json.loads(verified(path, pin), object_pairs_hook=unique)
    required = set(WHEELS) | set(SOURCES)
    if set(lock) not in (required, required | WRITE):
        raise ValueError("expected complete source and wheel pins and optional complete write pins")
    if not all(re.fullmatch("[0-9a-f]{64}", value) for value in lock.values()):
        raise ValueError("invalid SHA-256 pin")
    return lock


def wheels(directory, lock):
    for name in WHEELS:
        data = verified(directory / name, lock[name])
        yield name, data


def build(inputs, pin, output):
    lock = pins(inputs / "pins.json", pin)
    files = dict(wheels(inputs, lock))
    for name in SOURCES:
        files[name] = verified(ROOT / name, lock[name])
    for name in ("offline.py", "SKILL.md"):
        files[name] = (ROOT / name).read_bytes()
    files["pins.json"] = verified(inputs / "pins.json", pin)
    with zipfile.ZipFile(output, "x") as archive:
        for name, data in sorted(files.items()):
            archive.writestr(zipfile.ZipInfo("carry-a-pendant/" + name), data)
    print(digest(output.read_bytes()))


def launch(pin, argv):
    lock = pins(ROOT / "pins.json", pin)
    if argv[0] == "record" and not WRITE <= lock.keys():
        raise ValueError("read-only bundle")
    with tempfile.TemporaryDirectory() as directory:
        # Import only private copies of the exact bytes checked above.
        paths = []
        for name, data in wheels(ROOT, lock):
            path = Path(directory) / name
            path.write_bytes(data)
            paths.append(str(path))
        for name in SOURCES:
            (Path(directory) / name).write_bytes(verified(ROOT / name, lock[name]))
        sys.path.extend([directory, *paths])
        if argv[0] == "record":
            import record
            record.main(argv[1:], lock)
        else:
            import pendant
            pendant.main(argv)


if __name__ == "__main__":
    if not (sys.flags.isolated and sys.flags.no_site and sys.version_info >= (3, 11)):
        sys.exit("requires trusted Python 3.11+ with -IS")
    try:
        if len(sys.argv) == 5 and sys.argv[1] == "build":
            build(Path(sys.argv[2]), sys.argv[3], Path(sys.argv[4]))
        elif len(sys.argv) >= 4 and sys.argv[1] == "run":
            launch(sys.argv[2], sys.argv[3:])
        else:
            sys.exit("expected build INPUTS PIN OUTPUT or run PIN COMMAND ...")
    except Exception as error:
        sys.exit(f"refused: {error}")
