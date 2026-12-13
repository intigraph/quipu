//! Machine-readable adapter for the W3C SHACL conformance harness.
//!
//! Default mode validates one data graph whole (`quipu::validate_shapes`).
//! `--write-path` (aegis-1c8q) instead drives the same data through the real
//! `/knot` write path in several splits, so a constraint the write gate judges
//! differently from whole-graph validation shows up as a divergence.

use std::collections::BTreeMap;
use std::env;
use std::fs;

use oxrdf::Triple;
use oxrdfio::{RdfFormat, RdfParser};
use serde_json::{Value, json};

#[path = "shacl_conformance/expression.rs"]
mod expression;
#[path = "shacl_conformance/rdf.rs"]
mod rdf;

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("{message}");
    std::process::exit(2);
}

/// The data graph as absolute N-Triples lines, parsed against the fixture's own
/// location so relative IRIs resolve the same way on every path.
fn triples(data: &str, base: &str) -> Vec<Triple> {
    RdfParser::from_format(RdfFormat::Turtle)
        .with_base_iri(base)
        .unwrap_or_else(|e| fail(format!("base IRI: {e}")))
        .for_reader(data.as_bytes())
        .map(|quad| {
            let quad = quad.unwrap_or_else(|e| fail(format!("data parse error: {e}")));
            Triple::new(quad.subject, quad.predicate, quad.object)
        })
        .collect()
}

fn ntriples(triples: &[&Triple]) -> String {
    let mut out = String::new();
    for triple in triples {
        out.push_str(&triple.to_string());
        out.push_str(" .\n");
    }
    out
}

/// One write through the real `/knot` handler. Only a SHACL judgement is a
/// verdict: the gate's `conforms: false`, or a `ValidationFailed` raised inside
/// the write. Any other error means the gate could not judge the write, so
/// `accepted` is null rather than false; otherwise an unavailable store would
/// score as a correct rejection of every invalid case (aegis-1c8q review F1).
fn knot(store: &mut quipu::Store, shapes: &str, turtle: &str) -> Value {
    let input = json!({
        "turtle": turtle,
        "shapes": shapes,
        "timestamp": "2026-01-01T00:00:00Z",
    });
    match quipu::tool_knot(store, &input) {
        Ok(result) if result["conforms"] == json!(false) => {
            json!({"accepted": false, "rejection": "shacl", "issues": result["issues"],
                "hint": result["hint"]})
        }
        Ok(result) => json!({"accepted": true, "count": result["count"]}),
        Err(error @ quipu::Error::ValidationFailed { .. }) => {
            json!({"accepted": false, "rejection": "shacl", "error": error.to_string()})
        }
        Err(error) => json!({"accepted": null, "error": error.to_string()}),
    }
}

/// A split's verdict: null without at least one actual SHACL judgement.
fn mode_verdict(writes: &[Value]) -> Value {
    if writes.is_empty() || writes.iter().any(|w| w["accepted"].is_null()) {
        Value::Null
    } else {
        json!(writes.iter().all(|w| w["accepted"] == json!(true)))
    }
}

/// The ordered chunks of one split strategy.
fn splits(all: &[Triple]) -> BTreeMap<&'static str, Vec<Vec<&Triple>>> {
    // Subjects in FIRST-APPEARANCE order, never sorted by their text: the parser
    // mints fresh labels for anonymous blank nodes on every run, so a text sort
    // made the split (and the gate) nondeterministic.
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    let mut subjects: Vec<Vec<&Triple>> = Vec::new();
    for triple in all {
        let next = subjects.len();
        let slot = *index.entry(triple.subject.to_string()).or_insert(next);
        if slot == next {
            subjects.push(Vec::new());
        }
        subjects[slot].push(triple);
    }
    let half = subjects.len().div_ceil(2);
    let first: Vec<&Triple> = subjects[..half].iter().flatten().copied().collect();
    let second: Vec<&Triple> = subjects[half..].iter().flatten().copied().collect();
    let mut out = BTreeMap::new();
    out.insert("single", vec![all.iter().collect()]);
    out.insert("subject_halves", vec![first.clone(), second.clone()]);
    out.insert("subject_halves_reversed", vec![second, first]);
    out.insert("per_subject", subjects.clone());
    out.insert("per_subject_reversed", subjects.into_iter().rev().collect());
    // One write per triple: the only split that puts two values of the SAME
    // focus node in different writes, which is what a cross-write cardinality
    // bug (PR697) needs. Subject-level splits keep a node's values together.
    out.insert("per_triple", all.iter().map(|t| vec![t]).collect());
    out.insert(
        "per_triple_reversed",
        all.iter().rev().map(|t| vec![t]).collect(),
    );
    out
}

