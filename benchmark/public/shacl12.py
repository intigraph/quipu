#!/usr/bin/env python3
"""Measure SHACL 1.2 reports, expression results and real write verdicts."""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
from shacl12_compare import (UnanchoredReference, compare_nodes, compare_reports, needs_fixture_identity,
                             report_graph)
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
                    case = {"id": identifier, "entry": entry["value"], "fixture_path": path, "fixture": str(relative),
                            "category": category, "action": kind}
                    if kind == "EvalNodeExpr":
                        result = graph.objects(entry, MF + "result")
                        if result and (key(result[0]) == ("iri", SHT + "Failure") or
                                       result[0].get("value") == "failure"):
                            case["expected_failure"] = True
                            case["expected_nodes"] = []
                        else:
                            case["expected_nodes"] = list(graph.items(result[0])) if result else []
                        case["ignore_order"] = any(v["value"] in ("true", "1")
                            for v in graph.objects(action, SHT + "ignoreOrder"))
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
                            case["expected_report"] = report_graph(graph.rows, result, SH)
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


def fixture_graphs(case, adapter, report, timeout):
    """Expected and engine-side fixture graphs for judging report references.

    The expected side is the data and shapes files as the harness parses them,
    in the same label space as the expected report. The engine side is what the
    adapter validated, in the label space of its report. A missing side or a
    blank label shared by two different fixture files is UNKNOWN, never a pass.
    """
    if not isinstance(report.get("data"), list) or not isinstance(report.get("shapes"), list):
        return None, "adapter report has no fixture graphs for blank/triple identity"
    # One file used as both data and shapes is one graph, not two copies of it.
    actual = list({json.dumps(row, sort_keys=True): row
                   for name in ("data", "shapes") for row in report[name]}.values())
    paths = list(dict.fromkeys((case["data"], case["shapes"])))
    expected, labels = [], []
    for path in paths:
        parsed, error = invoke(adapter, "--inspect", path, "--base", path.as_uri(), timeout=timeout)
        if error or not isinstance((parsed or {}).get("triples"), list):
            return None, f"fixture inspection failed: {path.name}: {error or 'no triples'}"
        expected += parsed["triples"]
        labels.append({b for s, _, o in parsed["triples"] for t in (s, o) for b in _term_blanks(t)})
    if len(labels) == 2 and labels[0] & labels[1]:
        return None, "data and shapes files share blank labels; identity is ambiguous"
    return (expected, actual), None


def _term_blanks(term):
    if term["kind"] == "blank":
        yield term["value"]
    elif term["kind"] == "triple":
        for part in ("subject", "predicate", "object"):
            yield from _term_blanks(term[part])


def measure(case, adapter, timeout, batch_only=False):
    row = {k: v for k, v in case.items() if k not in ("data", "shapes", "fixture_path", "entry", "expected_report", "expected_nodes")}
    if case["action"] == "EvalNodeExpr":
        fixture = case["fixture_path"]
        actual, error = invoke(adapter, "--eval-node-expr", case["entry"],
                               "--data", fixture, "--base", fixture.as_uri(), timeout=timeout)
        if case.get("expected_failure"):
            row["batch"] = {"status": "error" if error else "failed",
                            "reason": error or "expected SHACL failure, got expression nodes"}
        elif error or not isinstance((actual or {}).get("nodes"), list):
            row["batch"] = {"status": "error", "reason": error or "missing expression nodes"}
        elif any(node["kind"] in ("blank", "triple") for node in case["expected_nodes"] + actual["nodes"]):
            row["batch"] = {"status": "error", "reason": "expression output needs fixture-scoped blank/triple identity comparison"}
        else:
            passed = compare_nodes(case["expected_nodes"], actual["nodes"], case["ignore_order"])
            row["batch"] = {"status": "passed" if passed else "failed", "comparison": "nodes",
                            "nodes": actual["nodes"]}
        row["write"] = {"status": "unsupported", "reason": "direct expression action has no write verdict"}
        row["modes"] = {}
        return row
    if case["action"] != "Validate":
        row["batch"] = row["write"] = {"status": "unsupported", "reason":
            f"Quipu adapter has no {case['action']} execution API"}
        row["modes"] = {}
        return row
    args = ["--shapes", case["shapes"], "--data", case["data"],
            "--base", case["data"].as_uri(), "--shapes-base", case["shapes"].as_uri()]
    batch, error = invoke(adapter, *args, timeout=timeout)
    row["batch"] = verdict((batch or {}).get("conforms"), case["expected"], error)
    if not error and case["expected"] != "failure":
        report, report_error = invoke(adapter, *args, "--report-rdf", timeout=timeout)
        if report_error or not isinstance((report or {}).get("triples"), list):
            row["batch"] = {"status": "error", "reason": report_error or "missing RDF report"}
        else:
            scoped = needs_fixture_identity(case["expected_report"], SH) or needs_fixture_identity(
                [(s, {"kind": "iri", "value": p}, o) for s, p, o in report["triples"]], SH)
            fixtures = None
            if scoped:
                fixtures, fixture_error = fixture_graphs(case, adapter, report, timeout)
                if fixture_error:
                    row["batch"] = {"status": "error", "reason": fixture_error}
            if not scoped or fixtures:
                try:
                    passed = compare_reports(case["expected_report"], report["triples"], SH,
                                             *(fixtures or (None, None)))
                except UnanchoredReference as unanchored:
                    row["batch"] = {"status": "error", "reason": f"fixture identity UNKNOWN: {unanchored}"}
                else:
                    row["batch"] = {"status": "passed" if passed else "failed",
                                    "comparison": "report+fixture" if scoped else "report",
                                    "conforms": batch.get("conforms")}
    # Expected failure is not satisfied by an arbitrary panic, parse error,
    # unsupported feature refusal or timeout. Preserve it as unjudged.
    if case["expected"] == "failure":
        row["batch"] = {"status": "error" if error else "failed",
                        "reason": error or "expected SHACL failure, got a report"}
    if batch_only:
        row["write"] = {"status": "unsupported", "reason": "write measurement disabled"}
        row["modes"] = {}
        return row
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
    """Promote only executed, completely compared results to earl:passed."""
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
            outcome = {"passed": "passed" if row[path].get("comparison") in ("nodes", "report", "report+fixture") else "cantTell", "failed": "failed", "error": "cantTell",
                       "unsupported": "untested"}[status]
            info = f"{path}: {status}. Comparison: {row[path].get('comparison', 'boolean verdict only or unjudged')}."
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
    parser.add_argument("--batch-only", action="store_true", help="skip the independent write probes")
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
        rows = list(pool.map(lambda case: measure(case, adapter, args.timeout, args.batch_only), cases))
    report = {"schema": "quipu-shacl12-results/v2", "suite_revision": args.suite_revision,
              "revision": args.revision, "adapter_sha256": hashlib.sha256(adapter.read_bytes()).hexdigest(),
              "timeout_seconds": args.timeout, "jobs": args.jobs,
              "scope": "batch: strict complete RDF reports and ordered expression terms; write: boolean verdict only; inference unsupported",
              "cases": len(cases), "summary": summary(rows), "results": rows}
    encoded = json.dumps(report, indent=2).replace(root.as_uri() + "/", SUITE_BASE)
    encoded = encoded.replace(str(root), "$SUITE").replace(str(Path.cwd()), "$REPO")
    args.output.write_text(encoded + "\n")
    args.earl.write_text(earl(rows, "urn:quipu:shacl12", args.revision))
    print(json.dumps({"cases": len(cases), "summary": report["summary"]}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
