//! `align apply` checks `expected_version` BEFORE it touches the store, on
//! both entry points.
//!
//! The book promises that a version mismatch "refuses and writes nothing".
//! Both the CLI and the MCP tool used to register the derived alignment graph
//! before the engine compared versions, so a stale apply on a fresh store
//! still interned the derived IRI and inserted a graph-registry row. These
//! tests snapshot the dictionary, the registry, the data and the transaction
//! log around a stale apply on each surface, and keep the controls: the
//! decided version still creates the graph, writes the knot, and a repeat is
//! idempotent.

use std::path::Path;
#[cfg(feature = "shacl")]
use std::process::{Command, Output};

use quipu::align::apply::derived_graph_iri;
use quipu::align::sssom::MappingSet;
use quipu::namespace::{RDF_TYPE, RDFS_LABEL};
use quipu::{Datum, Op, Store, Value, tool_align_apply, tool_align_decide, tool_align_propose};
use rusqlite::Connection;
use serde_json::{Value as Json, json};

const T: &str = "2026-09-05T00:00:00Z";
const GRAPH_A: &str = "http://example.org/graph/a";
const GRAPH_B: &str = "http://example.org/graph/b";

fn assert_fact(store: &mut Store, graph: &str, entity: &str, attr: &str, value: Value) {
    let datum = Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern(attr).unwrap(),
        value,
        valid_from: T.into(),
        valid_to: None,
        op: Op::Assert,
    };
    let g = store.graph_create(graph).unwrap();
    store.transact_to_graph(&[datum], T, None, None, g).unwrap();
}

/// Two source graphs naming one typed concept, plus the proposed and the
/// decided sets with their versions. Returns `(propose_version, decided_tsv,
/// decided_version)`.
fn seed(db: &Path) -> (String, String, String) {
    let mut store = Store::open(db.to_str().unwrap()).unwrap();
    let kind = "http://example.org/Release";
    for (graph, entity) in [
        (GRAPH_A, "http://a.example/bobbin"),
        (GRAPH_B, "http://b.example/bobbin"),
    ] {
        assert_fact(
            &mut store,
            graph,
            entity,
            RDFS_LABEL,
            Value::Str("bobbin release".into()),
        );
        let t = store.intern(kind).unwrap();
        assert_fact(&mut store, graph, entity, RDF_TYPE, Value::Ref(t));
    }
    let proposed =
        tool_align_propose(&store, &json!({ "graph_a": GRAPH_A, "graph_b": GRAPH_B })).unwrap();
    let set = MappingSet::from_tsv(proposed["set_tsv"].as_str().unwrap()).unwrap();
    let decisions: Vec<Json> = set
        .mappings
        .iter()
        .map(|m| json!({ "subject_id": m.subject_id, "object_id": m.object_id, "decision": "accept" }))
        .collect();
    assert!(!decisions.is_empty(), "fixture must propose a candidate");
    let decided = tool_align_decide(&json!({
        "set_tsv": proposed["set_tsv"],
        "reviewer": "reviewer@example.org",
        "decisions": decisions,
    }))
    .unwrap();
    let pv = proposed["expected_version"].as_str().unwrap().to_string();
    let dv = decided["expected_version"].as_str().unwrap().to_string();
    assert_ne!(
        pv, dv,
        "deciding changes the set, so propose's version is stale"
    );
    (pv, decided["set_tsv"].as_str().unwrap().to_string(), dv)
}

