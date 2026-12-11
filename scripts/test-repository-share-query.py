#!/usr/bin/env python3
"""Private corpus controls for Bobbin's copied pointer-only release query.

# arming: agent-invoked; run before publishing the repository-pendant source.
"""

import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from rdflib import Graph, Literal, Namespace, RDF, RDFS, URIRef

A = Namespace("http://aegis.gastown.local/ontology/")
CODE = Namespace(str(A) + "code/quipu/")
DOC = Namespace(str(A) + "doc/quipu/")
QUERY = (Path(__file__).resolve().parents[1] / "queries/repository-share-quipu.rq").read_text()
OWL = Namespace("http://www.w3.org/2002/07/owl#")
W3ID = "https://w3id.org/intigraph/"
IDEA = "https://quipu.dev/knowledge/"


def public(node):
    """The public name the release query gives an internal entity IRI."""
    text = str(node)
    for kind in ("code", "doc", "chunk"):
        prefix = f"{A}{kind}/"
        if text.startswith(prefix):
            repo, rest = text[len(prefix):].split("/", 1)
            return URIRef(f"{W3ID}{repo}/id/{kind}/{rest}")
    if text.startswith(f"{A}repo_"):
        return URIRef(f"{W3ID}{text[len(str(A)) + 5:]}/id/repo")
    if text.startswith(IDEA) and not text.startswith(IDEA + "publication-policy/"):
        return URIRef(f"{W3ID}quipu/id/idea/{text[len(IDEA):]}")
    return node


def published(triples):
    """Rename subjects and non-class objects; former names are not published."""
    out = set()
    for s, p, o in triples:
        obj = o if p == RDF.type or not isinstance(o, URIRef) else public(o)
        out.add((public(s), p, obj))
    return out


