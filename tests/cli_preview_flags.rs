//! Preview and decision-only flags on `quipu merge` and `quipu fork promote`
//! must never fall through to an ordinary, mutating ROOT write.
//!
//! Each case builds a private file-backed store in a temp directory whose
//! plain merge/promotion is clean (and would write), runs the CLI with a lone
//! modifier, and proves the refusal left every store byte unchanged. A
//! positive control then shows the same fixture really does write.
#![cfg(feature = "shacl")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const TS: &str = "2026-12-18T00:00:00Z";
const S: &str = "https://example.org/s";
const P_ONE: &str = "https://example.org/one";
const P_MANY: &str = "https://example.org/many";
const SHAPES: &str = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> .
[] sh:path <https://example.org/one> ; sh:maxCount 1 .
[] sh:path <https://example.org/many> .
"#;

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_quipu"))
        .current_dir(root)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .args(args)
        .output()
        .unwrap()
}

/// Every byte of every file under `dir` (the database and its sidecars).
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file())
        .map(|p| {
            let bytes = std::fs::read(&p).unwrap();
            (p, bytes)
        })
        .collect()
}

fn ingest(store: &mut quipu::Store, nt: &str, actor: &str) {
    quipu::ingest_rdf(
        store,
        nt.as_bytes(),
        oxrdfio::RdfFormat::NTriples,
        None,
        TS,
        None,
        Some(actor),
    )
    .unwrap();
}

fn seed_catalogue(store: &mut quipu::Store) {
    let graph = store.overlay_create("urn:test:catalogue", 0).unwrap();
    quipu::rdf::ingest_rdf_to_graph(
        store,
        include_bytes!("fixtures/share-catalogue.ttl").as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        TS,
        None,
        Some("test-catalogue"),
        graph,
    )
    .unwrap();
}

/// A share whose merge into the returned local store is clean and asserts
/// one new triple. Returns (share dir, local db path, db directory).
fn clean_merge_fixture(root: &Path) -> (String, String, PathBuf) {
    let mut source = quipu::Store::open_in_memory().unwrap();
    seed_catalogue(&mut source);
    source.load_shapes("merge", SHAPES, TS).unwrap();
    ingest(
        &mut source,
        &format!("<{S}> <{P_ONE}> \"base\" .\n"),
        "base",
    );
    let base = quipu::share::share(
        &source,
        root.join("base").to_str().unwrap(),
        &Default::default(),
    )
    .unwrap();
    ingest(
        &mut source,
        &format!("<{S}> <{P_MANY}> \"theirs\" .\n"),
        "theirs",
    );
    let incoming = root.join("incoming");
    quipu::share::share(
        &source,
        incoming.to_str().unwrap(),
        &quipu::share::ShareOptions {
            parent_share: Some(base.share_id),
            ..Default::default()
        },
    )
    .unwrap();

    let db_dir = root.join("db");
    std::fs::create_dir(&db_dir).unwrap();
    let db = db_dir.join("local.db");
    {
        let mut local = quipu::Store::open(db.to_str().unwrap()).unwrap();
        seed_catalogue(&mut local);
        local.load_shapes("merge", SHAPES, TS).unwrap();
        ingest(
            &mut local,
            &format!("<{S}> <{P_ONE}> \"base\" .\n<{S}> <{P_MANY}> \"ours\" .\n"),
            "ours",
        );
    }
    (
        incoming.to_str().unwrap().to_string(),
        db.to_str().unwrap().to_string(),
        db_dir,
    )
}

/// A store with a fork named `triage` that adds one triple ROOT lacks, so a
/// plain promotion is clean and writes. Returns (db path, db directory).
fn clean_fork_fixture(root: &Path) -> (String, PathBuf) {
    let db_dir = root.join("db");
    std::fs::create_dir(&db_dir).unwrap();
    let db = db_dir.join("local.db");
    {
        let mut store = quipu::Store::open(db.to_str().unwrap()).unwrap();
        ingest(&mut store, &format!("<{S}> <{P_ONE}> \"base\" .\n"), "seed");
        let latest = store.latest_tx_id().unwrap();
        let fork = store.fork_create("triage", latest, TS, None).unwrap();
        let datum = quipu::Datum {
            entity: store.intern(S).unwrap(),
            attribute: store.intern(P_MANY).unwrap(),
            value: quipu::Value::Str("triaged".into()),
            valid_from: TS.to_string(),
            valid_to: None,
            op: quipu::Op::Assert,
        };
        store
            .transact_to_graph(&[datum], TS, Some("triage-bot"), None, fork.g)
            .unwrap();
    }
    (db.to_str().unwrap().to_string(), db_dir)
}

fn assert_refused_unchanged(
    out: &Output,
    flag: &str,
    before: &BTreeMap<PathBuf, Vec<u8>>,
    dir: &Path,
) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{flag}: {stderr}");
    assert!(
        stderr.contains(flag) && stderr.contains("Nothing was written"),
        "{stderr}"
    );
    assert!(
        out.stdout.is_empty(),
        "{flag}: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(&snapshot(dir), before, "{flag} changed the store");
}

#[test]
fn lone_merge_modifiers_are_refused_before_the_store_is_touched() {
    for flags in [
        &["--dry-run"][..],
        &["--propose"],
        &["--slot-scoped"],
        &["--reviewer", "rev"],
        &["--propose", "--decisions", "d.json", "--reviewer", "rev"],
        &["--dry-run", "--emit-decisions", "out.json"],
        &[
            "--slot-scoped",
            "--decisions",
            "d.json",
            "--reviewer",
            "rev",
        ],
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let (share, db, dir) = clean_merge_fixture(tmp.path());
        let before = snapshot(&dir);
        let mut args = vec!["merge", share.as_str(), "--db", db.as_str()];
        args.extend_from_slice(flags);
        let out = cli(tmp.path(), &args);
        assert_refused_unchanged(&out, flags[0], &before, &dir);
        assert!(!tmp.path().join("out.json").exists());
    }
}

