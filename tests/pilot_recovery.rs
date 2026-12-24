//! Offline crash recovery of one ingress owner handoff and its fenced reverse.
#![cfg(all(feature = "shacl", feature = "onnx", feature = "server"))]
// The fault shim interposes libc syncs through LD_PRELOAD.
#![cfg(all(target_os = "linux", feature = "ownership-witness-s3"))]

#[test]
fn killed_handoff_and_reverse_recover_exactly() {
    let home = tempfile::tempdir().unwrap();
    let status = std::process::Command::new("python3")
        .args([
            "-IB",
            "tests/pilot_recovery.py",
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
