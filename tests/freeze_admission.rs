#![cfg(feature = "shacl")]

use quipu::{Store, lattice_kind::DataKind, store::labels::GraphLabel};
use std::process::Command;

const GRAPH: &str = "urn:test:window";
const TS: &str = "2026-09-09T00:00:00Z";

fn seed(db: &str, kind: Option<&str>) {
    let mut store = Store::open(db).unwrap();
    let g = store.graph_create(GRAPH).unwrap();
    quipu::rdf::ingest_rdf_to_graph(
        &mut store,
        &b"<urn:test:s> <urn:test:p> \"content\" ."[..],
        oxrdfio::RdfFormat::NTriples,
        None,
        TS,
        None,
        None,
        g,
    )
    .unwrap();
    if let Some(kind) = kind {
        store
            .set_graph_label(
                GRAPH,
                &GraphLabel {
                    kind: Some(DataKind::parse(kind).unwrap()),
                    ..Default::default()
                },
                TS,
                None,
            )
            .unwrap();
    }
}

fn check_admission(freeze: impl Fn(&str, &str) -> Result<(), String>) {
    for kind in [
        Some("identity"),
        Some("operational"),
        Some("knowledge"),
        None,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let db = path.to_str().unwrap();
        let packs = dir.path().join("packs");
        std::fs::create_dir(&packs).unwrap();
        seed(db, kind);
        let result = freeze(db, packs.to_str().unwrap());
        let count = std::fs::read_dir(&packs).unwrap().count();
        if kind == Some("identity") {
            let error = result.unwrap_err();
            assert!(error.contains("dataKind is identity"), "{error}");
            assert_eq!(count, 0);
        } else {
            result.unwrap_or_else(|e| panic!("freeze rejected {kind:?}: {e}"));
            assert!(count > 0, "missing pack for {kind:?}");
        }
    }
}

#[test]
fn cli_freeze_admission() {
    check_admission(|db, out| {
        let output = Command::new(env!("CARGO_BIN_EXE_quipu"))
            .args(["graph", "freeze", GRAPH, "--out", out, "--db", db])
            .output()
            .unwrap();
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).into_owned())
        }
    });
}

#[test]
fn mcp_and_rest_freeze_admission() {
    check_admission(|db, out| {
        quipu::tool_graph_freeze(
            &mut Store::open(db).unwrap(),
            &serde_json::json!({"graph": GRAPH, "out_dir": out, "timestamp": TS}),
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    });
}

#[test]
fn frozen_local_cli_export_fails_with_thaw_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let db = path.to_str().unwrap();
    seed(db, None);
    Store::open(db)
        .unwrap()
        .freeze_graph(GRAPH, dir.path().to_str().unwrap(), TS, None)
        .unwrap();
    // A read-only export requires a cold file with no WAL or shared memory.
    rusqlite::Connection::open(db)
        .unwrap()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    let snapshot = dir.path().join("snapshot.db");
    std::fs::copy(db, &snapshot).unwrap();
    for (db, flags) in [
        (db, None),
        (snapshot.to_str().unwrap(), Some("--read-only")),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_quipu"))
            .args(["export", "--graph", GRAPH, "--db", db])
            .args(flags)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(
            message.contains(GRAPH) && message.contains("frozen") && message.contains("thaw"),
            "{message}"
        );
    }
}
