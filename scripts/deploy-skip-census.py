#!/usr/bin/env python3
"""Deploy-skip prefix census: nothing that ships in a binary lives under a census prefix.

Deployment may skip a commit that touches only docs/design/, docs/book/ or
tests/ only while this census proves that no shipped build input embeds or
references those paths. It fails when any of these resolve under a prefix:

* include_str! / include_bytes! / include! arguments, including
  concat!(env!("CARGO_MANIFEST_DIR"), ...), reached from the lib or a [[bin]];
* #[path] module files of those targets;
* build.rs (and its modules): include arguments and any string literal that
  names a docs/ or tests/ root at all, since a build script can join paths;
* Cargo.toml: package.build, [lib]/[[bin]] path, package include/exclude, and
  every `path = ...` value in any table except [[test]]/[[bench]]/[[example]]
  and dev-dependencies; [dependencies], [build-dependencies], [patch.*] and
  [replace] path crates are censused recursively, as is [patch] in the root
  .cargo/config.toml.

Every path is checked both lexically and with symlinks resolved, and include!
targets are censused as Rust source whatever their extension.

Items under #[cfg(test)] (an outer attribute covers only its item; an inner
#![cfg(test)] at the start of a module covers that module) and Cargo
test/bench/example targets never ship, so they are not censused. Arguments the census cannot resolve, unresolvable
modules, conditional module paths, source nesting beyond 64 edges and
nonregular files fail closed. This is a literal census, not an
analysis of runtime filesystem access.

Threat model: the census proves that ordinary source cannot accidentally embed
or build from a census prefix. It is not a sandbox against deliberately
obfuscated Rust; for example, renaming a builtin include macro through `use`
(`use core::include_str as e;`) is a non-goal.
"""

import argparse
import json
import os
from pathlib import Path, PurePosixPath
import re
import sys
import tomllib

PREFIXES = ("docs/design/", "docs/book/", "tests/")
INCLUDES = {"include_str", "include_bytes", "include"}
DEV_ONLY_TARGETS = {"test", "bench", "example"}
DEV_ONLY_TABLES = {"dev-dependencies", "dev_dependencies"}
BUILD_LITERAL = re.compile(r"(^|[^A-Za-z0-9_.-])(\.\./)*(docs|tests)(/|$)")
OPEN, CLOSE = "([{", ")]}"


class CensusError(ValueError):
    pass


def escape(text, i):
    """Decode one Rust string escape starting just after the backslash."""
    code = text[i:i + 1]
    if code == "\n":
        while i < len(text) and text[i] in " \t\n\r":
            i += 1
        return "", i
    if code == "x" and (m := re.match(r"x([0-9a-fA-F]{2})", text[i:])):
        return chr(int(m[1], 16)), i + 3
    if code == "u" and (m := re.match(r"u\{((?:[0-9a-fA-F]_*){1,6})\}", text[i:])):
        value = int(m[1].replace("_", ""), 16)
        if value <= 0x10FFFF and not 0xD800 <= value <= 0xDFFF:
            return chr(value), i + m.end()
    simple = {"n": "\n", "r": "\r", "t": "\t", "0": "\0", "\\": "\\", '"': '"', "'": "'"}
    if code in simple:
        return simple[code], i + 1
    raise CensusError(f"unsupported Rust string escape: \\{code}")


def lex(text):
    """Tokens as (kind, value): kinds are str, ident, punct. Comments drop."""
    out, i, n = [], 0, len(text)
    while i < n:
        c = text[i]
        if c.isspace():
            i += 1
        elif text.startswith("//", i):
            i = text.find("\n", i)
            i = n if i < 0 else i
        elif text.startswith("/*", i):
            depth, i = 1, i + 2
            while depth and i < n:
                if text.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif text.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
        elif m := re.match(r'(?:b|c)?r(#*)"', text[i:]):
            end = text.find('"' + m.group(1), i + m.end())
            if end < 0:
                raise CensusError("unterminated raw string")
            out.append(("str", text[i + m.end():end]))
            i = end + 1 + len(m.group(1))
        elif c == '"' or (c in "bc" and text.startswith('"', i + 1)):
            i += 1 if c == '"' else 2
            value = []
            while i < n and text[i] != '"':
                if text[i] == "\\":
                    decoded, i = escape(text, i + 1)
                    value.append(decoded)
                else:
                    value.append(text[i])
                    i += 1
            out.append(("str", "".join(value)))
            i += 1
        elif c == "'" or (c == "b" and text.startswith("'", i + 1)):
            j = i + (1 if c == "'" else 2)
            if text.startswith("\\", j):
                i = text.index("'", j + 2) + 1
            elif text.startswith("'", j + 1):
                i = j + 2
            else:  # lifetime or label
                i = j
                while i < n and (text[i].isalnum() or text[i] == "_"):
                    i += 1
        elif m := re.match(r"(?:r#)?[A-Za-z_][A-Za-z0-9_]*", text[i:]):
            out.append(("ident", m.group(0).removeprefix("r#")))
            i += m.end()
        elif c.isdigit():
            m = re.match(r"[0-9][0-9A-Za-z_]*", text[i:])
            i += m.end()
        else:
            out.append(("punct", c))
            i += 1
    return out