fn write_path(shapes: &str, data: &str, base: &str, atomic_document: bool) -> Value {
    let all = triples(data, base);
    let whole = ntriples(&all.iter().collect::<Vec<_>>());
    let batch = quipu::validate_shapes(shapes, &whole).map_or_else(
        |e| json!({"error": e.to_string()}),
        |report| json!({"conforms": report.conforms}),
    );
    let mut modes = serde_json::Map::new();
    for (name, chunks) in splits(&all) {
        let mut store =
            quipu::Store::open_in_memory().unwrap_or_else(|e| fail(format!("store: {e}")));
        let writes: Vec<Value> = chunks
            .iter()
            .filter(|chunk| !chunk.is_empty())
            .map(|chunk| knot(&mut store, shapes, &ntriples(chunk)))
            .collect();
        let mut mode = json!({"conforms": mode_verdict(&writes), "writes": writes});
        if atomic_document {
            // Chunks are a transport/staging detail, not separately committed
            // RDF documents. Preserve their shared blank-node labels and judge
            // the completed document once through the SAME real write gate.
            let document: String = chunks.iter().map(|chunk| ntriples(chunk)).collect();
            let mut atomic = quipu::Store::open_in_memory()
                .unwrap_or_else(|e| fail(format!("atomic store: {e}")));
            mode["atomic"] = knot(&mut atomic, shapes, &document);
        }
        modes.insert(name.to_string(), mode);
    }
    // Deliberately weak positive control: every triple validated ALONE, with no
    // store at all. It must keep diverging on a cross-write cardinality case even
    // after the real write gate is fixed, so the harness can always show that it
    // still detects a divergence (a run without it is UNKNOWN, not clean).
    let control = all.iter().all(|triple| {
        quipu::validate_shapes(shapes, &ntriples(&[triple])).is_ok_and(|report| report.conforms)
    });
    json!({
        "triples": all.len(),
        "batch": batch,
        "modes": modes,
        "control_payload_only": {"conforms": control},
    })
}

