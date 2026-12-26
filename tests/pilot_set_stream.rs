//! The replication stream of an enrolled legacy store, through cutover and back.
#![cfg(all(feature = "shacl", feature = "onnx", feature = "server"))]
#![cfg(all(unix, feature = "ownership-witness-s3"))]

#[test]
fn enrolled_legacy_store_streams_through_cutover_and_reverse() {
    let home = tempfile::tempdir().unwrap();
    let status = std::process::Command::new("python3")
        .args([
            "-IB",
            "tests/pilot_set_stream.py",
            env!("CARGO_BIN_EXE_quipu"),
            env!("CARGO_BIN_EXE_quipu-server"),
        ])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home.path())
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
}
