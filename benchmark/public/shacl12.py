#!/usr/bin/env python3
"""Measure SHACL 1.2 validation verdicts on whole graphs and real writes.

EARL is deliberately conservative: matching sh:conforms alone does not prove
the expected validation report, so matches are cantTell, never earl:passed.
The JSON ledger reports verdict agreement separately from full conformance.
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import subprocess
from urllib.parse import unquote, urlparse

MF = "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#"
SHT = "http://www.w3.org/ns/shacl-test#"
SH = "http://www.w3.org/ns/shacl#"
RDF = "http://www.w3.org/1999/02/22-rdf-syntax-ns#"
SUITE_BASE = "https://w3c.github.io/data-shapes/shacl12-test-suite/tests/"
SUITE_REVISION = "bbd8296379a019802b014ccf8d8597089bf8354d"
MODES = {"single", "subject_halves", "subject_halves_reversed", "per_subject",
         "per_subject_reversed", "per_triple", "per_triple_reversed"}


def key(term):
    return term["kind"], term["value"]


class Graph:
    def __init__(self, triples):
        self.rows = triples

    def objects(self, subject, predicate):
        return [o for s, p, o in self.rows if key(s) == key(subject) and p == predicate]

    def one(self, subject, predicate):
        values = self.objects(subject, predicate)
        if len(values) != 1:
            raise ValueError(f"expected one {predicate}, got {len(values)}")
        return values[0]

    def items(self, head):
        seen = set()
        while key(head) != ("iri", RDF + "nil"):
            if key(head) in seen:
                raise ValueError("cyclic manifest list")
            seen.add(key(head))
            yield self.one(head, RDF + "first")
            head = self.one(head, RDF + "rest")


def invoke(adapter, *args, timeout=30):
    try:
        proc = subprocess.run([str(adapter), *map(str, args)], capture_output=True,
                              text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return None, "timeout"
    if proc.returncode:
        return None, proc.stderr.strip()[-2000:] or f"exit {proc.returncode}"
    try:
        return json.loads(proc.stdout), ""
    except json.JSONDecodeError:
        return None, "invalid adapter JSON"


def local_path(iri, root):
    parsed = urlparse(iri)
    if parsed.scheme != "file" or parsed.netloc:
        raise ValueError(f"fixture must be local: {iri}")
    path = Path(unquote(parsed.path)).resolve()
    if not path.is_relative_to(root):
        raise ValueError(f"fixture escapes suite: {iri}")
    return path


def discover(root, adapter):
    """Only manifest-reachable approved entries; never enumerate fixture files."""
    seen, visiting, cases = set(), set(), {}

    def visit(path):
        if path in visiting:
            raise ValueError(f"manifest include cycle: {path}")
        if path in seen:
            return
        visiting.add(path)
        inspected, error = invoke(adapter, "--inspect", path, "--base", path.as_uri())
        if error:
            raise ValueError(f"manifest inspection failed: {path}: {error}")
        graph = Graph(inspected["triples"])
        for _, predicate, target in graph.rows:
            if predicate == MF + "include":
                visit(local_path(target["value"], root))
            elif predicate == MF + "entries":
                for entry in graph.items(target):
                    statuses = graph.objects(entry, MF + "status")
                    if not any(key(s) == ("iri", SHT + "approved") for s in statuses):
                        continue
                    identifier = entry["value"].replace(root.as_uri() + "/", SUITE_BASE)
                    if identifier in cases:
                        raise ValueError(f"duplicate test: {identifier}")
                    action = graph.one(entry, MF + "action")
                    types = graph.objects(entry, RDF + "type")
                    kind = next((t["value"].removeprefix(SHT) for t in types
                                 if t["value"].startswith(SHT)), "unknown")
                    relative = path.relative_to(root)
                    category = "/".join(relative.parts[:2]) if len(relative.parts) > 2 else relative.parts[0]
                    case = {"id": identifier, "fixture": str(relative),
                            "category": category, "action": kind}
                    if kind == "Validate":
                        result = graph.one(entry, MF + "result")
                        if (result["kind"] == "literal" and result["value"] == "failure"
                                or key(result) == ("iri", SHT + "Failure")):
                            case["expected"] = "failure"
                        else:
                            try:
                                conforms = graph.one(result, SH + "conforms")
                            except ValueError as error:
                                raise ValueError(f"{identifier}: {result}: {error}") from error
                            if conforms["kind"] != "literal" or conforms["value"] not in ("true", "false", "1", "0"):
                                raise ValueError(f"invalid sh:conforms: {identifier}")
                            case["expected"] = conforms["value"] in ("true", "1")
                        for name in ("data", "shapes"):
                            case[name] = local_path(graph.one(action, SHT + name + "Graph")["value"], root)
                    cases[identifier] = case
        visiting.remove(path)
        seen.add(path)

    visit(root / "manifest.ttl")
    return sorted(cases.values(), key=lambda c: c["id"])


def verdict(actual, expected, error=""):
    if error or not isinstance(actual, bool):
        return {"status": "error", "conforms": None, "reason": error or "no boolean verdict"}
    return {"status": "passed" if actual is expected else "failed", "conforms": actual}


def measure(case, adapter, timeout):
    row = {k: v for k, v in case.items() if k not in ("data", "shapes")}
    if case["action"] != "Validate":
        row["batch"] = row["write"] = {"status": "unsupported", "reason":
            f"Quipu adapter has no {case['action']} execution API"}
        row["modes"] = {}
        return row
    args = ["--shapes", case["shapes"], "--data", case["data"],
            "--base", case["data"].as_uri(), "--shapes-base", case["shapes"].as_uri()]
    batch, error = invoke(adapter, *args, timeout=timeout)
    row["batch"] = verdict((batch or {}).get("conforms"), case["expected"], error)
    # Expected failure is not satisfied by an arbitrary panic, parse error,
    # unsupported feature refusal or timeout. Preserve it as unjudged.
    if case["expected"] == "failure":
        row["batch"] = {"status": "error" if error else "failed",
                        "reason": error or "expected SHACL failure, got a report"}
    write, error = invoke(adapter, *args, "--write-path", timeout=timeout)
    if error:
        row["write"] = {"status": "error", "reason": error}
        row["modes"] = {}
    elif set(write.get("modes", {})) != MODES:
        row["write"] = {"status": "error", "reason": "split mode inventory mismatch"}
        row["modes"] = {}
    else:
        row["modes"] = {name: verdict(mode.get("conforms"), case["expected"])
                        for name, mode in write["modes"].items()}
        row["write"] = row["modes"]["single"]
        row["control_payload_only"] = write.get("control_payload_only")
        row["write_diagnostics"] = {
            name: next((w.get("error", "no SHACL verdict")[:500] for w in mode["writes"]
                        if w.get("accepted") is None), "")
            for name, mode in write["modes"].items()
            if any(w.get("accepted") is None for w in mode["writes"])}
    row["divergences"] = sorted(name for name, mode in row["modes"].items()
                                if isinstance(mode.get("conforms"), bool)
                                and isinstance(row["batch"].get("conforms"), bool)
                                and mode["conforms"] != row["batch"]["conforms"])
    return row


def earl(rows, subject, revision):
    """Draft verdict-only EARL; never claim complete SHACL report conformance."""
    lines = ['@prefix earl: <http://www.w3.org/ns/earl#> .',
             '@prefix doap: <http://usefulinc.com/ns/doap#> .',
             '@prefix dct: <http://purl.org/dc/terms/> .',
             '<urn:quipu:shacl12:harness> a earl:Software .',
             f'<{subject}:batch> a earl:TestSubject, doap:Project ; doap:name "Quipu whole graph probe" ;',
             f'  doap:revision {json.dumps(revision)} .',
             f'<{subject}:write> a earl:TestSubject, doap:Project ; doap:name "Quipu write gate probe" ;',
             f'  doap:revision {json.dumps(revision)} .']
    for row in rows:
        for path in ("batch", "write"):
            status = row[path]["status"]
            outcome = {"passed": "cantTell", "failed": "failed", "error": "cantTell",
                       "unsupported": "untested"}[status]
            info = (f"{path}: {status}. sh:conforms verdict only; validation report terms, "
                    "node-expression results and inferred triples are not compared.")
            lines += [f'[] a earl:Assertion ; earl:assertedBy <urn:quipu:shacl12:harness> ;',
                      f'  earl:subject <{subject}:{path}> ; earl:test <{row["id"]}> ;',
                      '  earl:mode earl:automatic ; earl:result [ a earl:TestResult ;',
                      f'    earl:outcome earl:{outcome} ; earl:info {json.dumps(info)} ] .']
    return "\n".join(lines) + "\n"


def summary(rows):
    out = defaultdict(lambda: {p: Counter() for p in ("batch", "write")})
    for row in rows:
        for path in ("batch", "write"):
            out[row["category"]][path][row[path]["status"]] += 1
    return {category: {path: dict(counts) for path, counts in paths.items()}
            for category, paths in sorted(out.items())}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", required=True, type=Path)
    parser.add_argument("--adapter", required=True, type=Path)
    parser.add_argument("--suite-revision", default=SUITE_REVISION)
    parser.add_argument("--revision", required=True, help="tested source/engine identity")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--earl", required=True, type=Path)
    parser.add_argument("--timeout", type=float, default=300)
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    root, adapter = args.suite.resolve(), args.adapter.resolve()
    checkout = root
    while checkout != checkout.parent and not (checkout / ".git").exists():
        checkout = checkout.parent
    def git(*argv):
        return subprocess.check_output(["git", "-C", str(checkout), *argv], text=True).strip()
    if git("rev-parse", "HEAD") != args.suite_revision or git("status", "--porcelain"):
        parser.error("suite must be clean at the requested revision")
    try:
        cases = discover(root, adapter)
    except (ValueError, OSError) as error:
        parser.error(str(error))
    if args.suite_revision == SUITE_REVISION and len(cases) != 592:
        parser.error(f"inventory mismatch: expected 592 approved reachable tests, got {len(cases)}")
    if args.jobs < 1 or args.jobs > 8:
        parser.error("--jobs must be between 1 and 8")
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        rows = list(pool.map(lambda case: measure(case, adapter, args.timeout), cases))
    report = {"schema": "quipu-shacl12-verdicts/v1", "suite_revision": args.suite_revision,
              "revision": args.revision, "adapter_sha256": hashlib.sha256(adapter.read_bytes()).hexdigest(),
              "timeout_seconds": args.timeout, "jobs": args.jobs,
              "scope": "sh:conforms only; passed is verdict agreement, not full report conformance",
              "cases": len(cases), "summary": summary(rows), "results": rows}
    encoded = json.dumps(report, indent=2).replace(root.as_uri() + "/", SUITE_BASE)
    encoded = encoded.replace(str(root), "$SUITE").replace(str(Path.cwd()), "$REPO")
    args.output.write_text(encoded + "\n")
    args.earl.write_text(earl(rows, "urn:quipu:shacl12", args.revision))
    print(json.dumps({"cases": len(cases), "summary": report["summary"]}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
