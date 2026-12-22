//! Offline paired controls. No network, model downloads or production store.
use crate::{Store, tool_search};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Instant;

#[cfg(feature = "owl")]
mod comparison;
mod scoring;
mod tuning;
use scoring::*;
use tuning::Variant;

const DEV: &str = include_str!("../tests/fixtures/agent-search/dev.json");
const WORKLOAD: &str = include_str!("../tests/fixtures/agent-search/workload.json");
const NS: &str = "https://example.org/arch/";
const MODES: [&str; 3] = ["keyword", "semantic", "hybrid"];

fn verify_fixture(name: &str, embedded: &str, reference: &[u8]) {
    let digest = Sha256::digest(embedded);
    assert_eq!(digest, Sha256::digest(reference), "fixture drift in {name}");
    println!("{name} sha256={digest:x}");
}

const FROZEN_DEV: &[u8] = include_bytes!("../tests/fixtures/agent-search/frozen-v1/dev.json");

#[test]
#[should_panic(expected = "fixture drift in dev")]
fn edited_fixture_fails_against_freeze() {
    verify_fixture("dev", &format!("{DEV} "), FROZEN_DEV);
}

fn freeze() {
    let revision = std::env::var_os("AGENT_SEARCH_REV");
    for (name, embedded, frozen) in [
        ("dev", DEV, FROZEN_DEV),
        (
            "holdout",
            include_str!("../tests/fixtures/agent-search/holdout.json"),
            include_bytes!("../tests/fixtures/agent-search/frozen-v1/holdout.json"),
        ),
        (
            "workload",
            WORKLOAD,
            include_bytes!("../tests/fixtures/agent-search/frozen-v1/workload.json"),
        ),
    ] {
        if let Some(revision) = &revision {
            let revision = revision.to_str().expect("invalid AGENT_SEARCH_REV");
            let spec = format!("{revision}:tests/fixtures/agent-search/{name}.json");
            let blob = std::process::Command::new("git")
                .args(["cat-file", "blob", &spec])
                .output()
                .expect("read frozen fixture");
            assert!(blob.status.success(), "missing frozen fixture {spec}");
            verify_fixture(name, embedded, &blob.stdout);
        } else {
            verify_fixture(name, embedded, frozen);
        }
    }
}

// Fixed bag of words, with a bias dimension for out-of-vocabulary queries.
fn vector(text: &str) -> Vec<f32> {
    let lower = text.to_ascii_lowercase();
    let mut v = vec![0.1];
    for term in [
        "embedding",
        "engine",
        "inference",
        "cost",
        "reduce",
        "model",
        "policy",
        "deployment",
        "handoff",
        "review",
        "export",
    ] {
        v.push(if lower.contains(term) { 1.0 } else { 0.0 });
    }
    v
}

fn store_for(facts: &[Value], at: &str) -> Store {
    indexed_store(facts, at, |_, _, text| text)
}

fn indexed_store(
    facts: &[Value],
    at: &str,
    document: impl Fn(&Store, i64, String) -> String,
) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.initialize_lexical_index().unwrap();
    let mut ttl = String::new();
    let mut docs = std::collections::BTreeMap::<String, String>::new();
    for f in facts {
        let (s, p, o) = (string(&f[1]), string(&f[2]), string(&f[3]));
        if matches!(p, "subClassOf" | "subPropertyOf") {
            continue;
        }
        let pred = match p {
            "type" => "http://www.w3.org/1999/02/22-rdf-syntax-ns#type".into(),
            "label" | "comment" => format!("http://www.w3.org/2000/01/rdf-schema#{p}"),
            _ => format!("{NS}{p}"),
        };
        let object = o
            .strip_prefix('@')
            .map_or_else(|| f[3].to_string(), |id| format!("<{NS}{id}>"));
        ttl.push_str(&format!("<{NS}{s}> <{pred}> {object} .\n"));
        docs.entry(format!("{NS}{s}"))
            .or_default()
            .push_str(&format!("{o} "));
    }
    crate::rdf::ingest_rdf_to_graph(
        &mut store,
        ttl.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        at,
        None,
        None,
        0,
    )
    .unwrap();
    for (iri, text) in docs {
        let id = store.lookup(&iri).unwrap().unwrap();
        let text = document(&store, id, text);
        store
            .vector_store()
            .embed_entity(id, text.trim(), &vector(&text), at)
            .unwrap();
    }
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    store
}

fn call(store: &Store, variant: Variant, query: &str, at: &str, facts: &[Value]) -> Value {
    let mode = variant.mode;
    let start = Instant::now();
    let mut input = json!({"query":query,"mode":mode,"graph":crate::schema::ROOT_GRAPH_IRI,
        "limit":variant.limit,"verbose":true,"valid_at":at});
    if mode != "keyword" {
        input["embedding"] = json!(vector(query));
        input["ranking"] = json!("semantic");
    }
    if mode == "hybrid" {
        input["fusion"] = json!(variant.fusion);
        input["alpha"] = json!(variant.alpha);
        input["rrf_k"] = json!(variant.k);
    }
    let response = tool_search(store, &input).unwrap();
    assert_eq!(response["ranking"], mode);
    assert_eq!(response["context"]["contract"], "quipu-context/v1");
    if mode == "hybrid" {
        assert_eq!(response["fusion"], variant.fusion);
        assert_eq!(response["alpha"], variant.alpha);
        assert_eq!(response["rrf_k"].as_f64(), Some(variant.k as f64));
        assert_eq!(response["candidate_limit"], variant.limit * variant.depth);
    }
    scored_call(&response, facts, start)
}