#[test]
fn the_merge_fixture_is_clean_and_supported_previews_still_work() {
    let tmp = tempfile::tempdir().unwrap();
    let (share, db, dir) = clean_merge_fixture(tmp.path());
    let before = snapshot(&dir);

    // --emit-decisions with --propose / --slot-scoped: supported, non-writing.
    for extra in [
        &["--propose"][..],
        &["--slot-scoped"],
        &["--slot-scoped", "--propose"],
    ] {
        let out_file = tmp.path().join("decisions.json");
        let mut args = vec![
            "merge",
            share.as_str(),
            "--db",
            db.as_str(),
            "--emit-decisions",
            out_file.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let out = cli(tmp.path(), &args);
        assert!(
            out.status.success(),
            "{extra:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out_file.exists());
        std::fs::remove_file(out_file).unwrap();
    }
    let unchanged = quipu::Store::open(&db).unwrap();
    let tx = unchanged.latest_tx_id().unwrap();
    drop(unchanged);

    // Positive control: the plain merge is clean and does write.
    let out = cli(tmp.path(), &["merge", &share, "--db", &db]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["outcome"], "merged", "{result}");
    assert_eq!(result["asserted"], 1, "{result}");
    assert_ne!(snapshot(&dir), before);
    assert!(quipu::Store::open(&db).unwrap().latest_tx_id().unwrap() > tx);
}

#[test]
fn lone_fork_promote_modifiers_are_refused_and_root_and_fork_are_unchanged() {
    for flags in [
        &["--dry-run"][..],
        &["--propose"],
        &["--reviewer", "rev"],
        &["--actor", "orphan"],
        &["--propose", "--decisions", "d.json", "--reviewer", "rev"],
        &["--dry-run", "--emit-decisions", "out.json"],
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let (db, dir) = clean_fork_fixture(tmp.path());
        let before = snapshot(&dir);
        let mut args = vec!["fork", "promote", "triage", "--db", db.as_str()];
        args.extend_from_slice(flags);
        let out = cli(tmp.path(), &args);
        assert_refused_unchanged(&out, flags[0], &before, &dir);
        assert!(!tmp.path().join("out.json").exists());
        let store = quipu::Store::open(&db).unwrap();
        let fork = store.fork_lookup("triage").unwrap().unwrap();
        assert_eq!(fork.status, "open", "{flags:?} closed the fork");
        let root = store
            .current_facts()
            .unwrap()
            .into_iter()
            .filter(|f| matches!(&f.value, quipu::Value::Str(s) if s == "triaged"))
            .count();
        assert_eq!(root, 0, "{flags:?} promoted into ROOT");
    }
}

#[test]
fn the_fork_fixture_is_clean_and_supported_emit_still_works() {
    let tmp = tempfile::tempdir().unwrap();
    let (db, dir) = clean_fork_fixture(tmp.path());

    let out_file = tmp.path().join("decisions.json");
    let out = cli(
        tmp.path(),
        &[
            "fork",
            "promote",
            "triage",
            "--db",
            &db,
            "--emit-decisions",
            out_file.to_str().unwrap(),
            "--propose",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out_file.exists());
    let before = snapshot(&dir);

    // Positive control: the plain promotion is clean and does write.
    let out = cli(tmp.path(), &["fork", "promote", "triage", "--db", &db]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("promoted fork 'triage' to ROOT"),
        "{stdout}"
    );
    assert_ne!(snapshot(&dir), before);
}

/// Emit a decisions file, then preview applying it with `--dry-run`: the
/// supported pairing passes the guard and leaves every store byte unchanged.
fn assert_decisions_dry_run_writes_nothing(
    root: &Path,
    cmd: &[&str],
    dir: &Path,
    apply_extra: &[&str],
) {
    let file = root.join("decisions.json");
    let file = file.to_str().unwrap();
    let mut emit = cmd.to_vec();
    emit.extend_from_slice(&["--emit-decisions", file]);
    let out = cli(root, &emit);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let before = snapshot(dir);
    let mut apply = cmd.to_vec();
    apply.extend_from_slice(&["--decisions", file, "--reviewer", "rev", "--dry-run"]);
    apply.extend_from_slice(apply_extra);
    let out = cli(root, &apply);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{apply:?}: {stderr}");
    assert!(!stderr.contains("Nothing was written"), "{stderr}");
    assert_eq!(snapshot(dir), before, "--decisions --dry-run wrote");
}

#[test]
fn merge_decisions_dry_run_is_still_accepted_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (share, db, dir) = clean_merge_fixture(tmp.path());
    let cmd = ["merge", share.as_str(), "--db", db.as_str()];
    assert_decisions_dry_run_writes_nothing(tmp.path(), &cmd, &dir, &["--actor", "a"]);
}

#[test]
fn fork_promote_decisions_dry_run_is_still_accepted_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (db, dir) = clean_fork_fixture(tmp.path());
    let cmd = ["fork", "promote", "triage", "--db", db.as_str()];
    assert_decisions_dry_run_writes_nothing(tmp.path(), &cmd, &dir, &["--actor", "a"]);
    let store = quipu::Store::open(&db).unwrap();
    assert_eq!(store.fork_lookup("triage").unwrap().unwrap().status, "open");
}