class CompetencyQueries(unittest.TestCase):
    def test_every_shipped_question_is_nonempty_on_the_minted_corpus(self):
        import json
        root = Path(__file__).resolve().parents[1]
        spec = importlib.util.spec_from_file_location(
            "knowledge_competency", root / "scripts/build-repository-knowledge.py")
        generator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(generator)
        corpus = Graph().parse(data=generator.render(root, "a" * 40, lambda _: "indexed"), format="turtle")
        published_corpus = corpus.query(QUERY).graph
        self.assertGreater(len(published_corpus), 0)
        definitions = json.loads((root / "docs/knowledge/stored-queries.json").read_text())
        self.assertEqual(len(definitions), 5)
        for definition in definitions:
            with self.subTest(query=definition["name"]):
                self.assertGreater(len(list(published_corpus.query(definition["template"]))), 0)

    def test_start_here_answers_in_its_declared_reading_order(self):
        import json
        root = Path(__file__).resolve().parents[1]
        spec = importlib.util.spec_from_file_location(
            "start_here_order", root / "scripts/build-repository-knowledge.py")
        generator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(generator)
        corpus = Graph().parse(data=generator.render(root, "a" * 40, lambda _: "indexed"), format="turtle")
        published_corpus = corpus.query(QUERY).graph
        records = json.loads((root / "docs/knowledge/repository-knowledge.json").read_text())
        declared = sorted(int(r["properties"]["startHereOrder"]) for r in records["records"]
                          if "startHereOrder" in r.get("properties", {}))
        self.assertEqual(len(declared), len(set(declared)), "start-here ranks must be distinct")
        template = next(q["template"] for q in json.loads(
            (root / "docs/knowledge/stored-queries.json").read_text())
            if q["name"] == "repository_start_here")
        # The reading order is the rank, not the subject IRI; the IRI only breaks ties.
        self.assertIn("ORDER BY ?order ?s", template)
        first = [(int(row.order), str(row.s)) for row in published_corpus.query(template)]
        self.assertEqual([order for order, _ in first], declared)
        self.assertEqual(first, [(int(row.order), str(row.s)) for row in published_corpus.query(template)])


    @unittest.skipUnless(os.environ.get("QUIPU_TEST_BIN"), "requires an existing native artifact")
    def test_native_registry_answers_and_each_empty_question_stops_release(self):
        import repository_competency
        root = Path(__file__).resolve().parents[1]
        def load(name, file):
            spec = importlib.util.spec_from_file_location(name, root / "scripts" / file)
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            return module
        builder = load("native_competency_minter", "build-repository-share.py")
        generator = load("native_competency_knowledge", "build-repository-knowledge.py")
        corpus = Graph().parse(data=generator.render(root, "a" * 40, lambda _: "indexed"), format="turtle")
        public_corpus = corpus.query(QUERY).graph
        queries = repository_competency.definitions(root / "docs/knowledge/stored-queries.json", builder.public_name)
        with tempfile.TemporaryDirectory() as folder:
            private = Path(folder)
            data, database = private / "public.ttl", private / "receiver.db"
            data.write_text(public_corpus.serialize(format="turtle"))
            binary = os.environ["QUIPU_TEST_BIN"]
            builder.command([binary, "knot", data, "--db", database], cwd=private)
            qualified = [{**query, "name": "pack-fixture/" + query["name"]} for query in queries]
            builder.register_queries(binary, database, qualified)
            counts = repository_competency.verify_receiver(
                binary, database, queries, "pack-fixture", builder.local_mcp)
            self.assertTrue(all(count > 0 for count in counts.values()))
            print("native competency counts:", counts)
            for index, query in enumerate(qualified):
                empty = {**queries[index], "template":
                         query["template"].replace("WHERE {", "WHERE { FILTER(false)", 1)}
                self.assertNotEqual(empty["template"], query["template"])
                builder.register_queries(binary, database, [{**empty, "name": query["name"]}])
                expected = [*queries]
                expected[index] = empty

                def checked_mcp(binary, database, calls):
                    results = builder.local_mcp(binary, database, calls)
                    self.assertEqual(results[index]["sparql"], empty["template"])
                    self.assertEqual(results[index]["rows"], [])
                    self.assertEqual(results[index]["count"], 0)
                    self.assertIs(results[index]["truncated"], False)
                    self.assertIsNone(results[index].get("error"))
                    return results

                with self.subTest(empty=query["name"]):
                    with self.assertRaisesRegex(ValueError, "empty or incomplete: " + empty["name"]):
                        repository_competency.verify_receiver(
                            binary, database, expected, "pack-fixture", checked_mcp)
                builder.register_queries(binary, database, [query])

    def test_builder_loads_helper_from_its_own_release_checkout(self):
        import subprocess
        import sys
        builder = Path(__file__).resolve().with_name("build-repository-share.py")
        program = ("import importlib.util; "
                   "s=importlib.util.spec_from_file_location('release_builder', " + repr(str(builder)) + "); "
                   "m=importlib.util.module_from_spec(s); s.loader.exec_module(m); "
                   "print(m.repository_competency.__file__)")
        result = subprocess.run([sys.executable, "-I", "-c", program],
                                capture_output=True, text=True, check=True)
        self.assertEqual(Path(result.stdout.strip()), builder.with_name("repository_competency.py"))

    def test_minter_drift_and_each_legacy_filter_refuse(self):
        import copy
        import json
        import repository_competency
        root = Path(__file__).resolve().parents[1]
        spec = importlib.util.spec_from_file_location("competency_minter", root / "scripts/build-repository-share.py")
        builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(builder)
        path = root / "docs/knowledge/stored-queries.json"
        good = repository_competency.definitions(path, builder.public_name)
        with tempfile.TemporaryDirectory() as folder:
            candidate = Path(folder) / "queries.json"
            for index in range(len(good)):
                broken = copy.deepcopy(good)
                broken[index]["template"] = broken[index]["template"].replace(
                    builder.PUBLIC_ENTITY + "quipu/id/doc/", str(A) + "doc/quipu/")
                candidate.write_text(json.dumps(broken))
                with self.subTest(query=broken[index]["name"]):
                    with self.assertRaisesRegex(ValueError, "entity minter"):
                        repository_competency.definitions(candidate, builder.public_name)
            with self.assertRaisesRegex(ValueError, "entity minter"):
                repository_competency.definitions(path, lambda name: builder.public_name(name).replace(
                    builder.PUBLIC_ENTITY, "https://example.org/changed/"))

    def test_release_gate_checks_each_imported_query_and_preserves_failures(self):
        import copy
        import json
        import repository_competency
        root = Path(__file__).resolve().parents[1]
        queries = json.loads((root / "docs/knowledge/stored-queries.json").read_text())
        corpus = Graph()
        public_doc = Namespace(W3ID + "quipu/id/doc/")
        for triple in [
            (public_doc["idea"], RDF.type, A.Concept),
            (public_doc["idea"], RDFS.comment, Literal("idea")),
            (public_doc["interface"], A.interfaceKind, Literal("cli")),
            (public_doc["interface"], A.publicName, Literal("qp")),
            (public_doc["decision"], RDF.type, A.DecisionRecord),
            (public_doc["decision"], A.status, Literal("accepted")),
            (public_doc["start"], A.startHereOrder, Literal(1)),
            (public_doc["idea"], A.reviewAfter, Literal("2026-12-01T00:00:00Z")),
            (public_doc["idea"], A.maxAge, Literal(60)),
        ]:
            corpus.add(triple)
        answers = []
        for query in queries:
            rows = [{str(k): str(v) for k, v in row.asdict().items()}
                    for row in corpus.query(query["template"])]
            answers.append(dict(query="pack-fixture/" + query["name"], sparql=query["template"],
                                rows=rows, count=len(rows), truncated=False))
        def mcp(_binary, _database, calls):
            self.assertEqual(calls, [("quipu_ask", {"name": "pack-fixture/" + q["name"]}) for q in queries])
            return copy.deepcopy(answers)
        checked = repository_competency.verify_receiver("unused", "unused", queries, "pack-fixture", mcp)
        self.assertEqual(checked, {q["name"]: 1 for q in queries})
        for index, query in enumerate(queries):
            original = copy.deepcopy(answers[index])
            answers[index].update(rows=[], count=0)
            with self.subTest(empty=query["name"]):
                with self.assertRaisesRegex(ValueError, query["name"]):
                    repository_competency.verify_receiver("unused", "unused", queries, "pack-fixture", mcp)
            answers[index] = original
        for changes in [dict(truncated=True), dict(partial=True), dict(has_more=True),
                        dict(count=0), dict(count=True), dict(rows=None),
                        dict(error="refused"), dict(sparql="SELECT * WHERE { ?s ?p ?o }")]:
            original = copy.deepcopy(answers[0])
            answers[0].update(changes)
            with self.assertRaisesRegex(ValueError, "empty or incomplete"):
                repository_competency.verify_receiver("unused", "unused", queries, "pack-fixture", mcp)
            answers[0] = original
        for namespace in (None, "", "pack/escape"):
            with self.assertRaisesRegex(ValueError, "namespace"):
                repository_competency.verify_receiver("unused", "unused", queries, namespace, mcp)

