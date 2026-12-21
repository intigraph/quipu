#![cfg(feature = "shacl")]
#![cfg(all(unix, feature = "ownership-witness-s3"))]

#[test]
fn reverse_and_retire_enrolled_wal_set() {
    let home = tempfile::tempdir().unwrap();
    let status = std::process::Command::new("python3")
        .args([
            "-IB",
            "tests/pilot_set_reverse.py",
            env!("CARGO_BIN_EXE_quipu"),
        ])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home.path())
        .status()
        .unwrap();
    assert!(status.success());
}
