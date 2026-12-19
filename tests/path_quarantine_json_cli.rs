//! `--json` on `quipu path draft` and `quipu audit quarantine purge`: both
//! accepted the flag and printed text. Each runs the real binary against a
//! disposable store, parses stdout, and checks the text output is unchanged
//! and that errors still exit non-zero with nothing on stdout.
#![cfg(feature = "shacl")]

use std::path::Path;
use std::process::{Command, Output};

use quipu::path::PathVocab;
use quipu::{Datum, Op, Store, Value};

const NS: &str = "http://ex/v/";
const TS: &str = "2026-08-20T00:00:00Z";
const TRAJ: &str = "http://ex/traj";

fn run(dir: &Path, db: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_quipu"))
        .current_dir(dir)
        .env("HOME", dir)
        .env_remove("QUIPU_CONFIG")
        .args(args)
        .args(["--db", db.to_str().unwrap()])
        .output()
        .unwrap()
}

/// A HOME whose user config names the store namespace: Quipu has no default.
fn config_home(home: &Path, ns: &str) {
    let dir = home.join(".config/bobbin");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        format!("[quipu]\nbase_ns = \"{ns}\"\n"),
    )
    .unwrap();
}

fn assert_ok(out: &Output) {
    assert!(
        out.status.success(),
        "exit {:?}: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn put(store: &mut Store, s: &str, p: &str, value: Value) {
    let datum = Datum {
        entity: store.intern(s).unwrap(),
        attribute: store.intern(p).unwrap(),
        value,
        valid_from: TS.to_string(),
        valid_to: None,
        op: Op::Assert,
    };
    store.transact(&[datum], TS, None, Some("test")).unwrap();
}

fn edge(store: &mut Store, s: &str, p: &str, o: &str) {
    let o = store.intern(o).unwrap();
    put(store, s, p, Value::Ref(o));
}

/// s1 feeds the verified step, s2 is a detour (out of cone), s3 verifies.
fn seed_trajectory(db: &Path) {
    let mut store = Store::open(db.to_str().unwrap()).unwrap();
    store.set_base_ns(NS);
    let v = PathVocab::new(NS);
    let produces = format!("{NS}produces");
    let consumed_by = format!("{NS}consumedBy");
    for (iri, n) in [
        ("http://ex/s1", 1),
        ("http://ex/s2", 2),
        ("http://ex/s3", 3),
    ] {
        edge(&mut store, iri, &v.step_of, TRAJ);
        put(&mut store, iri, &v.step_order, Value::Int(n));
        put(&mut store, iri, &v.action_kind, Value::Str("edit".into()));
    }
    edge(&mut store, "http://ex/s1", &produces, "http://ex/a1");
    edge(&mut store, "http://ex/a1", &consumed_by, "http://ex/s3");
    edge(&mut store, "http://ex/s2", &produces, "http://ex/a2");
    edge(
        &mut store,
        "http://ex/s3",
        &v.verified_by,
        "http://ex/verif",
    );
    put(
        &mut store,
        "http://ex/verif",
        &v.falsifier,
        Value::Str("a non-200 from /health".into()),
    );
}

fn draft_args<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![
        "path",
        "draft",
        TRAJ,
        "--name",
        "gp-fast",
        "--label",
        "the short path",
        "--via",
        "http://ex/v/produces",
        "--via",
        "http://ex/v/consumedBy",
        "--dead-end",
        "http://ex/s2",
    ];
    args.extend_from_slice(extra);
    args
}

#[test]
fn path_draft_json_reports_the_draft_and_text_stays_turtle() {
    let dir = tempfile::tempdir().unwrap();
    config_home(dir.path(), NS);
    let db = dir.path().join("path.db");
    seed_trajectory(&db);

    let text = run(dir.path(), &db, &draft_args(&[]));
    assert_ok(&text);
    let ttl = String::from_utf8(text.stdout).unwrap();
    assert!(ttl.starts_with("@prefix : <http://ex/v/> ."), "{ttl}");

    let json = run(dir.path(), &db, &draft_args(&["--json"]));
    assert_ok(&json);
    let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(report["trajectory"], TRAJ);
    assert_eq!(report["golden_path"], "http://ex/v/gp-fast");
    assert_eq!(report["name"], "gp-fast");
    assert_eq!(report["label"], "the short path");
    assert_eq!(report["written"], false);
    assert_eq!(report["dead_ends"], serde_json::json!(["http://ex/s2"]));
    assert_eq!(
        report["omissions"],
        serde_json::json!([{
            "index": 0,
            "step": "http://ex/s2",
            "authority": "cone-analysis",
            "ruling": null,
        }])
    );
    // The JSON carries exactly the Turtle the text form prints.
    assert_eq!(report["turtle"], ttl.as_str());

    // A human cut is reported with its Decision, after the mechanical ones.
    let cut = run(
        dir.path(),
        &db,
        &draft_args(&["--omit", "http://ex/s1", "--by", "http://ex/d/9", "--json"]),
    );
    assert_ok(&cut);
    let report: serde_json::Value = serde_json::from_slice(&cut.stdout).unwrap();
    assert_eq!(report["omissions"][1]["step"], "http://ex/s1");
    assert_eq!(report["omissions"][1]["authority"], "human-decision");
    assert_eq!(report["omissions"][1]["ruling"], "http://ex/d/9");

    // Errors keep their exit and leave stdout empty in either format.
    for extra in [&["--json"][..], &[][..]] {
        let mut bad = draft_args(&["--omit", "http://ex/nowhere", "--by", "http://ex/d/1"]);
        bad.extend_from_slice(extra);
        let out = run(dir.path(), &db, &bad);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("does not contain"));
    }
}

