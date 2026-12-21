#![cfg(all(feature = "shacl", feature = "onnx", feature = "server"))]
#![cfg(all(unix, feature = "ownership-witness-s3"))]
//! End-to-end ingress rehearsal on disposable enrolled SQLite files.

#[test]
fn github_owner_round_trip() {
    let home = tempfile::tempdir().unwrap();
    let status = std::process::Command::new("python3")
        .args([
            "-IB",
            "tests/github_owner.py",
            env!("CARGO_BIN_EXE_quipu"),
            env!("CARGO_BIN_EXE_quipu-server"),
        ])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home.path())
        .status()
        .unwrap();
    assert!(status.success());

    let open = |name: &str| {
        let file = home.path().join("round-trip").join(name);
        quipu::Store::open_read_only(file.to_str().unwrap()).unwrap()
    };
    let legacy = open("legacy.db");
    let owner = open("owner.db");
    let input = serde_json::json!({
        "graph": "https://example.org/operational/github",
        "verbose": true,
        "query": "SELECT ?s ?p ?o WHERE { ?s ?p ?o } ORDER BY ?s ?p ?o"
    });
    let accepted = quipu::tool_query(&owner, &input).unwrap();
    let reconciled = quipu::tool_query(&legacy, &input).unwrap();
    assert_eq!(accepted["count"], 11);
    assert_eq!(accepted["rows"].as_array().unwrap().len(), 11);
    assert_eq!(reconciled["rows"], accepted["rows"]);
    assert_eq!(owner.refusals_by_gate().unwrap(), vec![("shacl".into(), 1)]);
    assert!(legacy.refusals_by_gate().unwrap().is_empty());
}
