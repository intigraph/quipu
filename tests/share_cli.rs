//! End-to-end contract for the git-native `quipu share` command.
#![cfg(feature = "shacl")]

use std::process::Command;

#[test]
fn cli_writes_byte_identical_shares_for_unchanged_state() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("source.db");
    let mut store = quipu::Store::open(db.to_str().unwrap()).unwrap();
    quipu::ingest_rdf(
        &mut store,
        &b"<urn:z> <urn:p> \"last\" .\n<urn:a> <urn:p> \"first\" .\n"[..],
        oxrdfio::RdfFormat::NTriples,
        None,
        "2026-08-29T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    store
        .load_shapes(
            "fixture-shapes",
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n",
            "2026-08-29",
        )
        .unwrap();
    seed_catalogue(&mut store);
    drop(store);

    let first = root.path().join("first");
    let second = root.path().join("second");
    for out in [&first, &second] {
        let result = Command::new(env!("CARGO_BIN_EXE_quipu"))
            .args([
                "share",
                "--output",
                out.to_str().unwrap(),
                "--turtle",
                "--db",
                db.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "quipu share failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("shared sha256:"));
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(out.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["pack_dir"], "pendant");
    }

    for file in ["manifest.json", "export.nt", "shapes.ttl", "export.ttl"] {
        assert_eq!(
            std::fs::read(first.join(file)).unwrap(),
            std::fs::read(second.join(file)).unwrap(),
            "{file} changed although graph state did not"
        );
    }
}

#[test]
fn cli_keeps_an_explicit_repository_directory() {
    let root = tempfile::tempdir().unwrap();
    let output = root.path().join("output");
    let db = root.path().join("source.db");
    let result = Command::new(env!("CARGO_BIN_EXE_quipu"))
        .args([
            "share",
            "--output",
            output.to_str().unwrap(),
            "--pack-dir",
            "knowledge",
            "--no-shapes",
            "--no-queries",
            "--destination",
            "internal",
            "--db",
            db.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["pack_dir"], "knowledge");
}

#[test]
fn cli_refuses_empty_shapes_unless_explicitly_requested() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("empty.db");
    let mut store = quipu::Store::open(db.to_str().unwrap()).unwrap();
    seed_catalogue(&mut store);
    drop(store);

    let refused = root.path().join("refused");
    let result = Command::new(env!("CARGO_BIN_EXE_quipu"))
        .args([
            "share",
            "--output",
            refused.to_str().unwrap(),
            "--db",
            db.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("no loaded shape sets"));
    assert!(!refused.exists());

    let explicit = root.path().join("explicit");
    let result = Command::new(env!("CARGO_BIN_EXE_quipu"))
        .args([
            "share",
            "--output",
            explicit.to_str().unwrap(),
            "--no-shapes",
            "--db",
            db.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(
        std::fs::metadata(explicit.join("shapes.ttl"))
            .unwrap()
            .len(),
        0
    );
}

fn seed_catalogue(store: &mut quipu::Store) {
    let graph = store.overlay_create("urn:test:catalogue", 0).unwrap();
    quipu::rdf::ingest_rdf_to_graph(
        store,
        include_bytes!("fixtures/share-catalogue.ttl").as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-08-01T00:00:00Z",
        None,
        Some("test-catalogue"),
        graph,
    )
    .unwrap();
}

#[test]
fn outward_cli_distinguishes_cannot_verify_from_violation() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("source.db");
    let mut store = quipu::Store::open(db.to_str().unwrap()).unwrap();
    let empty = root.path().join("empty");
    let run = |out: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_quipu"))
            .args([
                "share",
                "--output",
                out.to_str().unwrap(),
                "--no-shapes",
                "--db",
                db.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let result = run(&empty);
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("cannot verify"));
    assert!(!empty.exists());
    seed_catalogue(&mut store);
    let clean = root.path().join("clean");
    assert_eq!(run(&clean).status.code(), Some(0));
    quipu::ingest_rdf(
        &mut store,
        &b"<urn:leak> <urn:p> \"FIXTURE_PRIVATE_TOKEN\" ."[..],
        oxrdfio::RdfFormat::NTriples,
        None,
        "2026-08-01T00:00:01Z",
        None,
        Some("sabotage"),
    )
    .unwrap();
    let bad = root.path().join("bad");
    assert_eq!(run(&bad).status.code(), Some(1));
    assert!(!bad.exists());
}

/// A share manifest has no actor field, so `share --actor` used to be admitted
/// and then dropped. It is now refused at admission: exit 2, before the store
/// is opened or any output is written, whatever label is supplied. Omitting
/// the flag still shares, and two runs still produce identical manifests.
#[test]
fn share_refuses_actor_before_touching_store_or_output() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("source.db");
    let mut store = quipu::Store::open(db.to_str().unwrap()).unwrap();
    seed_catalogue(&mut store);
    drop(store);
    let before = std::fs::read(&db).unwrap();
    let share = |out: &std::path::Path, actor: Option<&str>| {
        let mut args = vec![
            "share".to_string(),
            "--output".into(),
            out.to_str().unwrap().into(),
            "--no-shapes".into(),
        ];
        if let Some(actor) = actor {
            args.extend(["--actor".into(), actor.into()]);
        }
        args.extend(["--db".into(), db.to_str().unwrap().into()]);
        Command::new(env!("CARGO_BIN_EXE_quipu"))
            .args(&args)
            .output()
            .unwrap()
    };

    for actor in ["alice", "urn:actor:bob"] {
        let out = root.path().join(format!("refused-{}", actor.len()));
        let result = share(&out, Some(actor));
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(2), "{actor}: {stderr}");
        assert!(
            stderr.contains("share does not accept --actor"),
            "{actor}: {stderr}"
        );
        assert!(result.stdout.is_empty(), "{actor}");
        assert!(!out.exists(), "{actor}: output written");
        assert_eq!(std::fs::read(&db).unwrap(), before, "{actor}: store touched");
    }

    let first = root.path().join("first");
    let second = root.path().join("second");
    for out in [&first, &second] {
        let result = share(out, None);
        assert_eq!(
            result.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    assert_eq!(
        std::fs::read(first.join("manifest.json")).unwrap(),
        std::fs::read(second.join("manifest.json")).unwrap()
    );
    let manifest = std::fs::read_to_string(first.join("manifest.json")).unwrap();
    assert!(!manifest.contains("actor"), "{manifest}");
}
