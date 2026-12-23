"""Copy an existing Quipu TOML file without replacing either installation."""

import argparse
import os
from pathlib import Path
import tempfile
import tomllib


def migrate(source, directory):
    data = source.read_bytes()
    if not isinstance(tomllib.loads(data.decode()).get("quipu"), dict):
        raise ValueError("source must have a [quipu] table")
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    destination = directory / "config.toml"
    with tempfile.NamedTemporaryFile(dir=directory) as staged:
        staged.write(data)
        staged.flush()
        os.fsync(staged.fileno())
        os.link(staged.name, destination)
    return destination


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    scope = parser.add_mutually_exclusive_group(required=True)
    scope.add_argument("--project", type=Path, metavar="SOURCE")
    scope.add_argument("--home", type=Path, metavar="SOURCE")
    args = parser.parse_args()
    try:
        if args.project:
            print(migrate(args.project, Path.cwd() / ".quipu"))
        else:
            print(migrate(args.home, Path.home() / ".config/quipu"))
    except (OSError, ValueError) as error:
        parser.error(f"migration failed ({type(error).__name__}). Check source TOML, [quipu], permissions and destination conflicts.")