/// A store whose policy refused one write, leaving a sealed quarantine entry.
fn seed_quarantine(db: &Path, key_dir: &Path) {
    let ns = quipu::namespace::DEFAULT_BASE_NS;
    let mut store = Store::open(db.to_str().unwrap()).unwrap();
    store.set_base_ns(ns);
    store.governance_config_mut().enforce_on_write = true;
    store.governance_config_mut().quarantine.retain_full = vec!["*".into()];
    let identity = quipu::signing::SigningIdentity::load(&key_dir.join("k.pk8"), "quipu").unwrap();
    store.set_signing_identity(std::sync::Arc::new(identity));
    let policy = "http://ex/policy/label";
    let policy_class = format!("{ns}Policy");
    edge(
        &mut store,
        policy,
        quipu::namespace::RDF_TYPE,
        &policy_class,
    );
    for (field, value) in [
        ("targets", "http://ex/Doc"),
        (
            "claim",
            "ASK { $target <http://www.w3.org/2000/01/rdf-schema#label> ?l }",
        ),
        ("boundary", "action"),
        ("effect", "deny"),
    ] {
        put(
            &mut store,
            policy,
            &format!("{ns}{field}"),
            Value::Str(value.into()),
        );
    }
    let doc_type = Value::Ref(store.intern("http://ex/Doc").unwrap());
    let refused = [Datum {
        entity: store.intern("http://ex/doc1").unwrap(),
        attribute: store.intern(quipu::namespace::RDF_TYPE).unwrap(),
        value: doc_type,
        valid_from: TS.to_string(),
        valid_to: None,
        op: Op::Assert,
    }];
    store.set_principal_chain(vec!["amaru".into()]);
    store
        .transact(&refused, TS, Some("amaru"), Some("test"))
        .expect_err("an unlabeled Doc is refused");
    let entries = quipu::governance::quarantine::entries(&store, None).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].sealed_delta);
}

fn sealed(db: &Path) -> Vec<bool> {
    let mut store = Store::open(db.to_str().unwrap()).unwrap();
    store.set_base_ns(quipu::namespace::DEFAULT_BASE_NS);
    quipu::governance::quarantine::entries(&store, None)
        .unwrap()
        .iter()
        .map(|e| e.sealed_delta)
        .collect()
}

#[test]
fn quarantine_purge_json_reports_the_purge_and_keeps_its_guard() {
    let dir = tempfile::tempdir().unwrap();
    config_home(dir.path(), quipu::namespace::DEFAULT_BASE_NS);
    let json_db = dir.path().join("json.db");
    let text_db = dir.path().join("text.db");
    seed_quarantine(&json_db, dir.path());
    seed_quarantine(&text_db, dir.path());

    // The unscoped guard holds in both formats and touches nothing.
    for extra in [&["--json"][..], &[][..]] {
        let mut args = vec!["audit", "quarantine", "purge"];
        args.extend_from_slice(extra);
        let out = run(dir.path(), &json_db, &args);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("--all"));
    }
    assert_eq!(sealed(&json_db), [true]);

    // A scope that matches nothing reports zero.
    let none = run(
        dir.path(),
        &json_db,
        &[
            "audit",
            "quarantine",
            "purge",
            "--graph",
            "http://ex/elsewhere",
            "--json",
        ],
    );
    assert_ok(&none);
    let report: serde_json::Value = serde_json::from_slice(&none.stdout).unwrap();
    assert_eq!(report["purged"], 0);
    assert_eq!(report["graph"], "http://ex/elsewhere");
    assert_eq!(report["all"], false);
    assert_eq!(sealed(&json_db), [true]);

    let purged = run(
        dir.path(),
        &json_db,
        &["audit", "quarantine", "purge", "--all", "--json"],
    );
    assert_ok(&purged);
    let report: serde_json::Value = serde_json::from_slice(&purged.stdout).unwrap();
    assert_eq!(report["purged"], 1);
    assert_eq!(report["all"], true);
    assert!(report["graph"].is_null() && report["before"].is_null());
    assert!(report["purged_at"].as_str().unwrap().contains('T'));
    assert_eq!(
        report["kept"],
        serde_json::json!(["verdict", "digests", "seal"])
    );
    assert_eq!(sealed(&json_db), [false], "the same effect as text");

    // Text output is unchanged and has the same effect.
    let text = run(
        dir.path(),
        &text_db,
        &["audit", "quarantine", "purge", "--all"],
    );
    assert_ok(&text);
    assert_eq!(
        String::from_utf8(text.stdout).unwrap(),
        "purged the sealed content of 1 quarantine entr(y/ies); their verdicts and digests \
         are kept\n"
    );
    assert_eq!(sealed(&text_db), [false]);

    // A bad age keeps its error exit with nothing on stdout.
    let bad = run(
        dir.path(),
        &json_db,
        &[
            "audit",
            "quarantine",
            "purge",
            "--older-than",
            "soon",
            "--json",
        ],
    );
    assert_eq!(bad.status.code(), Some(1));
    assert!(bad.stdout.is_empty());
}
