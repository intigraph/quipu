//! `quipu unravel --tx` rejects a malformed transaction number whatever other
//! flags are present, and valid snapshots still filter as before.
#![cfg(feature = "shacl")]
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_quipu"))
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap()
}

/// Two transactions with distinct valid times: tx 1 asserts `urn:a` valid
/// from January, tx 2 asserts `urn:b` valid from June.
fn snapshots(dir: &Path) {
    fs::write(dir.join("a.nt"), "<urn:a> <urn:p> \"one\" .\n").unwrap();
    fs::write(dir.join("b.nt"), "<urn:b> <urn:p> \"two\" .\n").unwrap();
    for (file, ts) in [
        ("a.nt", "2026-01-01T00:00:00Z"),
        ("b.nt", "2026-06-01T00:00:00Z"),
    ] {
        let out = run(dir, &["knot", file, "--timestamp", ts, "--db", "s.db"]);
        assert!(out.status.success(), "{out:?}");
    }
}

fn entities(dir: &Path, args: &[&str]) -> Vec<String> {
    let mut full = vec!["unravel"];
    full.extend_from_slice(args);
    full.extend_from_slice(&["--db", "s.db"]);
    let out = run(dir, &full);
    assert!(out.status.success(), "{args:?}: {out:?}");
    let mut found: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("urn:").map(|r| r[..1].to_string()))
        .collect();
    found.sort();
    found
}

#[test]
fn malformed_tx_exits_2_before_the_store_with_or_without_valid_time() {
    let dir = tempfile::tempdir().unwrap();
    let cases: &[(&str, &str)] = &[
        ("abc", "\"abc\""),
        ("-1", "\"-1\""),
        ("+1", "\"+1\""),
        ("", "\"\""),
        ("99999999999999999999", "\"99999999999999999999\""),
    ];
    for (value, named) in cases {
        for extra in [&[][..], &["--valid-at", "2026-01-01"][..]] {
            let mut args = vec!["unravel", "--tx", value];
            args.extend_from_slice(extra);
            args.extend_from_slice(&["--db", "never.db"]);
            let out = run(dir.path(), &args);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
            assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
            assert!(
                stderr.contains("--tx") && stderr.contains(named),
                "{stderr}"
            );
        }
    }
    for extra in [&[][..], &["--valid-at", "2026-01-01"][..]] {
        let mut args = vec!["unravel", "--db", "never.db"];
        args.extend_from_slice(extra);
        args.push("--tx");
        let missing = run(dir.path(), &args);
        assert_eq!(missing.status.code(), Some(2), "{missing:?}");
        assert!(missing.stdout.is_empty(), "{missing:?}");
        assert!(String::from_utf8_lossy(&missing.stderr).contains("--tx requires"));
    }
    assert!(!dir.path().join("never.db").exists(), "store was opened");
}

#[test]
fn valid_tx_valid_time_and_both_filter_distinct_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    snapshots(dir.path());
    let d = dir.path();
    assert_eq!(entities(d, &["--tx", "1"]), ["a"]);
    assert_eq!(entities(d, &["--tx", "2"]), ["a", "b"]);
    assert_eq!(entities(d, &["--valid-at", "2026-03-01T00:00:00Z"]), ["a"]);
    assert_eq!(
        entities(d, &["--valid-at", "2026-07-01T00:00:00Z"]),
        ["a", "b"]
    );
    let both = ["--tx", "1", "--valid-at", "2026-07-01T00:00:00Z"];
    assert_eq!(entities(d, &both), ["a"]);
}