class RepositoryQuery(unittest.TestCase):
    def test_pointer_corpus_and_private_boundaries(self):
        source = Graph()
        doc, chunk = DOC["README.md"], URIRef(str(A) + "chunk/quipu/README.md#C1")
        expected = {
            (doc, RDF.type, A.Document),
            (doc, A.filePath, Literal("README.md")),
            (chunk, RDF.type, A.Chunk),
            (chunk, A.inDocument, doc),
            (chunk, A.chunkOrder, Literal(0)),
            (chunk, A.mentions, Literal("Store")),
            (CODE["store.rs"], A.filePath, Literal("src/store.rs")),
        }
        for triple in expected:
            source.add(triple)
        blocked = {
            (chunk, A.content, Literal("body must not be exported")),
            (chunk, A.startLine, Literal(1)),
            (chunk, A.endLine, Literal(30)),
            (chunk, A.mentions, URIRef("https://example.org/resolved")),
            (DOC["private"], RDFS.label, Literal("aegis-private123")),
            (DOC["private"], RDF.type, A.Document),
            (URIRef(str(A) + "doc/other/README.md"), A.filePath, Literal("foreign")),
            (URIRef("urn:quipu:memory:private"), RDFS.label, Literal("memory")),
        }
        for triple in blocked:
            source.add(triple)
        result = set(source.query(QUERY).graph)
        self.assertEqual(result, published(expected))
        # No internal entity name is published as a subject or object.
        for s, p, o in result:
            self.assertFalse(str(s).startswith(str(A)), s)
            if isinstance(o, URIRef) and p != RDF.type:
                self.assertFalse(str(o).startswith(str(A)), o)

    def test_ideas_and_sssom_records_survive_without_identity_knots(self):
        source = Graph()
        S = Namespace("https://w3id.org/sssom/")
        record = URIRef("https://example.org/fixture/mapping")
        pointer = DOC["guide.md#idea"]
        other = URIRef("https://example.org/other/idea")
        expected = {
            (pointer, RDF.type, A.Concept),
            (pointer, RDFS.comment, Literal("Curated high-level idea")),
            (pointer, A.reviewAfter, Literal("2026-11-01T00:00:00Z")),
            (record, RDF.type, OWL.Axiom),
            (record, S.subject_id, pointer),
            (record, S.object_id, other),
            (record, S.predicate_id, URIRef("http://www.w3.org/2004/02/skos/core#closeMatch")),
            (record, S.mapping_justification, URIRef("https://w3id.org/semapv/vocab/LexicalMatching")),
        }
        for triple in expected:
            source.add(triple)
        # A source identity knot stays out, and no rename link ships either.
        source.add((pointer, OWL.sameAs, other))
        self.assertEqual(set(source.query(QUERY).graph), published(expected))

    def test_empty_is_empty_with_populated_positive(self):
        self.assertEqual(len(Graph().query(QUERY).graph), 0)
        source = Graph()
        triple = (DOC["README.md"], A.filePath, Literal("README.md"))
        source.add(triple)
        self.assertEqual(set(source.query(QUERY).graph), published({triple}))

    def test_public_names_are_the_same_in_every_repository(self):
        # Cross-repository references must land on the name the other
        # repository's pendant publishes, and context nodes keep one identity.
        source = Graph()
        Q = Namespace(IDEA)
        foreign = URIRef(str(A) + "doc/bobbin/README.md")
        directive = A["repo-embedded-knowledge-databases-directive-2026-09-03"]
        policy = URIRef(IDEA + "publication-policy/private-keys")
        for triple in [
            (DOC["README.md"], RDFS.seeAlso, foreign),
            (A.repo_quipu, RDF.type, A.GitRepo),
            (directive, A.applies_to, A.repo_quipu),
            (Q.vision, RDF.type, Q.Vision),
            (Q.vision, Q.guides, Q["single-writer"]),
            (Q["single-writer"], Q.governs, CODE["src%2Fstore.rs"]),
            (policy, RDF.type, A.InternalIdentifierPattern),
            (policy, RDFS.label, Literal("Private key headers")),
            (CODE["src%2Fstore.rs"], A.mentions, Literal(str(A) + "doc/quipu/x")),
        ]:
            source.add(triple)
        result = set(source.query(QUERY).graph)
        new_directive = URIRef(W3ID + "stack/id/repo-embedded-knowledge-databases-directive-2026-09-03")
        repo = URIRef(W3ID + "quipu/id/repo")
        self.assertIn((URIRef(W3ID + "quipu/id/doc/README.md"), RDFS.seeAlso,
                       URIRef(W3ID + "bobbin/id/doc/README.md")), result)
        # aegis-1o7r: no former-name alias is published for any entity.
        self.assertEqual({t for t in result if t[1] == OWL.sameAs}, set())
        self.assertIn((new_directive, A.applies_to, repo), result)
        vision = URIRef(W3ID + "quipu/id/idea/vision")
        self.assertIn((vision, RDF.type, Q.Vision), result)
        self.assertIn((vision, Q.guides, URIRef(W3ID + "quipu/id/idea/single-writer")), result)
        self.assertIn((URIRef(W3ID + "quipu/id/idea/single-writer"), Q.governs,
                       URIRef(W3ID + "quipu/id/code/src%2Fstore.rs")), result)
        # Review-pinned receiver policy names and literals are not renamed.
        self.assertIn((policy, RDFS.label, Literal("Private key headers")), result)
        self.assertIn((URIRef(W3ID + "quipu/id/code/src%2Fstore.rs"), A.mentions,
                       Literal(str(A) + "doc/quipu/x")), result)


    def test_build_refuses_every_alias_even_the_exact_former_name(self):
        spec = importlib.util.spec_from_file_location(
            "share_builder", Path(__file__).resolve().parents[1] / "scripts/build-repository-share.py")
        builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(builder)
        own = URIRef(str(A) + "doc/quipu/README.md")
        source = Graph()
        source.add((own, RDF.type, A.Document))
        source.add((own, A.filePath, Literal("README.md")))
        new = "https://w3id.org/intigraph/quipu/id/doc/README.md"
        same = "<http://www.w3.org/2002/07/owl#sameAs>"
        with tempfile.TemporaryDirectory() as work:
            export = Path(work) / "export.nt"
            export.write_bytes(source.query(QUERY).graph.serialize(format="nt", encoding="utf-8"))
            self.assertEqual(builder.verify_public_names(export), 1)
            refused = {
                "exact former name": f"<{new}> {same} <{own}> .",
                "arbitrary": f"<{new}> {same} <https://example.org/other> .",
                "mismatched path": f"<{new}> {same} <{A}doc/quipu/OTHER.md> .",
                "other repository": f"<{new}> {same} <{A}doc/bobbin/README.md> .",
                "reverse": f"<{own}> {same} <{new}> .",
                "public to public": f"<{new}> {same} <https://w3id.org/intigraph/quipu/id/doc/README.md> .",
                "second link": f"<{new}> {same} <{own}> .\n<{new}> {same} <{own}> .",
            }
            for name, line in refused.items():
                with self.subTest(name=name):
                    export.write_text(line + "\n")
                    with self.assertRaises(ValueError):
                        builder.verify_public_names(export)

    def test_unmapped_internal_names_refuse_in_any_position(self):
        # Gemini on #970: an internal name the query does not rename (a new
        # directive, say) must not pass as an object or a subject.
        spec = importlib.util.spec_from_file_location(
            "share_builder", Path(__file__).resolve().parents[1] / "scripts/build-repository-share.py")
        builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(builder)
        own = URIRef(str(A) + "doc/quipu/README.md")
        source = Graph()
        source.add((own, RDF.type, A.Document))
        source.add((own, A.filePath, Literal("README.md")))
        base = source.query(QUERY).graph.serialize(format="nt", encoding="utf-8").decode()
        new = "https://w3id.org/intigraph/quipu/id/doc/README.md"
        other = f"{A}other-directive-2026-11-01"
        see = "<http://www.w3.org/2000/01/rdf-schema#seeAlso>"
        label = "<http://www.w3.org/2000/01/rdf-schema#label>"
        with tempfile.TemporaryDirectory() as work:
            export = Path(work) / "export.nt"
            export.write_text(base)
            self.assertEqual(builder.verify_public_names(export), 1, "control: the clean export passes")
            for name, line in {
                "object": f"<{new}> {see} <{other}> .",
                "subject": f'<{other}> {label} "x" .',
            }.items():
                with self.subTest(name=name):
                    export.write_text(base + line + "\n")
                    with self.assertRaisesRegex(ValueError, "unrenamed"):
                        builder.verify_public_names(export)

    def test_names_the_query_cannot_rename_refuse_at_build(self):
        # The query and the verifier read the repository segment the same
        # way: a name the query leaves alone is refused, never published
        # under a w3id name the verifier would not derive back.
        spec = importlib.util.spec_from_file_location(
            "share_builder", Path(__file__).resolve().parents[1] / "scripts/build-repository-share.py")
        builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(builder)
        own = URIRef(str(A) + "doc/quipu/README.md")
        for name in (str(A) + "doc/my_repo/README.md", str(A) + "doc/quipu/"):
            source = Graph()
            source.add((own, RDF.type, A.Document))
            source.add((own, A.filePath, Literal("README.md")))
            source.add((own, RDFS.seeAlso, URIRef(name)))
            with self.subTest(name=name), tempfile.TemporaryDirectory() as work:
                result = source.query(QUERY).graph
                new = URIRef("https://w3id.org/intigraph/quipu/id/doc/README.md")
                self.assertIn((new, RDFS.seeAlso, URIRef(name)), result)
                export = Path(work) / "export.nt"
                export.write_bytes(result.serialize(format="nt", encoding="utf-8"))
                with self.assertRaisesRegex(ValueError, "unrenamed"):
                    builder.verify_public_names(export)
        idea = Graph()
        idea.add((own, RDF.type, A.Document))
        idea.add((own, RDFS.seeAlso, URIRef("https://quipu.dev/knowledge/")))
        self.assertIn((URIRef("https://w3id.org/intigraph/quipu/id/doc/README.md"), RDFS.seeAlso,
                       URIRef("https://quipu.dev/knowledge/")), idea.query(QUERY).graph)


if __name__ == "__main__":
    unittest.main()
