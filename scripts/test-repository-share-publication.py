#!/usr/bin/env python3
"""Packaging/readback refusal controls; synthetic data is not native acceptance.

# arming: ci; release asset publication contract invokes this script.
"""

import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


publisher = load("publisher_test", ROOT / "publish_repository_share.py")
verifier = load("verifier_test", ROOT / "verify-repository-share.py")


class Publication(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.stage = self.root / "stage"
        self.stage.mkdir()
        recipe = {
            "model": "model.onnx",
            "model_sha256": "a" * 64,
            "tokenizer_sha256": "b" * 64,
            "dimension": 384,
        }
        (self.stage / "manifest.json").write_text(json.dumps({"embedding": recipe}))
        for name in ("export.nt", "manifest.ttl", "shapes.ttl", "queries.ttl"):
            (self.stage / name).write_text("# synthetic fixture only\n")
        self.archive = self.root / "quipu-quipu-ai-v1.2.3-repository.pendant.tar.gz"
        self.revision = "1" * 40

    def prepare(self):
        publisher.package(self.stage, self.archive)
        sha = publisher.digest(self.archive)
        self.archive.with_name(self.archive.name + ".sha256").write_text(
            sha + "  " + self.archive.name + "\n"
        )
        self.proof = {
            "schema": "quipu.repository-share-producer/v1",
            "source_repository": "scbrown/quipu",
            "source_revision": self.revision,
            "release_tag": "quipu-ai-v1.2.3",
            "archive_sha256": sha,
            "destination": "outward",
            "quipu_sha256": "2" * 64,
            "quipu_server_sha256": "5" * 64,
            "bobbin_sha256": "3" * 64,
            "engine_source_revision": "4" * 40,
        }
        self.proof_path = self.archive.with_name(self.archive.name + ".provenance.json")
        self.proof_path.write_text(json.dumps(self.proof))

    def test_deterministic_archive_and_exact_readback(self):
        self.prepare()
        other = self.root / "second.tar.gz"
        publisher.package(self.stage, other)
        self.assertEqual(self.archive.read_bytes(), other.read_bytes())
        self.assertEqual(
            verifier.verify(self.root, "quipu-ai-v1.2.3", self.revision)[
                "source_revision"
            ],
            self.revision,
        )

    def test_required_members_and_recipe(self):
        (self.stage / "queries.ttl").unlink()
        with self.assertRaisesRegex(ValueError, "required nonempty"):
            publisher.check_share(self.stage)
        (self.stage / "queries.ttl").write_text("# query")
        (self.stage / "manifest.json").write_text("{}")
        with self.assertRaisesRegex(ValueError, "provider-byte"):
            publisher.check_share(self.stage)

    def test_text_line_span_and_private_members_refuse(self):
        for predicate in ("content", "startLine", "endLine"):
            (self.stage / "export.nt").write_text(
                "<https://example.org/s> <http://aegis.gastown.local/ontology/"
                + predicate
                + '> "body" .\n'
            )
            with (
                self.subTest(predicate=predicate),
                self.assertRaisesRegex(ValueError, "duplicates source"),
            ):
                publisher.check_share(self.stage)
        (self.stage / "export.nt").write_text("# empty synthetic")
        (self.stage / "policy-token").write_text("not a real token")
        with self.assertRaisesRegex(ValueError, "unexpected"):
            publisher.check_share(self.stage)

    def test_foreign_repository_and_wrong_source_refuse(self):
        self.prepare()
        for field, value in [
            ("source_repository", "scbrown/foreign"),
            ("source_revision", "f" * 40),
            ("release_tag", "quipu-ai-v9.9.9"),
            ("archive_sha256", "f" * 64),
        ]:
            self.proof_path.write_text(json.dumps({**self.proof, field: value}))
            with (
                self.subTest(field=field),
                self.assertRaisesRegex(ValueError, "provenance mismatch"),
            ):
                verifier.verify(self.root, "quipu-ai-v1.2.3", self.revision)

    def test_checksum_refuses(self):
        self.prepare()
        self.archive.with_name(self.archive.name + ".sha256").write_text("wrong")
        with self.assertRaisesRegex(ValueError, "checksum"):
            verifier.verify(self.root, "quipu-ai-v1.2.3", self.revision)

    def test_hold_absent_and_dangling_symlink_before_any_build(self):
        hold = self.root / "hold"
        with patch.dict(publisher.os.environ, {"QUIPU_SHARE_HOLD_FILE": str(hold)}):
            self.assertFalse(publisher.held())
            hold.symlink_to(self.root / "missing-target")
            self.assertTrue(publisher.held())
            with self.assertRaisesRegex(ValueError, "held before"):
                publisher.publish(
                    "invalid-tag", "invalid-revision", self.root / "output"
                )
            self.assertFalse((self.root / "output").exists())

    def test_unreadable_hold_fails_closed(self):
        with patch.object(
            Path, "lstat", side_effect=PermissionError("synthetic denied")
        ), self.assertRaisesRegex(ValueError, "cannot inspect publication hold"):
            publisher.held()

    def test_readonly_verifier_keeps_nonpython_checkout_clean(self):
        source = self.root / "clean-source"
        (source / "scripts").mkdir(parents=True)
        for name in (
            "verify-repository-share.py",
            "publish_repository_share.py",
            "build-repository-share.py",
            "build-repository-knowledge.py",
        ):
            shutil.copyfile(ROOT / name, source / "scripts" / name)
        subprocess.run(["git", "init", "-q", str(source)], check=True)
        subprocess.run(["git", "-C", str(source), "add", "."], check=True)
        subprocess.run(
            [
                "git",
                "-C",
                str(source),
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.org",
                "commit",
                "-qm",
                "fixture",
            ],
            check=True,
        )
        environment = dict(os.environ)
        environment.pop("PYTHONDONTWRITEBYTECODE", None)
        result = subprocess.run(
            [
                sys.executable,
                str(source / "scripts/verify-repository-share.py"),
                "not-a-release",
                "a" * 40,
            ],
            cwd=source,
            env=environment,
            capture_output=True,
            text=True,
            timeout=10,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("invalid release identity", result.stderr)
        status = subprocess.check_output(
            ["git", "-C", str(source), "status", "--porcelain"], text=True
        )
        self.assertEqual(status, "")

    def test_optional_alignment_member_is_declared_and_hash_bound(self):
        import hashlib
        data = b"@prefix sssom: <https://w3id.org/sssom/> .\n"
        member = self.stage / "alignments.ttl"
        member.write_bytes(data)
        manifest = json.loads((self.stage / "manifest.json").read_text())
        bound = {**manifest, "alignments_hash": "sha256:" + hashlib.sha256(data).hexdigest(),
                 "files": {"alignments": "alignments.ttl"}}
        (self.stage / "manifest.json").write_text(json.dumps(bound))
        self.prepare()
        tag = self.proof["release_tag"]
        self.assertEqual(verifier.verify(self.root, tag, self.revision)["source_revision"], self.revision)
        for invalid in (
            manifest,
            {**bound, "files": {}},
            {**bound, "alignments_hash": bound["alignments_hash"][7:]},
            {**bound, "files": {"alignments": "other.ttl"}},
        ):
            (self.stage / "manifest.json").write_text(json.dumps(invalid))
            with self.assertRaisesRegex(ValueError, "alignment member"):
                publisher.check_share(self.stage)
        (self.stage / "manifest.json").write_text(json.dumps(bound))
        member.write_bytes(data + b"# tampered\n")
        with self.assertRaisesRegex(ValueError, "alignment member"):
            publisher.check_share(self.stage)
        member.unlink()
        with self.assertRaisesRegex(ValueError, "alignment member"):
            publisher.check_share(self.stage)
        (self.stage / "manifest.json").write_text(json.dumps(manifest))
        publisher.check_share(self.stage)

    def test_tool_digests_are_both_neutral_or_the_older_single_field(self):
        self.prepare()
        tag = self.proof["release_tag"]
        verifier.verify(self.root, tag, self.revision)  # published before the neutral fields
        older = "bobbin_sha256"
        base = {key: value for key, value in self.proof.items() if key != older}
        new = {**base, "adapter_sha256": "6" * 64, "indexer_sha256": "7" * 64}
        self.proof_path.write_text(json.dumps(new))
        verifier.verify(self.root, tag, self.revision)
        refused = [base]
        for key in ("adapter_sha256", "indexer_sha256"):
            one = {k: v for k, v in new.items() if k != key}
            refused += [one, {**one, older: "3" * 64}]
        for bad in ("", "6" * 63, "g" * 64, "6" * 64 + "\n", None, 6):
            refused += [{**new, key: bad} for key in ("adapter_sha256", "indexer_sha256")]
            refused.append({**base, older: bad})
        for key in ("quipu_sha256", "quipu_server_sha256"):
            refused.append({k: v for k, v in new.items() if k != key})
        for proof in refused:
            self.proof_path.write_text(json.dumps(proof))
            with self.subTest(proof=proof), self.assertRaisesRegex(ValueError, "digest"):
                verifier.verify(self.root, tag, self.revision)

    def test_wait_is_bounded(self):
        calls, pauses = [], []

        class Result:
            returncode = 1

        def run(args, **kwargs):
            calls.append(args)
            return Result()

        with self.assertRaisesRegex(ValueError, "bounded"):
            verifier.wait(
                "quipu-ai-v1.2.3",
                self.revision,
                attempts=2,
                pause=pauses.append,
                run=run,
            )
        self.assertEqual(len(calls), 2)
        self.assertEqual(pauses, [30])


class IndexerPin(unittest.TestCase):
    """Run both publishers in a tagged fixture checkout with a stub builder."""

    TAG = "quipu-ai-v1.2.3"
    PIN = "7" * 64
    BUILDER = """\
import json, sys
from pathlib import Path

def build(revision, source, tooling, binary, adapter, output):
    Path(__file__).resolve().parents[2].joinpath("built").touch()
    output = Path(output)
    output.mkdir()
    recipe = {"model": "model.onnx", "model_sha256": "a" * 64,
              "tokenizer_sha256": "b" * 64, "dimension": 384}
    (output / "manifest.json").write_text(json.dumps({"embedding": recipe}))
    for name in ("export.nt", "manifest.ttl", "shapes.ttl", "queries.ttl"):
        (output / name).write_text("# synthetic fixture only\\n")

if __name__ == "__main__":
    build(*sys.argv[1:])
"""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.source = self.root / "source"
        scripts = self.source / "scripts"
        scripts.mkdir(parents=True)
        for name in ("publish_repository_share.py", "publish-legacy-repository-share.sh"):
            shutil.copyfile(ROOT / name, scripts / name)
        (scripts / "build-repository-share.py").write_text(self.BUILDER)
        (self.source / ".gitignore").write_text("__pycache__/\n")
        for args in (
            ["init", "-q"],
            ["add", "."],
            ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.org",
             "-c", "commit.gpgsign=false", "commit", "-qm", "fixture"],
            ["tag", "--no-sign", self.TAG],
        ):
            subprocess.run(["git", "-C", str(self.source), *args], check=True)
        self.revision = subprocess.check_output(
            ["git", "-C", str(self.source), "rev-parse", "HEAD"], text=True
        ).strip()
        for name in ("quipu", "quipu-server", "adapter"):
            (self.root / name).write_text("synthetic " + name)
        self.adapter_sha = publisher.digest(self.root / "adapter")
        self.output = self.root / "output"
        self.env = {
            **os.environ,
            "PYTHONDONTWRITEBYTECODE": "1",
            "QUIPU_SHARE_HOLD_FILE": str(self.root / "no-hold"),
            "QUIPU_SHARE_ENGINE_BIN": str(self.root / "quipu"),
            "QUIPU_SHARE_ENGINE_BIN_SHA256": publisher.digest(self.root / "quipu"),
            "QUIPU_SHARE_ENGINE_SERVER_SHA256": publisher.digest(self.root / "quipu-server"),
            "QUIPU_SHARE_ENGINE_SOURCE": str(self.source),
            "QUIPU_SHARE_ENGINE_REVISION": self.revision,
            "QUIPU_SHARE_BOBBIN": str(self.root / "adapter"),
            "QUIPU_SHARE_BOBBIN_SHA256": self.adapter_sha,
            "QUIPU_SHARE_INDEXER_SHA256": self.PIN,
        }

    def trusted(self):
        module = load("fixture_publisher", self.source / "scripts/publish_repository_share.py")
        real, assets = module.command, self.root / "assets"

        def command(args):
            args = [str(value) for value in args]
            if args[0] != "gh":
                return real(args)
            if args[2] == "view":
                return '{"assets": []}'
            if args[2] == "upload":
                assets.mkdir()
                for name in args[6:]:
                    shutil.copy(name, assets)
            else:
                shutil.copytree(assets, args[args.index("--dir") + 1], dirs_exist_ok=True)
            return ""

        with (
            patch.dict(os.environ, self.env, clear=True),
            patch.object(module, "command", command),
        ):
            try:
                module.publish(self.TAG, self.revision, self.output)
            except ValueError as error:
                return str(error)
        return None

    def prepared(self):
        result = subprocess.run(
            ["bash", str(self.source / "scripts/publish-legacy-repository-share.sh"),
             "--prepare", self.TAG, str(self.root / "quipu"), str(self.root / "adapter"),
             str(self.source), str(self.output)],
            env=self.env, capture_output=True, text=True, timeout=60,
        )
        return result.stderr if result.returncode else None

    def test_provenance_names_the_measured_adapter_and_the_indexer_pin(self):
        for publish in (self.trusted, self.prepared):
            with self.subTest(publish=publish.__name__):
                self.assertIsNone(publish())
                name = "quipu-" + self.TAG + "-repository.pendant.tar.gz.provenance.json"
                proof = json.loads((self.output / name).read_text())
                self.assertEqual(proof.get("adapter_sha256"), self.adapter_sha)
                self.assertEqual(proof.get("indexer_sha256"), self.PIN)
                self.assertNotIn("bobbin_sha256", proof)
                verifier.verify(self.output, self.TAG, self.revision)
                shutil.rmtree(self.output)

    def test_missing_or_malformed_indexer_pin_refuses_before_any_build(self):
        for publish in (self.trusted, self.prepared):
            for bad in (None, "", "7" * 63, "g" * 64, "7" * 64 + "\n"):
                self.env.pop("QUIPU_SHARE_INDEXER_SHA256", None)
                if bad is not None:
                    self.env["QUIPU_SHARE_INDEXER_SHA256"] = bad
                with self.subTest(publish=publish.__name__, bad=bad):
                    self.assertIn("QUIPU_SHARE_INDEXER_SHA256", publish() or "published")
                    self.assertFalse((self.root / "built").exists())
                    self.assertFalse(self.output.exists())


class ReleasePendantMembers(unittest.TestCase):
    def test_release_build_does_not_emit_the_derived_turtle_view(self):
        import ast

        tree = ast.parse((ROOT / "build-repository-share.py").read_text())
        calls = [
            [e.value for e in node.elts if isinstance(e, ast.Constant)]
            for node in ast.walk(tree)
            if isinstance(node, ast.List)
            and any(isinstance(e, ast.Constant) and e.value == "--construct" for e in node.elts)
        ]
        self.assertEqual(len(calls), 1, "exactly one share --construct invocation")
        self.assertIn("share", calls[0])
        self.assertNotIn("--turtle", calls[0])


def load_tests(loader, tests, pattern):
    # Keep provider controls in the existing CI entrypoint.
    controls = load("provider_controls", ROOT / "test-repository-share-embedding.py")
    tests.addTests(loader.loadTestsFromModule(controls))
    return tests


if __name__ == "__main__":
    unittest.main()
