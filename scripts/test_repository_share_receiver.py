"""Native query output must not turn incomplete answers into empty success."""

import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch


SPEC = importlib.util.spec_from_file_location(
    "receiver", Path(__file__).with_name("verify-repository-share-receiver.py"),
)
RECEIVER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(RECEIVER)


class NativeReadTest(unittest.TestCase):
    def read(self, output):
        result = subprocess.CompletedProcess([], 0, output, "")
        with patch.object(RECEIVER, "run", return_value=result):
            return RECEIVER.iri_rows("fixture", "scratch.db", "SELECT ?iri WHERE {}")

    def test_complete_positive_and_empty_tables(self):
        self.assertEqual(self.read('iri\n----\n"urn:one"\n\n1 results\n'), ["urn:one"])
        self.assertEqual(self.read("iri\n----\n\n0 results\n"), [])

    def test_truncation_wrong_protocol_and_count_skew_refuse(self):
        for output in ('iri\n----\n"urn:one"', '{"rows":[]}',
                       'iri\n----\n"urn:one"\n\n0 results\n',
                       'iri\n----\n\n1 results\n'):
            with self.subTest(output=output), self.assertRaises(RuntimeError):
                self.read(output)


class InternalNameTest(unittest.TestCase):
    A = "http://aegis.gastown.local/ontology/"
    W = "https://w3id.org/intigraph/quipu/id/"
    SAME = "<http://www.w3.org/2002/07/owl#sameAs>"
    TYPE = "<http://www.w3.org/1999/02/22-rdf-syntax-ns#type>"

    def setUp(self):
        names = ["https://w3id.org/intigraph/camayoc/id/jobs/" + n
                 for n in ("capabilities", "verdict", "a", "job-2")]
        env = patch.dict(os.environ, QUIPU_SHARE_PUBLIC_NAMES=json.dumps(names))
        env.start()
        self.addCleanup(env.stop)

    def test_missing_invalid_and_unlisted_names_refuse(self):
        line = '<https://w3id.org/intigraph/example/id/jobs/a> <urn:label> "profile" .'
        for raw in (None, "", "[]", "{}", '[".*"]', '[null]', '["https://w3id.org/intigraph/example/id/jobs/b"]'):
            with patch.dict(os.environ, {}, clear=True):
                if raw is not None:
                    os.environ["QUIPU_SHARE_PUBLIC_NAMES"] = raw
                with self.assertRaises(RuntimeError):
                    self.check(line)

    def check(self, *lines):
        with tempfile.TemporaryDirectory() as work:
            export = Path(work) / "export.nt"
            export.write_text("\n".join(lines) + "\n")
            RECEIVER.internal_names(export)

    def positive(self):
        return [
            f"<{self.W}doc/README.md> {self.TYPE} <{self.A}Document> .",
            f"<{self.W}chunk/README.md#C1> <{self.A}inDocument> <{self.W}doc/README.md> .",
            f'<{self.W}chunk/README.md#C1> <{self.A}mentions> "{self.A}doc/quipu/x" .',
        ]

    def test_renamed_share_without_aliases_passes(self):
        self.check(*self.positive())
        # aegis-1o7r: a public subject needs no former-name link any more.
        self.check(*self.positive(), f"<{self.W}doc/unlinked.md> <{self.A}filePath> \"unlinked.md\" .")

    def test_camayoc_jobs_public_names_pass_as_subjects_and_objects(self):
        base = "https://w3id.org/intigraph/camayoc/id/jobs/"
        for name in ("capabilities", "verdict", "a", "job-2"):
            with self.subTest(name=name):
                self.check(f'<{base}{name}> <{self.A}label> "profile" .')
                self.check(*self.positive(),
                           f'<{self.W}doc/README.md> <{self.A}mentions> <{base}{name}> .')

    def test_jobs_object_does_not_count_as_a_public_subject(self):
        with self.assertRaisesRegex(RuntimeError, "no w3id entity names"):
            self.check('<https://example.org/source> <https://example.org/mentions> '
                       '<https://w3id.org/intigraph/camayoc/id/jobs/capabilities> .')

    def test_jobs_neighbours_variants_internal_names_and_aliases_refuse(self):
        root = "https://w3id.org/intigraph/"
        good = root + "camayoc/id/jobs/capabilities"
        for bad in (
            root + "camayoc/id/jobsx/capabilities",
            root + "camayoc/id/other/capabilities",
            root + "quipu/id/jobs/capabilities",
            root + "camayoc/id/jobs/",
            good + "/", good + "/nested", good + "?v=1", good + "#part",
            root + "camayoc/id/jobs/%63apabilities",
            root + "camayoc/id/jobs/capabilities%2F",
            root + "camayoc/id/jobs/../capabilities",
            root + "camayoc/id/jobs/Capabilities",
            root + "camayoc/id/jobs/job_name",
            root + "camayoc/id/jobs/2job",
            root + "camayoc/id/jobs/capabilitiés",
            self.A + "jobs/capabilities",
        ):
            for line in (f'<{bad}> <{self.A}label> "profile" .',
                         f'<{good}> <{self.A}mentions> <{bad}> .'):
                with self.subTest(line=line), self.assertRaises(RuntimeError):
                    self.check(*self.positive(), line)
        for target in (self.A + "jobs/capabilities", good, "https://example.org/alias"):
            with self.subTest(target=target), self.assertRaisesRegex(RuntimeError, "alias"):
                self.check(f'<{good}> {self.SAME} <{target}> .')

    def test_existing_public_families_still_pass(self):
        root = "https://w3id.org/intigraph/"
        for name in ("quipu/id/code/src%2Flib.rs", "bobbin/id/doc/README.md#intro",
                     "tambo/id/chunk/README.md#C1", "camayoc/id/repo",
                     "quipu/id/idea/vision"):
            with self.subTest(name=name):
                self.check(f'<{root}{name}> <{self.A}label> "entity" .')

    def test_internal_names_and_aliases_refuse(self):
        for bad in (
            [f"<{self.A}doc/quipu/README.md> {self.TYPE} <{self.A}Document> ."],
            [f"<{self.A}repo_quipu> {self.TYPE} <{self.A}GitRepo> ."],
            [f"<{self.W}chunk/x> <{self.A}inDocument> <{self.A}doc/quipu/README.md> ."],
            [f"<{self.W}doc/x> <{self.A}touchesRepo> <{self.A}repo_quipu> ."],
            [f"<{self.W}doc/y> {self.SAME} <{self.A}doc/quipu/z> ."],
            [f"<{self.W}doc/y> {self.SAME} <https://example.org/other> ."],
            # aegis-1o7r: even the exact former-name link is no longer published.
            [f"<{self.W}doc/README.md> {self.SAME} <{self.A}doc/quipu/README.md> ."],
            [f"<{self.W}chunk/README.md#C1> {self.SAME} <{self.A}chunk/quipu/README.md#C1> ."],
            # Unrenamed idea and directive names.
            ["<https://quipu.dev/knowledge/vision> <https://quipu.dev/knowledge/guides> "
             f"<{self.W}doc/README.md> ."],
            [f"<{self.W}doc/README.md> <http://www.w3.org/2000/01/rdf-schema#seeAlso> "
             f"<{self.A}repo-embedded-knowledge-databases-directive-2026-09-03> ."],
            # Former-name links the release query never writes.
            [f"<{self.W}idea/publication-policy/k> {self.SAME} "
             "<https://quipu.dev/knowledge/publication-policy/k> ."],
            [f"<https://w3id.org/intigraph/other-repo/id/doc/spoof.md> {self.SAME} "
             f"<{self.A}doc/quipu/README.md> ."],
            # The same forbidden triples in other valid N-Triples spellings.
            [f"<{self.W}doc/y>  {self.SAME} <https://example.org/other> ."],
            [f"<{self.W}doc/y>\t{self.SAME}\t<https://example.org/other>\t."],
            [f"<{self.W}doc/y>{self.SAME}<https://example.org/other>."],
            [f"<http://\\u0061egis.gastown.local/ontology/doc/quipu/x> {self.TYPE} <{self.A}Document> ."],
            [f"<{self.W}chunk/x> <{self.A}inDocument> <http://\\u0061egis.gastown.local/ontology/doc/quipu/x> ."],
            # Not N-Triples at all: refuse rather than skip.
            [f"<{self.W}doc/y> {self.SAME} https://example.org/other ."],
        ):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                self.check(*self.positive(), *bad)
        with self.assertRaises(RuntimeError):
            self.check()


if __name__ == "__main__":
    unittest.main()
