#![cfg(feature = "shacl")]
#![cfg(unix)]
//! Command-level checks using only an empty private directory.
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn missing_snapshot_and_invalid_age_never_initialize_state() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let run = |age: &str| {
        Command::new(env!("CARGO_BIN_EXE_quipu-search-metrics"))
            .env_clear()
            .current_dir(dir.path())
            .arg(dir.path())
            .arg(age)
            .output()
            .unwrap()
    };
    let missing = run("60");
    assert!(missing.status.success());
    assert!(missing.stderr.is_empty());
    assert_eq!(
        missing.stdout,
        b"# TYPE quipu_search_aggregate_collector_success gauge\nquipu_search_aggregate_collector_success 0\n"
    );
    for age in ["0", "-1", "private"] {
        let invalid = run(age);
        assert_eq!(invalid.status.code(), Some(2));
        assert!(invalid.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&invalid.stderr).contains(age));
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
