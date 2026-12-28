"""Synthetic controls. No network, package installation or native executable."""

import argparse
import hashlib
from importlib import metadata
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

SKILL = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SKILL))
import offline
import pendant
import record


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


class Controls(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.parent = self.root / "parent"
        self.parent.mkdir()
        self.query = self.parent / "queries.ttl"
        self.query.write_bytes((SKILL / "tests/queries.ttl").read_bytes())
        (self.parent / "shapes.ttl").write_bytes(b"# synthetic\n")
        (self.parent / "export.nt").write_bytes(
            b'<http://example.org/alpha> <http://www.w3.org/2000/01/rdf-schema#label> "Alpha" .\n')
        self.seal()

    def seal(self):
        files = dict(graph="export.nt", shapes="shapes.ttl", queries="queries.ttl")
        manifest = dict(files=files, scope=dict(kind="root"))
        for field, name in files.items():
            manifest[field + "_hash"] = sha((self.parent / name).read_bytes())
        manifest["share_id"] = sha(json.dumps(
            manifest, sort_keys=True, separators=(",", ":")).encode())
        (self.parent / "manifest.json").write_text(json.dumps(manifest))

    def read(self, command="ask", name="labels", source=None):
        args = argparse.Namespace(command=command, parent=source or self.parent,
                                  name=name, limit=1)
        with tempfile.TemporaryDirectory() as directory:
            return pendant.read(args, Path(directory) / "verified")

    def test_local_rows_and_archive(self):
        archive = self.root / "P.tar.gz"
        with tarfile.open(archive, "w:gz") as output:
            output.add(self.parent, "P")
        self.assertEqual(self.read("questions")["questions"], {"labels": "Widget label"})
        self.assertEqual(self.read("info")["facts"], 1)
        self.assertEqual(self.read(source=archive)["rows"], [{"label": "Alpha"}])
        with self.assertRaises(ValueError):
            self.read(name="unknown")

    def named_question(self, parameter):
        data = self.parent / "export.nt"
        data.write_text(
            data.read_text() + '<urn:bob> <urn:name> "Bob" .\n'
            '<urn:literal> <urn:name> "{name}" .\n')
        self.query.write_text((SKILL / "tests/queries.ttl").read_text() + """
<urn:quipu:query:named> a quipu:StoredQuery ;
  quipu:queryName "named" ;
  quipu:queryForm "SELECT" ;
  dct:description "Find by name" ;
  """ + parameter + """
  quipu:sparqlTemplate "SELECT ?person WHERE { ?person <urn:name> '{name}' }" .
""")
        self.seal()

    def test_parameterized_catalogue(self):
        for settings in ('quipu:required true', 'quipu:required false ; quipu:defaultValue "Bob"'):
            self.named_question(
                'quipu:parameter [ a quipu:QueryParameter ; quipu:parameterName "name" ; '
                'quipu:parameterIndex 0 ; quipu:parameterKind "text" ; '
                + settings + ' ; dct:description "Name" ] ;')
            for command, name in (("questions", None), ("info", None),
                                  ("ask", "named"), ("ask", "labels")):
                with self.subTest(settings=settings, command=command, name=name), \
                     self.assertRaisesRegex(ValueError, "parameter"):
                    self.read(command, name)
            args = argparse.Namespace(parent=self.parent, quipu=self.query, sha256="",
                                      output=self.root / "delta.zip")
            with tempfile.TemporaryDirectory() as directory, patch.object(record, "producer"), \
                 patch.object(record.subprocess, "run") as cli:
                work = Path(directory)
                with self.assertRaisesRegex(ValueError, "parameter"):
                    record.record(args, work)
                cli.assert_not_called()
                self.assertFalse(args.output.exists())
                self.assertEqual(list(work.iterdir()), [work / "parent"])

    def test_literal_braces_without_parameter(self):
        self.named_question("")
        self.assertEqual(self.read()["rows"], [{"label": "Alpha"}])
        self.assertEqual(self.read(name="named")["rows"], [{"person": "urn:literal"}])

    def test_tamper_before_use(self):
        for name in ("export.nt", "queries.ttl", "shapes.ttl"):
            path = self.parent / name
            original = path.read_bytes()
            path.write_bytes(original + b" ")
            for cmd in ("info", "questions", "ask"):
                with self.subTest(name=name, command=cmd), self.assertRaisesRegex(
                        ValueError, "checksum mismatch"):
                    self.read(cmd)
            path.write_bytes(original)
        self.query.unlink()
        with self.assertRaisesRegex(ValueError, "missing"):
            self.read()
        self.query.write_bytes(b"")
        path = self.parent / "manifest.json"
        manifest = json.loads(path.read_bytes())
        manifest["queries_hash"] = sha(b"")
        path.write_text(json.dumps(manifest))
        with self.assertRaisesRegex(ValueError, "share_id"):
            self.read()

    def test_resealed_unsafe_templates(self):
        original = self.query.read_text()
        prefix = original.split('"""')[0]
        for text in ("ASK {}", "CONSTRUCT {} WHERE {}", "DESCRIBE <urn:a>",
                     "SELECT * FROM <file:///no> WHERE {}",
                     "SELECT * FROM NAMED <urn:a> WHERE {}",
                     "SELECT * WHERE { sErViCe SILENT ?server { ?s ?p ?o } }",
                     "SELECT * WHERE { FILTER EXISTS { SERVICE <urn:a> { ?s ?p ?o } } }",
                     "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } }"):
            self.query.write_text(prefix + '"""' + text + '""" .')
            self.seal()
            with self.subTest(text=text), self.assertRaisesRegex(ValueError, "SELECT"):
                self.read()
        self.query.write_text(original.replace('queryForm "SELECT"', 'queryForm "ASK"'))
        self.seal()
        with self.assertRaisesRegex(ValueError, "SELECT"):
            self.read("questions")
        args = argparse.Namespace(parent=self.parent, quipu=self.query, sha256="",
                                  output=self.root / "delta.zip")
        (self.root / "write").mkdir()
        with patch.object(record, "producer"), patch.object(record.subprocess, "run") as cli:
            with self.assertRaisesRegex(ValueError, "SELECT"):
                record.record(args, self.root / "write")
            cli.assert_not_called()
        pendant.local_select('PREFIX a: <urn:test:> SELECT ("SERVICE" AS ?x) WHERE {}')

    def test_write_pins(self):
        args = ["P", "urn:a", "text", "--quipu", "cli", "--policy", str(self.query),
                "--policy-shapes", str(self.query), "--output", "unused"]
        pins = dict.fromkeys(offline.WRITE, offline.digest(self.query.read_bytes()))
        with patch.object(record, "record") as invoke:
            record.main(args, pins)
            invoke.assert_called_once()
            for key in ("policy", "policy_shapes"):
                with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                    record.main(args, {**pins, key: "0" * 64})
            invoke.assert_called_once()
        with patch.object(record.platform, "system", return_value="Linux"), \
             patch.object(record.platform, "machine", return_value="x86_64"), \
             patch.object(record.platform, "libc_ver", return_value=("glibc", "")):
            self.assertEqual(record.producer(self.query, pins["quipu"]), self.query)
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                record.producer(self.query, "0" * 64)

    def test_isolated_answer(self):
        # Temporary import fixtures from installed Python sources only. These
        # exercise zipimport without installing or distributing dependencies.
        pins = {name: offline.digest((SKILL / name).read_bytes()) for name in offline.SOURCES}
        for name in offline.WHEELS:
            package, version, *_ = name.split("-")
            dist = metadata.distribution(package)
            self.assertEqual(dist.version, version)
            source = Path(dist.locate_file(package))
            path = self.root / name
            with zipfile.ZipFile(path, "x") as wheel:
                for file in sorted(source.rglob("*.py")):
                    wheel.write(file, file.relative_to(source.parent))
                wheel.writestr(f"{package}-{version}.dist-info/METADATA",
                               f"Name: {package}\nVersion: {version}\n")
            pins[name] = offline.digest(path.read_bytes())
        lock = self.root / "pins.json"
        lock.write_text(json.dumps(pins))
        pin = offline.digest(lock.read_bytes())
        output = self.root / "skill.zip"
        subprocess.run([sys.executable, "-IS", SKILL / "offline.py", "build", self.root,
                        pin, output], check=True, stdout=subprocess.PIPE)
        with zipfile.ZipFile(output) as package:
            package.extractall(self.root)
        runner = self.root / "carry-a-pendant/offline.py"
        result = subprocess.run([sys.executable, "-IS", runner, "run", pin, "ask",
                                 self.parent, "labels"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["rows"], [{"label": "Alpha"}])

    def test_bundle(self):
        pins = {name: offline.digest((SKILL / name).read_bytes()) for name in offline.SOURCES}
        for name in offline.WHEELS:
            path = self.root / name
            with zipfile.ZipFile(path, "x") as wheel:
                wheel.writestr("synthetic.py", "pass")
            pins[name] = offline.digest(path.read_bytes())
        lock = self.root / "pins.json"
        lock.write_text(json.dumps(pins))
        pin = offline.digest(lock.read_bytes())
        output = self.root / "skill.zip"

        def run(script, *args, fails=True):
            result = subprocess.run([sys.executable, "-IS", script, *args],
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode != 0, fails, result.stderr)
            return result.stderr if fails else result.stdout.strip()

        build = (SKILL / "offline.py", "build", self.root, pin, output)
        self.assertEqual(run(*build, fails=False), offline.digest(output.read_bytes()))
        with zipfile.ZipFile(output) as package:
            package.extractall(self.root)
        root = self.root / "carry-a-pendant"
        script = root / "offline.py"
        self.assertIn("read-only", run(script, "run", pin, "record"))
        self.assertIn("No module named", run(script, "run", pin, "questions", self.parent))
        for name in (*offline.WHEELS, *offline.SOURCES, "pins.json"):
            path = root / name
            original = path.read_bytes()
            path.write_bytes(original + b" ")
            self.assertIn(name + " checksum mismatch",
                          run(script, "run", pin, "info", self.parent))
            path.write_bytes(original)
        (self.root / offline.WHEELS[0]).write_bytes(b"changed")
        output.unlink()
        self.assertIn("checksum mismatch", run(*build))
        self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
