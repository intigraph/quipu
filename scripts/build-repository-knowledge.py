#!/usr/bin/env python3
"""Render reviewed summaries onto existing indexed pointers, never new identities."""

import datetime
import hashlib
import json
from pathlib import Path
import re
import warnings
from urllib.parse import quote

A = "http://aegis.gastown.local/ontology/"
RDF = "http://www.w3.org/1999/02/22-rdf-syntax-ns#"
RDFS = "http://www.w3.org/2000/01/rdf-schema#"
PROV = "http://www.w3.org/ns/prov#"
XSD = "http://www.w3.org/2001/XMLSchema#"
KINDS = {"idea", "interface", "decision", "start-here"}
PROPERTIES = {"interfaceKind", "publicName", "status", "supersessionStatus", "startHereOrder", "glossaryTerm"}


def source_hash(source, record):
    path = record["source"]
    witness = source / path
    if (Path(path).is_absolute() or ".." in Path(path).parts
            or not witness.resolve().is_relative_to(source.resolve())):
        raise ValueError("source witness changed: " + path)
    digest = hashlib.sha256(witness.read_bytes()).hexdigest()
    if (record.get("source_hash_mode") != "release-bytes"
            or "source_sha256" in record):
        raise ValueError("unknown or mixed source hash mode: " + path)
    # CI and release builds derive byte provenance from their checkout. This
    # never renews the human review time or attests to summary correctness.
    return digest


def review_window(text, age, now):
    """Return the reviewAfter instant for one explicit human review time."""
    if not isinstance(text, str) or not text.endswith("Z"):
        raise ValueError("freshness requires an explicit UTC review time and positive seconds")
    reviewed = datetime.datetime.fromisoformat(text.replace("Z", "+00:00"))
    if type(age) is not int or age <= 0:
        raise ValueError("freshness requires an explicit UTC review time and positive seconds")
    if reviewed > now:
        raise ValueError("freshness review time is in the future: " + text)
    return reviewed + datetime.timedelta(seconds=age)


def render(source, revision, lookup, now=None):
    source = Path(source)
    if not re.fullmatch("[0-9a-f]{40}", revision):
        raise ValueError("release revision must be explicit")
    now = now or datetime.datetime.now(datetime.timezone.utc)
    registry = json.loads((source / "docs/knowledge/repository-knowledge.json").read_text())
    age = registry["max_age_seconds"]
    review_window(registry["reviewed_at"], age, now)
    expired = []
    warnings.warn(
        "Source witnesses regenerated from build bytes; review curated summaries "
        "for source changes. Summary review dates are unchanged.",
        UserWarning,
    )
    records = registry["records"]
    if {record["kind"] for record in records} != KINDS:
        raise ValueError("ideas/interfaces/decisions/start-here inventory incomplete")
    lines, seen = [], set()

    def fact(subject, predicate, obj, iri=False, datatype=None):
        if iri:
            if not re.fullmatch(r'[^\s<>"{}|\\^`]+:[^\s<>"{}|\\^`]*', obj):
                raise ValueError("invalid referenced IRI")
            value = "<" + obj + ">"
        else:
            value = json.dumps(str(obj), ensure_ascii=False)
            if datatype:
                value += "^^<" + datatype + ">"
        lines.append("<" + subject + "> <" + predicate + "> " + value + " .")

    for record in records:
        path = record["source"]
        digest = source_hash(source, record)
        subject = record["subject"]
        bases = (A + "doc/quipu/" + quote(path, safe=""), A + "code/quipu/" + quote(path, safe=""))
        if not any(subject == base or subject.startswith(base + "#") for base in bases):
            raise ValueError("subject is not the source-backed indexed pointer")
        # lookup must use the actual index: a deterministic-looking guessed IRI
        # is not an identity proof. Never mint another node when it is absent.
        label = lookup(subject)
        if not isinstance(label, str) or not label:
            raise ValueError("source pointer absent or ambiguous in actual index: " + subject)
        if (subject, record["kind"]) in seen:
            raise ValueError("duplicate knowledge record")
        seen.add((subject, record["kind"]))
        if record.get("type") not in ("Concept", "DecisionRecord", None):
            raise ValueError("unsupported knowledge type")
        fact(subject, RDFS + "label", label)
        fact(subject, A + "filePath", path)
        if record.get("type"):
            fact(subject, RDF + "type", A + record["type"], iri=True)
        summary = record["summary"]
        if (
            not summary.strip()
            or len(summary) > 1000
            or re.search(r"\b[\w-]+\.(?:svc|lan)\b|/home/|\baegis-[A-Za-z0-9]", summary)
        ):
            raise ValueError("unreviewed or private summary")
        fact(subject, RDFS + "comment", summary)
        fact(subject, A + "knowledgeKind", record["kind"])
        fact(subject, A + "sourceHash", digest)
        # A record reviewed on its own carries its own date; the rest inherit
        # the registry-wide review. The build never renews either.
        reviewed_at = record.get("reviewed_at", registry["reviewed_at"])
        after = review_window(reviewed_at, age, now)
        if after <= now:
            expired.append(path)
        fact(subject, A + "reviewAfter", after.isoformat().replace("+00:00", "Z"),
             datatype=XSD + "dateTime")
        fact(subject, A + "maxAge", age, datatype=XSD + "integer")
        fact(subject, "http://purl.org/dc/terms/modified", reviewed_at, datatype=XSD + "dateTime")
        fact(
            subject,
            PROV + "wasDerivedFrom",
            "https://github.com/scbrown/quipu/blob/" + revision + "/" + path,
            iri=True,
        )
        properties = record.get("properties", {})
        required = {
            "interface": {"interfaceKind", "publicName"},
            "decision": {"status", "supersessionStatus"},
        }.get(record["kind"], set())
        if not isinstance(properties, dict) or any(
            not isinstance(properties.get(key), str) or not properties[key].strip()
            for key in required
        ):
            raise ValueError("required metadata missing for " + record["kind"])
        for key, value in properties.items():
            if key not in PROPERTIES:
                raise ValueError("unknown content property")
            if key == "startHereOrder":
                if not str(value).isdigit() or int(value) <= 0:
                    raise ValueError("start-here order must be a positive integer")
                fact(subject, A + key, int(value), datatype=XSD + "integer")
            else:
                fact(subject, A + key, value)
        for dependency in record.get("depends_on", []):
            fact(subject, A + "depends_on", dependency, iri=True)
        for term in record.get("see_also", []):
            fact(subject, RDFS + "seeAlso", term, iri=True)
    if expired:
        # Expired review stays visible in the pendant rather than being renewed.
        warnings.warn(
            "Curated summaries past reviewAfter; re-review and re-date them in "
            "docs/knowledge/repository-knowledge.json: " + ", ".join(sorted(set(expired))),
            UserWarning,
        )
    return "\n".join(sorted(set(lines))) + "\n"