def balanced(tokens, i):
    """Index one past the group opening at tokens[i]."""
    depth = 0
    for j in range(i, len(tokens)):
        kind, value = tokens[j]
        if kind == "punct" and value in OPEN:
            depth += 1
        elif kind == "punct" and value in CLOSE:
            depth -= 1
            if not depth:
                return j + 1
    raise CensusError("unbalanced delimiters")


def split_args(tokens):
    args, start, depth = [], 0, 0
    for j, (kind, value) in enumerate(tokens):
        if kind == "punct" and value in OPEN:
            depth += 1
        elif kind == "punct" and value in CLOSE:
            depth -= 1
        elif kind == "punct" and value == "," and not depth:
            args.append(tokens[start:j])
            start = j + 1
    args.append(tokens[start:])
    return [arg for arg in args if arg]


def test_only(pred):
    """cfg predicate that can only hold under `cargo test`."""
    if pred == [("ident", "test")]:
        return True
    if len(pred) > 3 and pred[0] == ("ident", "all") and pred[1] == ("punct", "("):
        return any(test_only(arg) for arg in split_args(pred[2:-1]))
    return False


def is_test_cfg(attr):
    return attr[:2] == [("ident", "cfg"), ("punct", "(")] and test_only(attr[2:-1])


def item_end(tokens, i):
    """End of the item or statement at i: `;`, `,`, its first block, or an outer closer."""
    while i < len(tokens):
        kind, value = tokens[i]
        if kind == "punct" and value in "{([":
            i = balanced(tokens, i)
            if value == "{":
                return i + (tokens[i:i + 1] == [("punct", ";")])
        elif kind == "punct" and value in ";,":
            return i + 1
        elif kind == "punct" and value in CLOSE:
            return i
        else:
            i += 1
    return i


