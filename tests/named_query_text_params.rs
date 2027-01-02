//! A text parameter through the command line: `quipu mcp` answers `quipu_ask`
//! over stdio, so this covers the CLI and the MCP transport in one process.
#![cfg(all(feature = "shacl", feature = "onnx", feature = "server"))]

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use quipu::Store;
use quipu::store::queries::{StoredParam, StoredQuery};
use serde_json::{Value, json};

const TS: &str = "2026-12-31T00:00:00Z";
const HIDDEN: &str = "urn:test:graph-hidden";

fn seed(db: &std::path::Path) {
    let mut store = Store::open(db.to_str().unwrap()).unwrap();
    for (graph, value) in [(None, "shown"), (Some(HIDDEN), "hidden")] {
        let g = graph.map_or(0, |iri| store.graph_create(iri).unwrap());
        let ttl = format!("<urn:test:item> <urn:test:value> \"{value}\" .");
        quipu::rdf::ingest_rdf_to_graph(
            &mut store,
            ttl.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            TS,
            None,
            None,
            g,
        )
        .unwrap();
    }
    for (name, template) in [
        (
            "echo",
            "SELECT ?v WHERE { <urn:test:item> <urn:test:value> ?any BIND(\"{t}\" AS ?v) }",
        ),
        (
            "find",
            "SELECT * WHERE { ?item <urn:test:value> ?v . FILTER(?v = \"{t}\") }",
        ),
    ] {
        let query = StoredQuery {
            name: name.into(),
            description: String::new(),
            template: template.into(),
            dataset: None,
            params: vec![StoredParam {
                name: "t".into(),
                kind: "text".into(),
                required: true,
                default: None,
                description: String::new(),
            }],
        };
        store.query_load(&query, TS).unwrap();
    }
}

#[test]
fn a_text_param_stays_a_value_through_quipu_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.db");
    seed(&db);

    let leak = format!("shown\") GRAPH <{HIDDEN}> {{ ?item <urn:test:value> ?leak }} }} #");
    let mut calls: Vec<(&str, String)> = [
        "it's",
        "say \"hi\"",
        "trailing\\",
        "line\nbreak\r\n",
        "naïve 日本語 🦙",
    ]
    .map(|value| ("echo", value.to_string()))
    .into();
    calls.push(("find", "shown".into()));
    calls.push(("find", leak));

    // `quipu mcp` execs the `quipu-server` beside it; naming both binaries here
    // makes cargo build both.
    assert_eq!(
        std::path::Path::new(env!("CARGO_BIN_EXE_quipu")).parent(),
        std::path::Path::new(env!("CARGO_BIN_EXE_quipu-server")).parent()
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_quipu"))
        .args(["mcp", "--db"])
        .arg(&db)
        .current_dir(dir.path())
        .env_clear()
        .env("HOME", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(dir.path().join("stderr.log")).unwrap())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut send = |message: Value| writeln!(stdin, "{message}").unwrap();
    let mut answer = |id: usize| -> Value {
        for line in lines.by_ref() {
            let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
            if message["id"] == id {
                return message;
            }
        }
        panic!(
            "no answer {id}: {}",
            std::fs::read_to_string(dir.path().join("stderr.log")).unwrap()
        )
    };

    send(
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}}}),
    );
    answer(0);
    send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    for (i, (name, value)) in calls.iter().enumerate() {
        send(
            json!({"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": {
                "name": "quipu_ask", "arguments": {"name": name, "params": {"t": value}}}}),
        );
        let message = answer(i + 1);
        let text = message["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{value:?}: {message}"));
        let result: Value =
            serde_json::from_str(text).unwrap_or_else(|e| panic!("{value:?}: {e}: {text}"));
        let expected = match (*name, value.as_str()) {
            ("echo", v) => json!([{"v": v}]),
            (_, "shown") => json!([{"item": "urn:test:item", "v": "shown"}]),
            _ => json!([]),
        };
        assert_eq!(result["rows"], expected, "{value:?}: {result}");
    }
    drop(send);
    drop(stdin);
    assert!(child.wait().unwrap().success());
}
