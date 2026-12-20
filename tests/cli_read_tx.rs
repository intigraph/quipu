//! `quipu read --tx` through the real binary: a valid transaction reads that
//! snapshot, and a malformed value is refused before any data is read instead
//! of silently falling back to the current snapshot.
#![cfg(feature = "shacl")]

use std::path::Path;
use std::process::{Command, Output};

const QUERY: &str = "SELECT ?o WHERE { <https://example.org/a> ?p ?o } ORDER BY ?o";

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_quipu"))
        .current_dir(root)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env_remove("QUIPU_CONFIG")
        .args(args)
        .output()
        .unwrap()
}

fn ok(root: &Path, args: &[&str]) -> String {
    let output = run(root, args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Two transactions whose snapshots are distinguishable: the first holds only
/// "historical", the second adds "current".
fn fixture(root: &Path) {
    for (file, value) in [("one.ttl", "historical"), ("two.ttl", "current")] {
        std::fs::write(
            root.join(file),
            format!("<https://example.org/a> <https://example.org/{value}> \"{value}\" .\n"),
        )
        .unwrap();
        ok(root, &["knot", file, "--db", "t.db"]);
    }
}

fn read(root: &Path, extra: &[&str]) -> Output {
    let mut args = vec!["read", QUERY, "--db", "t.db"];
    args.extend_from_slice(extra);
    run(root, &args)
}

/// The first transaction id the fixture wrote, from the store's own log.
fn first_tx(root: &Path) -> String {
    let conn = rusqlite::Connection::open(root.join("t.db")).unwrap();
    let id: i64 = conn
        .query_row("SELECT MIN(id) FROM transactions", [], |r| r.get(0))
        .unwrap();
    id.to_string()
}

#[test]
fn a_valid_tx_reads_that_snapshot_and_no_tx_reads_the_current_one() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);

    let current = read(root, &[]);
    assert!(current.status.success());
    let current = String::from_utf8(current.stdout).unwrap();
    assert!(
        current.contains("historical") && current.contains("current"),
        "{current}"
    );

    let tx = first_tx(root);
    let past = ok(root, &["read", QUERY, "--db", "t.db", "--tx", &tx]);
    assert!(past.contains("historical"), "{past}");
    assert!(!past.contains("\"current\""), "{past}");
}

#[test]
fn a_malformed_tx_is_refused_with_usage_and_no_result() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);

    for bad in [
        "abc",
        "1x",
        "-1",
        "+1",
        "",
        " 1",
        "1.5",
        "99999999999999999999",
    ] {
        let output = read(root, &["--tx", bad]);
        assert_eq!(output.status.code(), Some(2), "--tx {bad:?} must exit 2");
        assert!(output.stdout.is_empty(), "--tx {bad:?} printed a result");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(&format!("{bad:?}")), "{bad:?}: {stderr}");
        assert!(stderr.contains("usage: quipu query"), "{stderr}");
    }

    // A dangling `--tx` with no value is refused the same way.
    let output = read(root, &["--tx"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--tx requires"));
}

#[test]
fn both_query_names_validate_tx_before_opening_the_store() {
    let dir = tempfile::tempdir().unwrap();
    for command in ["read", "query"] {
        for (value, message) in [
            (
                Some("abc"),
                "--tx must be a non-negative transaction number",
            ),
            (Some("9223372036854775808"), "--tx is out of range"),
            (None, "--tx requires a value"),
        ] {
            let mut args = vec![
                command,
                QUERY,
                "--db",
                "never.db",
                "--valid-at",
                "2026-01-01",
                "--tx",
            ];
            args.extend(value);
            let out = run(dir.path(), &args);
            assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
            assert!(out.stdout.is_empty());
            let stderr = String::from_utf8_lossy(&out.stderr);
            // A dangling flag is rejected by the CLI before command dispatch.
            let usage = if value.is_none() {
                "Use qp --help"
            } else {
                "usage: quipu query"
            };
            assert!(
                stderr.contains(message) && stderr.contains(usage),
                "{stderr}"
            );
            assert!(!dir.path().join("never.db").exists());
        }
    }
}
