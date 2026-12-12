//! Embedded-caller accounting (aegis-6tdg): `observed_query_result` records one
//! logical call in the counters-only aggregate; `query_result` records none; a
//! call nested in an adapter scope is counted once, under that adapter.
//!
//! Counters-only mode is chosen once per process from the environment, so the
//! calls run in a child copy of this test binary with that environment set.
use quipu::search_outcome::{
    Operation,
    observation::{Call, Surface, emit},
};
use std::{collections::BTreeMap, path::Path, process::Command};

const CHILD: &str = "QUIPU_TEST_OBSERVED_QUERY_CHILD";

fn private_dir(path: &Path) {
    std::fs::create_dir(path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

fn counts(dir: &Path) -> BTreeMap<String, i64> {
    let db = dir.join("counts.sqlite");
    if !db.exists() {
        return BTreeMap::new();
    }
    let conn =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let mut statement = conn.prepare("SELECT series, value FROM counts").unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn child(arm: &str, dir: &Path) {
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_arm", "--nocapture", "--test-threads=1"])
        .env(CHILD, arm)
        .env("QUIPU_SEARCH_COUNTERS_ONLY_ENABLED", "true")
        .env("QUIPU_SEARCH_COUNTERS_ONLY_DIR", dir)
        .env_remove("QUIPU_SEARCH_JOURNAL_DIR")
        .status()
        .unwrap();
    assert!(status.success(), "child arm {arm} failed");
}

/// Runs only inside the child process; a no-op in an ordinary test run.
#[test]
fn child_arm() {
    let Ok(arm) = std::env::var(CHILD) else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let store = quipu::Store::open(folder.path().join("store.db").to_str().unwrap()).unwrap();
    let input = serde_json::json!({"query": "SELECT ?s WHERE { ?s ?p ?o } LIMIT 1"});
    match arm.as_str() {
        "observed" => {
            quipu::observed_query_result(&store, &input).unwrap();
        }
        "unobserved" => {
            quipu::query_result(&store, &input).unwrap();
        }
        "nested" => {
            let call = Call::new(Surface::Http, Operation::Query);
            call.scope(|| quipu::observed_query_result(&store, &input))
                .unwrap();
            emit(&call.finish(Some(200), None).unwrap());
        }
        other => panic!("unknown arm {other}"),
    }
}

#[test]
fn embedded_query_results_are_counted_once_and_only_when_observed() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let folder = tempfile::tempdir().unwrap();

    let observed = folder.path().join("observed");
    private_dir(&observed);
    child("observed", &observed);
    let got = counts(&observed);
    assert_eq!(
        got.get(
            r#"quipu_search_requests_total{surface="library",operation="query",outcome="empty"}"#
        ),
        Some(&1),
        "one embedded call is one library count: {got:?}"
    );
    assert!(
        got.keys()
            .all(|series| series.contains(r#"surface="library""#)),
        "{got:?}"
    );
    assert!(
        got.keys().all(|series| !series.contains("SELECT")),
        "aggregate stays text-free: {got:?}"
    );

    let unobserved = folder.path().join("unobserved");
    private_dir(&unobserved);
    child("unobserved", &unobserved);
    assert!(
        counts(&unobserved).is_empty(),
        "query_result stays unobserved: server internals add no series"
    );

    let nested = folder.path().join("nested");
    private_dir(&nested);
    child("nested", &nested);
    let got = counts(&nested);
    assert_eq!(
        got.get(r#"quipu_search_requests_total{surface="http",operation="query",outcome="empty"}"#),
        Some(&1),
        "{got:?}"
    );
    assert!(
        got.keys()
            .all(|series| !series.contains(r#"surface="library""#)),
        "a nested call is not counted again: {got:?}"
    );
}
