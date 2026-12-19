//! CLI admission for `quipu share --require-profile`/`--require-profile-sha256`.
#![cfg(feature = "shacl")]

use std::path::Path;
use std::process::{Command, Output};

const TS: &str = "2026-12-18T00:00:00Z";
const REF: &str = "seeds-v0.22.1@30e17964";
const PROFILE: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n<urn:profile:Thing> a sh:NodeShape ; sh:targetClass <urn:Thing> .\n";

fn digest() -> String {
    use sha2::Digest;
    let hex: String = sha2::Sha256::digest(PROFILE.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

fn quipu(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_quipu"))
        .args(args)
        .output()
        .unwrap()
}

fn producer(root: &Path) -> String {
    let db = root.join("producer.db");
    let mut store = quipu::Store::open(db.to_str().unwrap()).unwrap();
    store.load_shapes(REF, PROFILE, TS).unwrap();
    quipu::ingest_rdf(
        &mut store,
        &b"<urn:one> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <urn:Thing> .\n"[..],
        oxrdfio::RdfFormat::NTriples,
        None,
        TS,
        None,
        None,
    )
    .unwrap();
    let graph = store.overlay_create("urn:test:catalogue", 0).unwrap();
    quipu::rdf::ingest_rdf_to_graph(
        &mut store,
        include_bytes!("fixtures/share-catalogue.ttl").as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        TS,
        None,
        Some("test-catalogue"),
        graph,
    )
    .unwrap();
    db.to_str().unwrap().to_string()
}

fn share(db: &str, out: &Path, extra: &[&str]) -> Output {
    let mut args = vec![
        "share",
        "--output",
        out.to_str().unwrap(),
        "--no-queries",
        "--destination",
        "internal",
    ];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--db", db]);
    quipu(&args)
}

fn manifest(out: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(out.join("manifest.json")).unwrap()).unwrap()
}

#[test]
fn share_admits_both_flags_and_seals_the_declaration() {
    let root = tempfile::tempdir().unwrap();
    let db = producer(root.path());
    let digest = digest();
    let out = root.path().join("both");
    let result = share(
        &db,
        &out,
        &[
            "--require-profile",
            REF,
            "--require-profile-sha256",
            &digest,
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest = manifest(&out);
    assert_eq!(manifest["required_profile"]["reference"], REF);
    assert_eq!(manifest["required_profile"]["digest"], digest.as_str());
}

#[test]
fn share_without_flags_declares_nothing() {
    let root = tempfile::tempdir().unwrap();
    let db = producer(root.path());
    let out = root.path().join("neither");
    let result = share(&db, &out, &[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(manifest(&out).get("required_profile").is_none());
}

#[test]
fn share_refuses_a_missing_partner_or_malformed_digest_without_output() {
    let root = tempfile::tempdir().unwrap();
    let db = producer(root.path());
    let digest = digest();
    let upper = digest.to_uppercase().replacen("SHA256", "sha256", 1);
    let cases: [(&str, Vec<&str>, &str); 5] = [
        (
            "ref-only",
            vec!["--require-profile", REF],
            "requires both --require-profile",
        ),
        (
            "digest-only",
            vec!["--require-profile-sha256", &digest],
            "requires both --require-profile",
        ),
        (
            "short",
            vec![
                "--require-profile",
                REF,
                "--require-profile-sha256",
                "sha256:abc",
            ],
            "lowercase sha256:<64 hex>",
        ),
        (
            "upper",
            vec!["--require-profile", REF, "--require-profile-sha256", &upper],
            "lowercase sha256:<64 hex>",
        ),
        (
            "unprefixed",
            vec![
                "--require-profile",
                REF,
                "--require-profile-sha256",
                digest.trim_start_matches("sha256:"),
            ],
            "lowercase sha256:<64 hex>",
        ),
    ];
    for (name, extra, expected) in cases {
        let out = root.path().join(name);
        let result = share(&db, &out, &extra);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(1), "{name}: {stderr}");
        assert!(stderr.contains(expected), "{name}: {stderr}");
        assert!(!out.exists(), "{name} wrote output");
    }
}

#[test]
fn required_recipient_profile_refuses_without_staging_then_admits_after_setup() {
    let root = tempfile::tempdir().unwrap();
    let db = producer(root.path());
    let digest = digest();
    let out = root.path().join("bundle");
    let shared = share(
        &db,
        &out,
        &[
            "--require-profile",
            REF,
            "--require-profile-sha256",
            &digest,
        ],
    );
    assert!(
        shared.status.success(),
        "{}",
        String::from_utf8_lossy(&shared.stderr)
    );

    let recipient = root.path().join("recipient.db");
    let recipient = recipient.to_str().unwrap();
    let store = quipu::Store::open(recipient).unwrap();
    let before = store.latest_tx_id().unwrap();
    drop(store);
    let refused = quipu(&["import", out.to_str().unwrap(), "--db", recipient]);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{stderr}");
    assert!(
        stderr.contains("no import was staged") && stderr.contains("quipu shapes load"),
        "{stderr}"
    );
    assert!(stderr.contains(REF) && stderr.contains(&digest), "{stderr}");
    let store = quipu::Store::open(recipient).unwrap();
    assert_eq!(store.latest_tx_id().unwrap(), before, "refusal staged data");
    assert!(
        store.list_shapes().unwrap().is_empty(),
        "shapes auto-installed"
    );
    drop(store);

    let profile = root.path().join("profile.ttl");
    std::fs::write(&profile, PROFILE).unwrap();
    let setup = quipu(&[
        "shapes",
        "load",
        REF,
        profile.to_str().unwrap(),
        "--db",
        recipient,
    ]);
    assert!(
        setup.status.success(),
        "{}",
        String::from_utf8_lossy(&setup.stderr)
    );
    let admitted = quipu(&["import", out.to_str().unwrap(), "--db", recipient]);
    assert!(
        admitted.status.success(),
        "{}",
        String::from_utf8_lossy(&admitted.stderr)
    );
}
