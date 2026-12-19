//! `quipu audit tree` reads its trace file and nothing else: no store, no
//! base namespace. The other audit subcommands keep both requirements.
#![cfg(feature = "shacl")]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const TRACE: &str = concat!(
    r#"{"kind":"guard","principal_chain":["orchestrator","worker"]}"#,
    "\n",
    r#"{"kind":"guard"}"#,
    "\n",
    "not json\n"
);

/// Run `quipu <args>` in `dir` with an empty HOME, so no user config supplies
/// a base namespace.
fn quipu(dir: &Path, args: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_quipu"))
        .current_dir(dir)
        .env("HOME", home.path())
        .env_remove("XDG_CONFIG_HOME")
        .args(args)
        .output()
        .unwrap()
}

fn code(o: &Output) -> Option<i32> {
    o.status.code()
}

fn describe(o: &Output) -> String {
    format!(
        "status={:?} stdout={} stderr={}",
        o.status,
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A `--db` path SQLite cannot open: its parent is a regular file.
fn unopenable_db(dir: &Path) -> String {
    fs::write(dir.join("not-a-dir"), "").unwrap();
    "not-a-dir/store.db".into()
}

#[test]
fn tree_runs_without_a_store_or_namespace_and_creates_no_database() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("trace.jsonl"), TRACE).unwrap();

    let o = quipu(
        dir,
        &[
            "audit",
            "tree",
            "trace.jsonl",
            "--json",
            "--db",
            "absent/store.db",
        ],
    );
    assert_eq!(code(&o), Some(0), "{}", describe(&o));
    let report: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(report["records"], 2, "{report}");
    assert_eq!(report["unreadable"], 1, "{report}");
    assert!(
        !dir.join("absent").exists(),
        "tree must not create the store or its directory"
    );
}

#[test]
fn tree_ignores_an_unopenable_store() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("trace.jsonl"), TRACE).unwrap();
    let db = unopenable_db(dir);

    let o = quipu(dir, &["audit", "tree", "trace.jsonl", "--db", &db]);
    assert_eq!(code(&o), Some(0), "{}", describe(&o));
    assert!(!String::from_utf8_lossy(&o.stderr).contains("error opening store"));
}

#[test]
fn tree_reports_its_own_input_errors_not_store_errors() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let db = unopenable_db(dir);

    let missing = quipu(dir, &["audit", "tree", "missing.jsonl", "--db", &db]);
    assert_eq!(code(&missing), Some(1), "{}", describe(&missing));
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("error reading missing.jsonl"), "{stderr}");

    // A missing trace argument is a usage error, refused by the argument
    // parser with exit 2 -- still never a store error.
    let usage = quipu(dir, &["audit", "tree", "--db", &db]);
    assert_eq!(code(&usage), Some(2), "{}", describe(&usage));
    let stderr = String::from_utf8_lossy(&usage.stderr);
    assert!(stderr.contains("usage: qp audit tree"), "{stderr}");
    assert!(!stderr.contains("error opening store"), "{stderr}");
}

#[test]
fn tree_still_refuses_git_flags() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("trace.jsonl"), TRACE).unwrap();

    let o = quipu(dir, &["audit", "tree", "trace.jsonl", "--repo", "."]);
    assert_eq!(code(&o), Some(2), "{}", describe(&o));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(
        stderr.contains("unknown option for audit tree: --repo"),
        "{stderr}"
    );
}

#[test]
fn other_audit_commands_keep_their_namespace_and_store_requirements() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("trace.jsonl"), TRACE).unwrap();

    // No base namespace configured: refused before any store work.
    let o = quipu(dir, &["audit", "trace.jsonl", "--db", "store.db"]);
    assert_eq!(code(&o), Some(2), "{}", describe(&o));
    assert!(String::from_utf8_lossy(&o.stderr).contains("base namespace"));

    // Namespace supplied but the store cannot open: refused with exit 1.
    fs::create_dir_all(dir.join(".bobbin")).unwrap();
    fs::write(
        dir.join(".bobbin/config.toml"),
        "[quipu]\nbase_ns = \"http://example.org/ns/\"\n",
    )
    .unwrap();
    let db = unopenable_db(dir);
    let o = quipu(dir, &["audit", "trace.jsonl", "--db", &db]);
    assert_eq!(code(&o), Some(1), "{}", describe(&o));
    assert!(String::from_utf8_lossy(&o.stderr).contains("error opening store"));
}