fn main() {
    let mut args = env::args().skip(1);
    let (mut shapes, mut data, mut base, mut write, mut atomic) = (None, None, None, false, false);
    let (mut inspect, mut shapes_base, mut expression_case) = (None, None, None);
    let mut full_report = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--shapes" => shapes = args.next(),
            "--data" => data = args.next(),
            "--base" => base = args.next(),
            "--shapes-base" => shapes_base = args.next(),
            "--inspect" => inspect = args.next(),
            "--eval-node-expr" => expression_case = args.next(),
            "--report-rdf" => full_report = true,
            "--write-path" => write = true,
            "--atomic-document" => atomic = true,
            _ => fail(format!("unknown argument: {arg}")),
        }
    }
    if let Some(entry) = expression_case {
        let path = data.unwrap_or_else(|| fail("--eval-node-expr requires --data"));
        let text = fs::read_to_string(&path).unwrap_or_else(|e| fail(e));
        let base = base.unwrap_or_else(|| format!("file://{path}"));
        match expression::evaluate(&text, &base, &entry) {
            Ok(value) => println!("{value}"),
            Err(error) => fail(error),
        }
        return;
    }
    if let Some(path) = inspect {
        let text = fs::read_to_string(&path).unwrap_or_else(|e| fail(format!("read: {e}")));
        let base = base.unwrap_or_else(|| format!("file://{path}"));
        println!("{}", rdf::inspect(&text, &base));
        return;
    }
    let (Some(shapes), Some(data)) = (shapes, data) else {
        fail(
            "usage: quipu-shacl-conformance --shapes <ttl> --data <ttl> \
             [--base <iri> --shapes-base <iri>] [--write-path [--atomic-document]] \
             | --inspect <ttl> --base <iri>",
        );
    };
    let normalize = base.is_some();
    let base = base.unwrap_or_else(|| format!("file://{data}"));
    let shapes =
        fs::read_to_string(shapes).unwrap_or_else(|e| fail(format!("shapes read error: {e}")));
    let data = fs::read_to_string(data).unwrap_or_else(|e| fail(format!("data read error: {e}")));
    // Explicit fixture bases apply to both paths and to separate shapes files.
    let (shapes, data) = if normalize {
        let s = triples(&shapes, shapes_base.as_deref().unwrap_or(&base));
        let d = triples(&data, &base);
        (
            ntriples(&s.iter().collect::<Vec<_>>()),
            ntriples(&d.iter().collect::<Vec<_>>()),
        )
    } else {
        (shapes, data)
    };
    if write {
        println!("{}", write_path(&shapes, &data, &base, atomic));
        return;
    }
    if full_report {
        let report = quipu::Validator::from_turtle(&shapes)
            .and_then(|v| v.validate_report_turtle(data.as_bytes()))
            .unwrap_or_else(|e| fail(e));
        // The data and shapes graphs exactly as validated, in the label space
        // the engine saw, so the harness can judge which fixture blank node or
        // triple term a report reference names, not just the report's shape.
        let mut out = rdf::inspect(&report, &base);
        out["data"] = rdf::inspect(&data, &base)["triples"].take();
        out["shapes"] = rdf::inspect(&shapes, &base)["triples"].take();
        println!("{out}");
        return;
    }
    match quipu::validate_shapes(&shapes, &data) {
        Ok(report) => println!(
            "{}",
            serde_json::to_string(&report).expect("serializable report")
        ),
        Err(error) => {
            eprintln!("validation error: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.org/> .\n\
        ex:S a sh:NodeShape ; sh:targetClass ex:P ; sh:property [ sh:path ex:name ; sh:minCount 1 ] .\n";

    fn write(turtle: &str) -> Value {
        let mut store = quipu::Store::open_in_memory().unwrap();
        knot(&mut store, SHAPES, turtle)
    }

    #[test]
    fn a_conforming_write_is_accepted() {
        let w = write(
            "<http://example.org/a> a <http://example.org/P> ; <http://example.org/name> \"a\" .",
        );
        assert_eq!(w["accepted"], json!(true), "{w}");
    }

    #[test]
    fn a_shacl_violation_is_a_rejection_verdict() {
        let w = write("<http://example.org/a> a <http://example.org/P> .");
        assert_eq!(w["accepted"], json!(false), "{w}");
        assert_eq!(w["rejection"], json!("shacl"), "{w}");
        let hint = w["hint"].as_str().expect("write-gate diagnostic");
        assert!(hint.contains("own post-state") && hint.contains("one complete document"));
        assert!(
            w["issues"]
                .as_array()
                .is_some_and(|issues| !issues.is_empty()),
            "{w}"
        );
    }

    #[test]
    fn together_only_chunks_commit_once_or_leave_no_data() {
        let mut store = quipu::Store::open_in_memory().unwrap();
        let first = "<http://example.org/a> a <http://example.org/P> .\n";
        let second = "<http://example.org/a> <http://example.org/name> \"a\" .\n";
        // A missing required property is a real violation, not over-refusal.
        assert_eq!(knot(&mut store, SHAPES, first)["accepted"], json!(false));
        if let Some(id) = store.lookup("http://example.org/a").unwrap() {
            assert!(store.entity_facts(id).unwrap().is_empty());
        }
        // Assemble the complete document BEFORE invoking the existing atomic
        // gate. No invalid intermediate chunk becomes committed data.
        let result = quipu::tool_knot(
            &mut store,
            &json!({
                "turtle": format!("{first}{second}"), "shapes": SHAPES,
                "timestamp": "2026-01-01T00:00:00Z",
            }),
        )
        .unwrap();
        assert_eq!(result["conforms"], json!(true), "{result}");
        assert_eq!(result["count"], json!(2), "{result}");
        let id = store.lookup("http://example.org/a").unwrap().unwrap();
        assert_eq!(store.entity_facts(id).unwrap().len(), 2);
    }

    #[test]
    fn an_invalid_completed_document_is_not_an_atomic_escape_hatch() {
        let shapes = SHAPES.replace("sh:minCount 1", "sh:minCount 1 ; sh:maxCount 1");
        let mut store = quipu::Store::open_in_memory().unwrap();
        let document = "<http://example.org/a> a <http://example.org/P> ; \
            <http://example.org/name> \"a\", \"b\" .";
        assert_eq!(
            knot(&mut store, &shapes, document)["accepted"],
            json!(false)
        );
        if let Some(id) = store.lookup("http://example.org/a").unwrap() {
            assert!(store.entity_facts(id).unwrap().is_empty());
        }
    }

    #[test]
    fn an_error_that_is_not_a_shacl_judgement_is_no_verdict() {
        // Unparseable data never reaches the gate: it must not score as a rejection.
        let w = write("<http://example.org/a> <<< not turtle");
        assert!(w["accepted"].is_null(), "{w}");
        assert!(w.get("rejection").is_none(), "{w}");
        assert!(w["error"].is_string(), "{w}");
    }

    #[test]
    fn one_unjudged_write_makes_the_whole_split_unknown() {
        let ok = json!({"accepted": true});
        let rejected = json!({"accepted": false, "rejection": "shacl"});
        let unjudged = json!({"accepted": null, "error": "database is locked"});
        assert_eq!(mode_verdict(&[ok.clone(), ok.clone()]), json!(true));
        assert_eq!(mode_verdict(&[ok.clone(), rejected.clone()]), json!(false));
        assert!(mode_verdict(&[rejected, unjudged.clone()]).is_null());
        assert!(mode_verdict(&[ok, unjudged]).is_null());
    }

    #[test]
    fn an_empty_fixture_does_not_claim_write_gate_conformance() {
        let result = write_path(SHAPES, "", "https://example.org/empty.ttl", false);
        assert_eq!(result["batch"]["conforms"], json!(true));
        for mode in result["modes"].as_object().unwrap().values() {
            assert_eq!(mode["writes"], json!([]));
            assert!(mode["conforms"].is_null(), "{mode}");
        }
    }
}
