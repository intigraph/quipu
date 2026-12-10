#!/usr/bin/env python3
"""Rerun the pinned disposable lab and both ROOT publication timing arms."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probe-dir", type=Path, required=True)
    parser.add_argument("--binaries", type=Path, required=True)
    parser.add_argument("--seeds-client", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--scratch", type=Path, required=True)
    args = parser.parse_args()
    sys.path.insert(0, str(args.probe_dir.resolve()))
    from probe import Lab, TOKEN, Witness, prepare
    from matrix import matrix

    args.scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.scratch) as directory:
        root = Path(directory).resolve()
        lab = Lab(root, args.binaries.resolve(), args.output.resolve(),
                  args.seeds_client.resolve())
        witness = Witness(root)
        try:
            lab.result["source"] = subprocess.check_output(
                ["git", "rev-parse", "HEAD"], text=True).strip()
            lab.result["binary_sha256"] = {
                name: hashlib.file_digest(path.open("rb"), "sha256").hexdigest()
                for name, path in (("server", lab.binaries / "quipu-server"),
                                   ("seeds", Path(lab.client)))}
            servers = prepare(lab, witness)
            creates = [json.loads(lab.sd(
                url, "create", "Lab control", "--workflow-run", "urn:lab:run",
                "--step", "control", "--visit", "1").stdout) for url in servers]
            try:
                matrix(lab, servers, creates)
            except RuntimeError as error:
                lab.result["matrix_error"] = str(error)
                # Preserve the known history refusal, but still measure both
                # independent timing arms. Never reinterpret it as empty history.
                if not str(error).startswith("matrix history:"):
                    raise
            timings = lab.result["timed_pair"] = {}
            for mode, url in zip(("legacy", "routed"), servers):
                item = json.loads(lab.sd(url, "create", "Timing control").stdout)["id"]

                def update(label):
                    start = time.monotonic()
                    reply = lab.sd(url, "update", item, "--title", label, check=False)
                    return {"seconds": time.monotonic() - start, "exit": reply.returncode}

                arm = timings[mode] = {"idle": [], "loaded": []}
                for i in range(10):
                    arm["idle"].append(update(f"Idle {i}"))
                turtle = "\n".join(
                    f'<urn:publish:{i}> <urn:payload> "synthetic {i}" .' for i in range(30000))

                def publish():
                    request = urllib.request.Request(
                        url + "/knot", json.dumps({"turtle": turtle}).encode(),
                        {"Content-Type": "application/json", "Authorization": "Bearer " + TOKEN})
                    start = time.monotonic()
                    try:
                        with urllib.request.urlopen(request, timeout=900) as response:
                            return {"status": response.status, "body": json.load(response),
                                    "seconds": time.monotonic() - start}
                    except (OSError, urllib.error.HTTPError) as error:
                        return {"error": str(error), "seconds": time.monotonic() - start}

                with ThreadPoolExecutor(max_workers=1) as executor:
                    publication = executor.submit(publish)
                    time.sleep(0.1)
                    for i in range(10):
                        try:
                            arm["loaded"].append(update(f"Loaded {i}"))
                        except subprocess.TimeoutExpired:
                            arm["loaded"].append({"timeout_seconds": 60})
                            break
                    arm["publication"] = publication.result()
                # Read back after the write's terminal result, including errors.
                arm["readback"] = lab.http(url, "/query", {"query":
                    "SELECT (COUNT(?s) AS ?n) WHERE { ?s <urn:payload> ?o }"})
                for phase in ("idle", "loaded"):
                    samples = [r["seconds"] for r in arm[phase] if r.get("exit") == 0]
                    arm[phase + "_median"] = statistics.median(samples) if samples else None
                lab.save()
            lab.result["status"] = "MEASURED_ACCEPTANCE_REQUIRES_REVIEW"
        except Exception as error:
            lab.result["status"] = "INCOMPLETE"
            lab.result["reason"] = str(error)
        finally:
            lab.close()
            witness.close()
        print(lab.result["status"], lab.result.get("reason", ""))
        return int(lab.result["status"] == "INCOMPLETE")


if __name__ == "__main__":
    raise SystemExit(main())