fn scored_call(response: &Value, facts: &[Value], start: Instant) -> Value {
    let rows = &response["context_results"];
    let ids = |rows: &Value| {
        rows.as_array()
            .unwrap()
            .iter()
            .map(|r| string(&r["entity"]).strip_prefix(NS).unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let admitted = ids(rows);
    let mut proof = Vec::new();
    for f in facts {
        if admitted.iter().any(|s| f[1] == *s)
            || (facts
                .iter()
                .any(|row| row[2] == "replaces" && admitted.iter().any(|s| row[1] == *s))
                && matches!(string(&f[2]), "subClassOf" | "subPropertyOf"))
        {
            proof.push(f);
        }
    }
    let packet = json!({"context":rows,"proof":proof,"reason":response["context"]["reason"]});
    let tokens = serde_json::to_vec(&packet).unwrap().len();
    let us = start.elapsed().as_micros();
    json!({"us":us,"tokens":tokens,"ranked":ids(&response["results"]),"admitted":admitted,
        "proof":proof.iter().map(|f|&f[0]).collect::<Vec<_>>(),"reason":packet["reason"],
        "partial":response["context"]["coverage_partial"] == true
            || response["search_scope"]["partial"] == true || response["complete"] == false})
}

#[test]
fn partial_context_disqualifies_abstention() {
    let limits = Limits::from_trace(&serde_json::from_str(WORKLOAD).unwrap());
    let task = json!(["cost", "Measured savings?", "2026-04-01", null, []]);
    for partial in [false, true] {
        let response = json!({
            "context": {"coverage_partial": partial, "reason": "no_matches"},
            "search_scope": {"partial": false},
            "context_results": [], "results": []
        });
        let call = scored_call(&response, &[], Instant::now());
        assert_eq!(call["partial"], partial);
        assert_eq!(score(&task, &Value::Null, &[], &[call], &limits), !partial);
    }
}

fn run_task(
    task: &Value,
    limits: &Limits,
    workload: &Value,
    start: &std::sync::Barrier,
    variants: &[Variant],
) -> Vec<Value> {
    let facts = snapshot(string(&task[2]));
    let at = format!("{}T00:00:00Z", string(&task[2]));
    let mut store = store_for(&facts, &at);
    start.wait();
    let mut runs = vec![];
    let warm = number(&workload["warmups"]);
    for round in 0..warm + number(&workload["repeats"]) {
        for i in 0..variants.len() {
            let variant = variants[if round % 2 == 0 {
                i
            } else {
                variants.len() - 1 - i
            }];
            store.search_config_mut().oversample_factor = variant.depth;
            let mode = variant.label();
            let calls: Vec<_> = [1, 5]
                .iter()
                .filter_map(|&k| task[k].as_str())
                .take(variant.calls)
                .map(|q| call(&store, variant, q, &at, &facts))
                .collect();
            if round < warm {
                continue;
            }
            let (answer, citations) = reader(string(&task[0]), &calls, &facts);
            let success = score(task, &answer, &citations, &calls, limits);
            let retrieval = (!task[3].is_null()).then(|| tuning::retrieval(task, &calls, &facts));
            runs.push(json!({"retrieval":retrieval,"task":task[0],"mode":mode,"round":round-warm,"calls":calls,
                "answer":answer,"citations":citations,"success":success,"negative":task[3].is_null()}));
        }
    }
    runs
}

#[test]
#[ignore = "offline timing experiment"]
fn paired_baseline() {
    freeze();
    let mut workload: Value = serde_json::from_str(WORKLOAD).unwrap();
    let limits = match (
        std::env::var_os("AGENT_SEARCH_TRACE"),
        std::env::var_os("AGENT_SEARCH_TRACE_SHA256"),
    ) {
        (None, None) => Limits::frozen(),
        (Some(path), Some(expected)) => {
            let bytes = std::fs::read(path).expect("read redacted workload");
            assert_eq!(
                format!("{:x}", Sha256::digest(&bytes)),
                expected.to_str().unwrap()
            );
            let supplied: Value = serde_json::from_slice(&bytes).unwrap();
            workload["sessions"] = supplied["sessions"].clone();
            println!("legacy external workload");
            Limits::from_trace(&workload)
        }
        _ => panic!("supply both trace and frozen checksum"),
    };
    assert!(
        (1..=32).contains(&limits.readers),
        "unsupported concurrency"
    );
    let runs = paired_runs(&workload, &limits, &MODES.map(Variant::baseline), true);
    for mode in MODES {
        println!("{}", aggregate(&runs, mode, &limits));
    }
}

fn paired_runs(
    workload: &Value,
    limits: &Limits,
    variants: &[Variant],
    verbose: bool,
) -> Vec<Value> {
    let suite: Value = serde_json::from_str(DEV).unwrap();
    let mut runs = Vec::new();
    for task in suite["tasks"].as_array().unwrap() {
        let barrier = std::sync::Barrier::new(limits.readers);
        std::thread::scope(|scope| {
            let threads: Vec<_> = (0..limits.readers)
                .map(|_| scope.spawn(|| run_task(task, limits, workload, &barrier, variants)))
                .collect();
            for (reader, t) in threads.into_iter().enumerate() {
                for mut run in t.join().unwrap() {
                    run["reader"] = json!(reader);
                    if verbose {
                        println!("{run}");
                    }
                    runs.push(run);
                }
            }
        });
    }
    runs
}
