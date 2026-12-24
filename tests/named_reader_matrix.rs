#![cfg(all(feature = "shacl", feature = "onnx", feature = "server"))]
#![cfg(all(unix, feature = "ownership-witness-s3"))]
//! No named read-only credential can write, on two live loopback servers.
//!
//! The lab script owns the matrix so the qualification lab and CI run the same
//! requests. `named_reader_routes.rs` checks its route table without a server.

#[test]
fn no_read_only_credential_writes_on_either_server() {
    let home = tempfile::tempdir().unwrap();
    let report = home.path().join("report.json");
    let output = std::process::Command::new("python3")
        .args([
            "-B",
            "docs/probes/seeds-routed-lab/read_only.py",
            "--quipu",
            env!("CARGO_BIN_EXE_quipu"),
            "--server",
            env!("CARGO_BIN_EXE_quipu-server"),
            "--output",
        ])
        .arg(&report)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    println!("{stdout}");
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    assert_eq!(report["status"], "PASS");
    assert!(report["readers"].as_array().unwrap().len() >= 10);
    for server in ["central", "owner"] {
        assert!(!report["routes"][server].as_array().unwrap().is_empty());
    }
}
