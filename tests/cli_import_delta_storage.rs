//! `import delta` is transient: it verifies in a fresh in-memory store, so the
//! storage options it cannot honour are refused before any work, and the
//! no-file default is kept.
#![cfg(feature = "shacl")]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_quipu"))
        .env_clear()
        .env("HOME", cwd.join("home"))
        .env("XDG_CONFIG_HOME", cwd.join("home/config"))
        .env("XDG_CACHE_HOME", cwd.join("home/cache"))
        .env("PATH", "/usr/bin:/bin")
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap()
}

fn ok(cwd: &Path, args: &[&str]) -> String {
    let output = run(cwd, args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn refused(cwd: &Path, args: &[&str], needle: &str) {
    let output = run(cwd, args);
    assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains(needle), "{args:?}: {stderr}");
}

/// A parent share and a delta against it, produced through the real CLI in
/// `dir/producer`, so the consumer directory starts empty.
fn parent_and_delta(dir: &Path) -> (String, String) {
    let producer = dir.join("producer");
    fs::create_dir_all(&producer).unwrap();
    let db = producer.join("p.db");
    let db = db.to_str().unwrap();
    fs::write(
        producer.join("a.ttl"),
        "<http://example.org/a> <http://example.org/p> \"one\" .\n",
    )
    .unwrap();
    fs::write(
        producer.join("b.ttl"),
        "<http://example.org/b> <http://example.org/p> \"two\" .\n",
    )
    .unwrap();
    let parent = producer.join("parent");
    let child = producer.join("child");
    ok(&producer, &["knot", "a.ttl", "--db", db]);
    ok(
        &producer,
        &[
            "share",
            "--output",
            parent.to_str().unwrap(),
            "--no-shapes",
            "--destination",
            "internal",
            "--db",
            db,
        ],
    );
    ok(&producer, &["knot", "b.ttl", "--db", db]);
    ok(
        &producer,
        &[
            "share",
            "--output",
            child.to_str().unwrap(),
            "--no-shapes",
            "--destination",
            "internal",
            "--since",
            parent.to_str().unwrap(),
            "--db",
            db,
        ],
    );
    (
        parent.to_str().unwrap().to_owned(),
        child.to_str().unwrap().to_owned(),
    )
}

#[test]
fn import_delta_stays_transient_and_refuses_storage_options() {
    let dir = tempfile::tempdir().unwrap();
    let (parent, child) = parent_and_delta(dir.path());
    let consumer = dir.path().join("consumer");
    fs::create_dir_all(consumer.join("home")).unwrap();

    // The default verifies in memory and leaves no database behind.
    let imported = ok(&consumer, &["import", "delta", &parent, &child]);
    assert!(imported.contains("share_id"), "{imported}");
    assert!(!consumer.join(".bobbin").exists());

    // A database the command would never open is refused before any work.
    let target = consumer.join("target.db");
    let target = target.to_str().unwrap();
    for args in [
        vec!["import", "delta", &parent, &child, "--db", target],
        vec!["import", "delta", "--db", target, &parent, &child],
    ] {
        refused(&consumer, &args, "--db is invalid for import delta");
    }
    // A destination the command never applied is unknown syntax.
    refused(
        &consumer,
        &[
            "import",
            "delta",
            &parent,
            &child,
            "--destination",
            "internal",
        ],
        "unknown option for import delta: --destination",
    );
    // Companion: unpack applies only the outward default and refuses the flag.
    refused(
        &consumer,
        &["unpack", "x.pendant.db", "--destination", "internal"],
        "unknown option for unpack: --destination",
    );
    assert!(!Path::new(target).exists());
    assert!(!consumer.join(".bobbin").exists());
    assert!(!consumer.join("x.pendant.db").exists());
}

#[test]
fn import_delta_help_names_its_transient_contract() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("home")).unwrap();
    let help = ok(dir.path(), &["import", "delta", "--help"]);
    assert!(
        help.contains("Transient: verifies in a fresh in-memory store"),
        "{help}"
    );
    assert!(help.contains("refuses --db"), "{help}");
    let delta = help.split("qp import delta").nth(1).unwrap();
    assert!(!delta.contains("--destination"), "{help}");

    let index = include_str!("../docs/book/src/reference/cli-commands.md");
    let section = index
        .split("### `qp import delta`")
        .nth(1)
        .and_then(|rest| rest.split("\n### ").next())
        .expect("generated index section");
    assert!(section.contains("Transient:"), "{section}");
    assert!(section.contains("refuses `--db`"), "{section}");
    assert!(!section.contains("--destination"), "{section}");
}
