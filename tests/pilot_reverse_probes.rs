//! Set-reverse probes that drive the built CLI, each in its own disposable HOME.
#![cfg(feature = "shacl")]
#![cfg(all(unix, feature = "ownership-witness-s3"))]

fn probe(script: &str) {
    let home = tempfile::tempdir().unwrap();
    let status = std::process::Command::new("python3")
        .args(["-IB", script, env!("CARGO_BIN_EXE_quipu")])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home.path())
        .status()
        .unwrap();
    assert!(status.success(), "{script}: {status}");
}

#[test]
fn refuses_a_partial_last_journal_record() {
    probe("tests/pilot_reverse_partial_tail.py");
}

#[test]
fn matches_members_by_whole_iri() {
    probe("tests/pilot_reverse_iri_boundary.py");
}
