use super::*;
use crate::store::Datum;
use crate::types::{Op, Value};

const TIME: &str = "2026-01-01T00:00:00Z";

fn private_dir() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    folder
}

fn datum(mini: &UnboundMini, value: &str) -> Datum {
    Datum {
        entity: mini.store().intern("urn:proposal:item").unwrap(),
        attribute: mini.store().intern("urn:proposal:value").unwrap(),
        value: Value::Str(value.into()),
        valid_from: TIME.into(),
        valid_to: None,
        op: Op::Assert,
    }
}

fn graph_rows(mini: &UnboundMini, graph: &str) -> Vec<i64> {
    let g = mini.store().committed_graph_id(graph).unwrap().unwrap();
    let mut rows = mini
        .store()
        .conn
        .prepare("SELECT tx FROM facts WHERE g=?1")
        .unwrap();
    rows.query_map([g], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

#[test]
fn multi_graph_proposal_commits_once_and_only_in_members() {
    let folder = private_dir();
    let graphs = vec![
        "urn:proposal:items".to_string(),
        "urn:proposal:prov".to_string(),
    ];
    let mut mini =
        UnboundMini::create(folder.path(), "seat.db", "local", "seat", &graphs, TIME).unwrap();
    let before = mini.head().unwrap().tx;
    let parts = vec![
        (graphs[0].as_str(), vec![datum(&mini, "item")]),
        (graphs[1].as_str(), vec![datum(&mini, "provenance")]),
    ];
    let tx = mini.transact_graphs(&parts, TIME, Some("agent")).unwrap();
    assert_eq!(mini.head().unwrap().tx, before + 1, "one local transaction");
    assert_eq!(graph_rows(&mini, &graphs[0]), vec![tx]);
    assert_eq!(graph_rows(&mini, &graphs[1]), vec![tx]);
    let total: i64 = mini
        .store()
        .conn
        .query_row("SELECT count(*) FROM facts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 2, "nothing outside the declared members");
}

#[test]
fn non_member_part_refuses_before_any_write() {
    let folder = private_dir();
    let graphs = vec!["urn:proposal:items".to_string()];
    let mut mini =
        UnboundMini::create(folder.path(), "seat.db", "local", "seat", &graphs, TIME).unwrap();
    let head = mini.head().unwrap();
    let parts = vec![
        (graphs[0].as_str(), vec![datum(&mini, "item")]),
        ("urn:home:board", vec![datum(&mini, "escape")]),
    ];
    let error = mini.transact_graphs(&parts, TIME, None).unwrap_err();
    assert!(
        error.to_string().contains("not a writable member"),
        "{error}"
    );
    assert_eq!(mini.head().unwrap(), head, "writes NONE");
    assert!(graph_rows(&mini, &graphs[0]).is_empty());
}

#[test]
fn empty_duplicate_and_abandoned_refuse() {
    let folder = private_dir();
    let graphs = vec!["urn:proposal:items".to_string()];
    let mut mini =
        UnboundMini::create(folder.path(), "seat.db", "local", "seat", &graphs, TIME).unwrap();
    assert!(mini.transact_graphs(&[], TIME, None).is_err());
    let twice = vec![
        (graphs[0].as_str(), vec![datum(&mini, "a")]),
        (graphs[0].as_str(), vec![datum(&mini, "b")]),
    ];
    assert!(mini.transact_graphs(&twice, TIME, None).is_err());
    assert!(graph_rows(&mini, &graphs[0]).is_empty());
    mini.abandon().unwrap();
    let parts = vec![(graphs[0].as_str(), vec![datum(&mini, "late")])];
    let error = mini.transact_graphs(&parts, TIME, None).unwrap_err();
    assert!(
        error.to_string().contains("retired-writer-fenced"),
        "{error}"
    );
    assert!(graph_rows(&mini, &graphs[0]).is_empty());
}