/// The rows of the dictionary, the graph registry, the data and the
/// transaction log, rendered so two snapshots compare exactly.
fn snapshot(db: &Path) -> Vec<(String, Vec<String>)> {
    let conn = Connection::open(db).unwrap();
    ["terms", "graphs", "facts", "transactions"]
        .iter()
        .map(|table| {
            let mut stmt = conn
                .prepare(&format!("SELECT * FROM {table} ORDER BY 1"))
                .unwrap();
            let cols = stmt.column_count();
            let rows = stmt
                .query_map([], |row| {
                    Ok((0..cols)
                        .map(|i| format!("{:?}", row.get_ref(i).unwrap()))
                        .collect::<Vec<_>>()
                        .join("|"))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            ((*table).to_string(), rows)
        })
        .collect()
}

fn derived() -> String {
    derived_graph_iri(GRAPH_A, GRAPH_B)
}

fn derived_state(db: &Path) -> (bool, bool, i64) {
    let conn = Connection::open(db).unwrap();
    let id: Option<i64> = conn
        .query_row("SELECT id FROM terms WHERE iri = ?1", [derived()], |r| {
            r.get(0)
        })
        .ok();
    let Some(g) = id else {
        return (false, false, 0);
    };
    let registered: i64 = conn
        .query_row("SELECT COUNT(*) FROM graphs WHERE g = ?1", [g], |r| {
            r.get(0)
        })
        .unwrap();
    let facts: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM facts WHERE g = ?1 AND op = 1 AND valid_to IS NULL",
            [g],
            |r| r.get(0),
        )
        .unwrap();
    (true, registered == 1, facts)
}

#[cfg(feature = "shacl")]
fn cli_apply(dir: &Path, db: &Path, set_tsv: &str, version: &str) -> Output {
    let set = dir.join("decided.tsv");
    std::fs::write(&set, set_tsv).unwrap();
    Command::new(env!("CARGO_BIN_EXE_quipu"))
        .current_dir(dir)
        .args(["align", "apply"])
        .arg(&set)
        .args([
            "--graph-a",
            GRAPH_A,
            "--graph-b",
            GRAPH_B,
            "--expected-version",
            version,
        ])
        .arg("--db")
        .arg(db)
        .output()
        .unwrap()
}

fn mcp_apply(db: &Path, set_tsv: &str, version: &str) -> quipu::Result<Json> {
    let mut store = Store::open(db.to_str().unwrap()).unwrap();
    tool_align_apply(
        &mut store,
        &json!({
            "set_tsv": set_tsv,
            "graph_a": GRAPH_A,
            "graph_b": GRAPH_B,
            "expected_version": version,
        }),
    )
}

#[cfg(feature = "shacl")]
#[test]
fn cli_stale_version_on_a_fresh_store_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("align.db");
    let (stale, decided_tsv, _) = seed(&db);
    let before = snapshot(&db);

    let out = cli_apply(dir.path(), &db, &decided_tsv, &stale);

    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("Nothing was written"),
        "{out:?}"
    );
    assert_eq!(
        derived_state(&db),
        (false, false, 0),
        "derived graph must not exist"
    );
    assert_eq!(
        snapshot(&db),
        before,
        "dictionary, registry, data and tx unchanged"
    );
}

#[test]
fn mcp_stale_version_on_a_fresh_store_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("align.db");
    let (stale, decided_tsv, _) = seed(&db);
    let before = snapshot(&db);

    let err = mcp_apply(&db, &decided_tsv, &stale)
        .unwrap_err()
        .to_string();

    assert!(err.contains("Nothing was written"), "{err}");
    assert_eq!(
        derived_state(&db),
        (false, false, 0),
        "derived graph must not exist"
    );
    assert_eq!(
        snapshot(&db),
        before,
        "dictionary, registry, data and tx unchanged"
    );
}

#[cfg(feature = "shacl")]
#[test]
fn cli_decided_version_creates_the_graph_and_repeats_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("align.db");
    let (stale, decided_tsv, version) = seed(&db);

    let first = cli_apply(dir.path(), &db, &decided_tsv, &version);
    assert!(first.status.success(), "{first:?}");
    let (interned, registered, facts) = derived_state(&db);
    assert!(
        interned && registered && facts > 0,
        "{:?}",
        derived_state(&db)
    );

    let settled = snapshot(&db);
    let again = cli_apply(dir.path(), &db, &decided_tsv, &version);
    assert!(again.status.success(), "{again:?}");
    assert_eq!(derived_state(&db).2, facts, "a repeat apply adds no facts");

    // A stale version against an EXISTING derived graph still writes nothing.
    let settled_again = snapshot(&db);
    let refused = cli_apply(dir.path(), &db, &decided_tsv, &stale);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert_eq!(snapshot(&db), settled_again);
    assert_eq!(settled.len(), settled_again.len());
}

#[test]
fn mcp_decided_version_creates_the_graph_and_repeats_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("align.db");
    let (stale, decided_tsv, version) = seed(&db);

    let first = mcp_apply(&db, &decided_tsv, &version).unwrap();
    assert_eq!(first["graph"], derived());
    assert!(first["written"].as_u64().unwrap() > 0, "{first}");
    let (interned, registered, facts) = derived_state(&db);
    assert!(
        interned && registered && facts > 0,
        "{:?}",
        derived_state(&db)
    );

    let again = mcp_apply(&db, &decided_tsv, &version).unwrap();
    assert_eq!(again["written"], 0, "{again}");
    assert_eq!(derived_state(&db).2, facts, "a repeat apply adds no facts");

    let settled = snapshot(&db);
    assert!(mcp_apply(&db, &decided_tsv, &stale).is_err());
    assert_eq!(snapshot(&db), settled);
}