class Census:
    def __init__(self, root):
        self.root = root.resolve()
        self.hits, self.files, self.includes, self.skipped = [], set(), 0, 0
        self.crates = set()

    def rel(self, path):
        path = Path(os.path.normpath(path))
        try:
            return PurePosixPath(path.relative_to(self.root)).as_posix()
        except ValueError:
            raise CensusError(f"path escapes the repository: {path}") from None

    def guarded(self, rel):
        return any((rel + "/").startswith(prefix) for prefix in PREFIXES)

    def hit(self, where, what, target):
        """Record a hit when the lexical or the symlink-resolved target is guarded."""
        lexical, resolved = self.rel(target), self.rel(Path(target).resolve())
        for rel in dict.fromkeys((lexical, resolved)):
            if self.guarded(rel):
                via = "" if rel == lexical else f" (via {lexical})"
                self.hits.append(f"{where}: {what} -> {rel}{via}")
        return self.guarded(lexical) or self.guarded(resolved)

    def read(self, path):
        if path.is_symlink() or not path.is_file():
            raise CensusError(f"nonregular or missing source: {self.rel(path)}")
        return path.read_text()

    def include_target(self, args, source, crate):
        """Resolve include!-style arguments; None for OUT_DIR (build.rs output)."""
        pieces, j = [], 0
        while j < len(args):
            kind, value = args[j]
            if kind == "str":
                pieces.append(value)
                j += 1
            elif args[j:j + 3] in ([("ident", "concat"), ("punct", "!"), ("punct", "(")],):
                j += 2
            elif args[j:j + 2] == [("ident", "env"), ("punct", "!")] and len(args) > j + 4:
                var = args[j + 3]
                if var == ("str", "OUT_DIR"):
                    return None
                if var != ("str", "CARGO_MANIFEST_DIR") or pieces:
                    raise CensusError(f"{self.rel(source)}: unresolvable include env {var[1]}")
                pieces.append(str(crate) + "/")
                j += 5
            elif kind == "punct" and value in "(),":
                j += 1
            else:
                raise CensusError(f"{self.rel(source)}: unresolvable include argument {value}")
        if not pieces:
            raise CensusError(f"{self.rel(source)}: empty include argument")
        joined = "".join(pieces)
        return Path(joined) if joined.startswith("/") else source.parent / joined

    def scan(self, path, crate, child_dir, path_base, build=False, depth=0):
        key = (path, crate, child_dir, path_base, build)
        if key in self.files:
            return
        if depth > 64:
            raise CensusError(f"{self.rel(path)}: source depth limit exceeded (64)")
        self.files.add(key)
        where = self.rel(path)
        self.hit(where, "shipped source", path)  # e.g. a module under a symlinked directory
        tokens = lex(self.read(path))
        if build:
            for kind, value in tokens:
                if kind == "str" and BUILD_LITERAL.search(value):
                    self.hits.append(f"{where}: build script literal {value!r}")
        self.walk(tokens, 0, len(tokens), path, crate, child_dir, path_base, build, depth)

    def walk(self, tokens, i, end, path, crate, child_dir, path_base, build, depth):
        where = self.rel(path)
        module_start = True  # inner attributes here belong to the module itself
        while i < end:
            attrs, start = [], i
            while i < end and tokens[i] == ("punct", "#"):
                inner = tokens[i + 1] == ("punct", "!")
                close = balanced(tokens, i + 1 + inner)
                attr = tokens[i + 2 + inner:close - 1]
                self.walk_includes(tokens, i, close, path, crate, child_dir, path_base, build, depth)
                i = close
                if not inner:
                    attrs.append(attr)
                elif module_start and is_test_cfg(attr):  # #![cfg(test)]: the whole module
                    self.skipped += 1
                    return
            if i == start or attrs:
                module_start = False
            if any(is_test_cfg(a) for a in attrs):  # outer: only the next item
                self.skipped += 1
                i = item_end(tokens, i)
                continue
            j = i
            while j < end and tokens[j] in (("ident", "pub"), ("ident", "unsafe")):
                j = balanced(tokens, j + 1) if tokens[j + 1] == ("punct", "(") else j + 1
            if j + 2 < end and tokens[j] == ("ident", "mod") and tokens[j + 1][0] == "ident":
                name = tokens[j + 1][1]
                # An inactive fallback file cannot prove which source rustc selects.
                if any(a[:1] == [("ident", "cfg_attr")] and ("ident", "path") in a
                       for a in attrs):
                    raise CensusError(f"{where}: conditional module path for mod {name}")
                explicit = [a for a in attrs if a[:1] == [("ident", "path")]]
                if explicit:
                    attr = explicit[0]
                    if (len(explicit) != 1 or len(attr) != 3 or attr[1] != ("punct", "=")
                            or attr[2][0] != "str"):
                        raise CensusError(f"{where}: unresolved path for mod {name}")
                    target = path_base / attr[2][1]
                    self.hit(where, f"#[path] mod {name}", target)
                if tokens[j + 2] == ("punct", ";"):
                    if explicit:
                        self.scan(target, crate, target.parent, target.parent, build, depth + 1)
                    else:
                        target = child_dir / f"{name}.rs"
                        nested = child_dir / name
                        if not target.is_file():
                            target = child_dir / name / "mod.rs"
                            nested = target.parent
                        self.scan(target, crate, nested, target.parent, build, depth + 1)
                    i = j + 3
                    continue
                if tokens[j + 2] == ("punct", "{"):
                    close = balanced(tokens, j + 2)
                    inner = target if explicit else child_dir / name
                    self.walk(tokens, j + 3, close - 1, path, crate, inner, inner, build, depth)
                    i = close
                    continue
            if i == start:
                self.walk_includes(tokens, i, i + 1, path, crate, child_dir, path_base, build, depth)
                i += 1

    def walk_includes(self, tokens, i, end, path, crate, child_dir, path_base, build, depth):
        for j in range(i, end):
            kind, value = tokens[j]
            if (kind != "ident" or value not in INCLUDES or j + 2 >= len(tokens)
                    or tokens[j + 1] != ("punct", "!") or tokens[j + 2][1] not in OPEN):
                continue
            close = balanced(tokens, j + 2)
            target = self.include_target(tokens[j + 3:close - 1], path, crate)
            self.includes += 1
            if target is None:
                continue
            guarded = self.hit(self.rel(path), f"{value}!", target)
            # include! splices any file as Rust source, whatever its extension.
            if value == "include" and not guarded:
                self.scan(target, crate, child_dir, path_base, build, depth + 1)

    def manifest(self, crate, lib_only=False):
        if crate in self.crates:
            return
        self.crates.add(crate)
        where = self.rel(crate / "Cargo.toml")
        data = tomllib.loads(self.read(crate / "Cargo.toml"))
        package = data.get("package", {})

        def path_of(value, what):
            if not isinstance(value, str):
                raise CensusError(f"{where}: {what} is not a path string")
            target = crate / value
            self.hit(where, what, target)
            return target

        for field in ("include", "exclude"):
            for pattern in package.get(field, []):
                rel = self.rel(crate / pattern.lstrip("!/"))
                base = re.split(r"[*?\[]", rel)[0]
                globbed = base != rel
                if self.guarded(rel) or field == "include" and any(
                        prefix.startswith(base if globbed else rel.rstrip("/") + "/")
                        for prefix in PREFIXES):
                    self.hits.append(f"{where}: package.{field} {pattern!r}")
        build = package.get("build", "build.rs" if (crate / "build.rs").exists() else False)
        if build is not False:
            script = path_of(build, "package.build")
            self.scan(script, crate, script.parent, script.parent, build=True)
        roots = []
        lib = data.get("lib", {})
        if "path" in lib or (crate / "src/lib.rs").exists():
            roots.append(path_of(lib.get("path", "src/lib.rs"), "[lib] path"))
        if not lib_only:
            bins = data.get("bin", [])
            for entry in bins:
                default = f"src/bin/{entry.get('name')}.rs"
                if entry.get("name") == package.get("name"):
                    default = "src/main.rs"
                roots.append(path_of(entry.get("path", default), f"[[bin]] {entry.get('name')} path"))
            if package.get("autobins", True):
                found = [crate / "src/main.rs", *sorted((crate / "src/bin").glob("*.rs")),
                         *sorted((crate / "src/bin").glob("*/main.rs"))]
                roots.extend(p for p in found if p.is_file() and p not in roots)
        if not roots:
            raise CensusError(f"{where}: no shipping lib or bin target")
        for root in roots:
            self.scan(root, crate, root.parent, root.parent)
        self.sweep(data, crate, where)
        tables = [data.get("dependencies", {}), data.get("build-dependencies", {}),
                  data.get("workspace", {}).get("dependencies", {}), data.get("replace", {}),
                  *data.get("patch", {}).values()]
        for target in data.get("target", {}).values():
            tables += [target.get("dependencies", {}), target.get("build-dependencies", {})]
        self.path_deps(tables, crate, where)

    def path_deps(self, tables, base, where):
        """Census shipping path dependencies, [patch.*] and [replace] entries recursively."""
        for table in tables:
            for name, spec in table.items():
                if isinstance(spec, dict) and "path" in spec:
                    if not isinstance(spec["path"], str):
                        raise CensusError(f"{where}: dependency {name} path is not a path string")
                    dep = base / spec["path"]
                    if not self.hit(where, f"dependency {name} path", dep):
                        self.manifest(dep.resolve(), lib_only=True)

    def sweep(self, node, base, where, key=""):
        """Every `path = ...` in the manifest, except test/bench/example and dev-only tables."""
        if isinstance(node, list):
            for item in node:
                self.sweep(item, base, where, key)
        elif isinstance(node, dict):
            for name, value in node.items():
                if (not key and name in DEV_ONLY_TARGETS) or name in DEV_ONLY_TABLES:
                    continue
                if name == "path" and isinstance(value, str):
                    self.hit(where, f"{key}.path", base / value)
                else:
                    self.sweep(value, base, where, f"{key}.{name}" if key else name)

    def cargo_config(self):
        """[patch] in the root .cargo/config.toml; its paths resolve from the repository root."""
        for name in ("config.toml", "config"):
            config = self.root / ".cargo" / name
            if config.exists():
                where = self.rel(config)
                data = tomllib.loads(self.read(config))
                self.sweep(data.get("patch", {}), self.root, where, "patch")
                self.path_deps(data.get("patch", {}).values(), self.root, where)


def census(root):
    run = Census(Path(root))
    run.manifest(run.root)
    run.cargo_config()
    if run.hits:
        raise CensusError("census prefix embedded or referenced by a shipped build input:\n  "
                          + "\n  ".join(sorted(set(run.hits))))
    if not run.includes:
        raise CensusError("positive control missing: no include macro was censused")
    return {"check": "Deploy-skip prefix census", "prefixes": list(PREFIXES),
            "crates": len(run.crates), "files": len({key[0] for key in run.files}),
            "includes": run.includes, "test_only_items_skipped": run.skipped}


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    try:
        print(json.dumps(census(args.root)))
    except (CensusError, OSError, tomllib.TOMLDecodeError) as error:
        print(f"Deploy-skip prefix census FAILED: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
