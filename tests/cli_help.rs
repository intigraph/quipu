//! Help/usage must be a pure operation of the actual CLI binary.
#![cfg(feature = "shacl")]
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_quipu"))
        .env_clear()
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("home/config"))
        .env("XDG_CACHE_HOME", root.join("home/cache"))
        .env("PATH", "/usr/bin:/bin")
        .current_dir(root.join("cwd"))
        .args(args)
        .output()
        .unwrap()
}
fn sandbox() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("home")).unwrap();
    fs::create_dir(dir.path().join("cwd")).unwrap();
    dir
}
fn snapshot(root: &Path) -> Vec<(std::path::PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(snapshot(&path));
        } else {
            files.push((
                path.clone(),
                fs::read(&path).unwrap(),
                fs::metadata(path).unwrap().modified().unwrap(),
            ));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}
fn paths() -> BTreeSet<String> {
    // Enumeration is syntax data only: every assertion below executes the
    // real binary and examines filesystem/process effects, never a mock parser.
    include_str!("../src/cli_input/catalogue.rs")
        .lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix("spec!(\"")?
                .split('"')
                .next()
                .map(str::to_owned)
        })
        .collect()
}
const PILOT_BUILT: bool = cfg!(all(unix, feature = "ownership-witness-s3"));
fn is_pilot(path: &str) -> bool {
    path == "pilot" || path.starts_with("pilot ")
}
#[test]
fn every_command_and_nested_help_is_store_and_config_free() {
    let paths = paths();
    assert!(paths.len() > 100);
    let dir = sandbox();
    let root = dir.path();
    // Invalid config would emit a warning if the help path ever loaded it.
    fs::create_dir(root.join("cwd/.bobbin")).unwrap();
    fs::write(root.join("cwd/.bobbin/config.toml"), "invalid TOML [").unwrap();
    let before = snapshot(root);
    for path in paths {
        for flag in ["-h", "--help"] {
            let mut args: Vec<_> = path.split_whitespace().collect();
            args.push(flag);
            let output = run(root, &args);
            assert!(output.status.success(), "{args:?}: {output:?}");
            assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
            let help = String::from_utf8(output.stdout).unwrap();
            assert!(help.contains(&format!("qp {path}")), "{args:?}: {help}");
            // Mini commands name their owner map instead of the local store:
            // they take no --db (src/cli_input.rs), so each path gets the
            // footer that is true for it, never neither.
            if path == "mini" || path.starts_with("mini ") {
                assert!(
                    help.contains("Owner map: QUIPU_MINI_OWNERS")
                        && !help.contains(".bobbin/quipu/quipu.db"),
                    "{args:?}: {help}"
                );
            } else if path == "fluent" || path.starts_with("fluent ") {
                // Fluent is HTTP-only (src/cli_fluent.rs refuses --db), so its
                // footer names --server and the remote feature, never a store.
                assert!(
                    help.contains("--server <URL>")
                        && help.contains("--db is refused")
                        && help.contains("remote feature")
                        && !help.contains(".bobbin/quipu/quipu.db")
                        && !help.contains("Local store"),
                    "{args:?}: {help}"
                );
            } else if is_pilot(&path) {
                // Feature-gated: help names the feature whether or not it is built.
                assert!(
                    help.contains("cargo feature")
                        && help.contains("ownership-witness-s3")
                        && !help.contains(".bobbin/quipu/quipu.db"),
                    "{args:?}: {help}"
                );
            } else {
                assert!(help.contains(".bobbin/quipu/quipu.db"), "{args:?}: {help}");
            }
            assert_eq!(snapshot(root), before, "{args:?} changed files");
        }
        let mut invalid: Vec<_> = path.split_whitespace().collect();
        invalid.push("--this-option-does-not-exist");
        let output = run(root, &invalid);
        if path == "mini" || path.starts_with("mini ") {
            // Mini's machine contract: a typed JSON refusal, exit 64, no writes.
            assert_eq!(output.status.code(), Some(64), "{invalid:?}: {output:?}");
            let value: serde_json::Value = serde_json::from_slice(&output.stdout)
                .unwrap_or_else(|e| panic!("{invalid:?}: refusal is not JSON: {e}"));
            assert_eq!(value["error"]["code"], "invalid-argv", "{invalid:?}");
            assert_eq!(value["error"]["writes"], "NONE", "{invalid:?}");
        } else if is_pilot(&path) && PILOT_BUILT && path != "pilot" {
            // A built pilot verb refuses an unknown flag itself, before any file.
            assert_eq!(output.status.code(), Some(1), "{invalid:?}: {output:?}");
        } else {
            assert_eq!(output.status.code(), Some(2), "{invalid:?}: {output:?}");
        }
        assert_eq!(snapshot(root), before, "{invalid:?} changed files");
        let args: Vec<_> = std::iter::once("help")
            .chain(path.split_whitespace())
            .collect();
        let output = run(root, &args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        assert_eq!(snapshot(root), before, "{args:?} changed files");
    }
    for args in [
        vec![],
        vec!["-h"],
        vec!["--help"],
        vec!["--version", "--help"],
        vec!["-V", "-h"],
        vec!["help"],
        vec!["help", "--help"],
        vec!["help", "help"],
        vec!["shapes", "help", "load"],
        vec!["import", "review", "help", "notify"],
        vec!["shapes", "-h", "load"],
        vec!["help", "shapes", "load"],
        vec!["entity-ref", "--help"],
        vec!["help", "entity-ref"],
        vec!["entity-ref", "help", "mint"],
        vec!["share", "--project", "--help"],
    ] {
        let output = run(root, &args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        assert_eq!(snapshot(root), before);
    }
    // Nested pilot help is the catalogue's, even where pilot verbs dispatch,
    // and lists a verb's optional flags (set-status --graph-set).
    for args in [
        vec!["pilot", "set-status", "--help"],
        vec!["pilot", "set-status", "--owner-file", "o.db", "-h"],
        vec!["help", "pilot", "set-status"],
    ] {
        let output = run(root, &args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(
            help.contains("--graph-set <VALUE>: Optional"),
            "{args:?}: {help}"
        );
        assert_eq!(snapshot(root), before, "{args:?} changed files");
    }
    if !PILOT_BUILT {
        let output = run(root, &["pilot", "set-status", "--owner-file", "o.db"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("ownership-witness-s3"));
    }
    let output = run(root, &["shapes", "load", "--help"]);
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("qp shapes load <name> <file.ttl>"));
    assert!(help.contains("local database"));
    assert!(help.contains("no --remote flag"));
}
#[test]
fn invalid_syntax_refuses_before_any_store_or_config_access() {
    let dir = sandbox();
    let root = dir.path();
    let before = snapshot(root);
    for args in [
        vec!["not-a-command"],
        vec!["--help", "--bogus"],
        vec!["version", "--bogus"],
        vec!["--version", "--bogus"],
        vec!["-V", "--bogus"],
        vec!["shapes", "bogus"],
        vec!["shapes", "bogus", "--help"],
        vec!["shapes", "load", "s", "s.ttl", "--bogus"],
        vec!["shapes", "list", "extra"],
        vec!["stats", "--remote", "http://localhost"],
        vec!["stats", "--db"],
        vec!["graph", "bogus"],
        vec!["db", "bogus"],
        vec!["ontology", "bogus"],
        vec!["import", "review", "bogus"],
        vec!["audit", "quarantine", "bogus"],
        vec!["policy", "bogus"],
        vec!["fork", "bogus"],
        vec!["hook", "bogus"],
        vec!["hooks", "install", "--bogus"],
        vec!["help", "shapes", "bogus"],
        vec!["entity-ref"],
        vec!["entity-ref", "bogus"],
        vec!["entity-ref", "bogus", "--help"],
        vec!["help", "entity-ref", "bogus"],
        vec!["read", "SELECT * WHERE {}", "--limit", "1"],
    ] {
        let output = run(root, &args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("help"));
        assert_eq!(snapshot(root), before, "{args:?} changed files");
    }
}
#[test]
fn share_refuses_an_actor_it_would_not_record() {
    // `share` writes no operation provenance and its manifest has no declared
    // actor; the only identity it carries is the signed `--attest-agent`.
    // An accepted `--actor` would be silently dropped, so it must be refused.
    let dir = sandbox();
    let root = dir.path();
    let before = snapshot(root);
    let output = run(root, &["share", "--output", "out", "--actor", "alice"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("unknown option for share: --actor"),
        "{output:?}"
    );
    assert_eq!(snapshot(root), before, "refused share changed files");
    let help = run(root, &["share", "--help"]);
    assert!(help.status.success(), "{help:?}");
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(!help.contains("--actor"), "{help}");
    assert!(help.contains("--attest-agent"), "{help}");
}
#[test]
fn real_local_write_read_and_shapes_lifecycle_still_work() {
    let dir = sandbox();
    let root = dir.path();
    fs::write(
        root.join("cwd/data.ttl"),
        "<urn:subject> <urn:predicate> \"value\" .",
    )
    .unwrap();
    fs::write(root.join("cwd/shapes.ttl"), "@prefix sh: <http://www.w3.org/ns/shacl#> . <urn:shape> a sh:NodeShape ; sh:targetClass <urn:Type> .").unwrap();
    for args in [
        vec!["knot", "data.ttl", "--db", "data.db"],
        vec!["shapes", "load", "s", "shapes.ttl", "--db", "data.db"],
        vec!["shapes", "list", "--db", "data.db"],
    ] {
        let output = run(root, &args);
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
    let output = run(
        root,
        &[
            "read",
            "SELECT ?v WHERE { <urn:subject> <urn:predicate> ?v }",
            "--db",
            "data.db",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("value"));
    let before = snapshot(root);
    for args in [
        vec!["shapes", "remove", "--help", "--db", "data.db"],
        vec!["shapes", "--help"],
        vec!["stats", "--bogus", "--db", "data.db"],
    ] {
        let output = run(root, &args);
        assert_eq!(
            output.status.success(),
            !args.contains(&"--bogus"),
            "{output:?}"
        );
        assert_eq!(
            snapshot(root),
            before,
            "{args:?} changed existing store bytes/mtime"
        );
    }
    let output = run(root, &["shapes", "remove", "s", "--db", "data.db"]);
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("removed"));
    // A consumed option value is not a help request, even if named --help.
    let output = run(root, &["stats", "--db", "--help"]);
    assert!(output.status.success(), "{output:?}");
    assert!(root.join("cwd/--help").exists());
}
#[test]
fn catalogue_covers_actual_top_level_dispatch() {
    let roots: BTreeSet<_> = paths()
        .into_iter()
        .map(|p| p.split_whitespace().next().unwrap().to_owned())
        .collect();
    let mut checked = 0;
    for line in include_str!("../src/main.rs").lines() {
        let Some(line) = line.strip_prefix("        ") else {
            continue;
        };
        if !line.starts_with('"') || !line.contains("=>") {
            continue;
        }
        let head = line.split("=>").next().unwrap();
        // Guard closures contain pipes too; only match patterns name commands.
        let patterns = head.split(" if ").next().unwrap();
        for token in patterns.split('|') {
            let token = token.trim().trim_matches('"');
            if token.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                && !token.starts_with('-')
                && token != "help"
            {
                assert!(
                    roots.contains(token),
                    "dispatch missing from help/admission: {token}"
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 40);
}
#[test]
fn single_dash_operand_is_a_filename_not_an_option() {
    let dir = sandbox();
    let root = dir.path();
    fs::write(root.join("cwd/-data.ttl"), "<urn:s> <urn:p> \"dash\" .").unwrap();
    let output = run(root, &["knot", "-data.ttl", "--db", "scratch.db"]);
    assert!(output.status.success(), "{output:?}");
    let output = run(
        root,
        &[
            "read",
            "SELECT ?v WHERE { <urn:s> <urn:p> ?v }",
            "--db",
            "scratch.db",
        ],
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("dash"),
        "{output:?}"
    );
    // Unknown options are still refused, before any store is touched.
    let before = snapshot(root);
    let output = run(
        root,
        &["knot", "--bogus", "-data.ttl", "--db", "scratch.db"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(snapshot(root), before);
}
#[test]
fn explain_takes_exactly_three_operands() {
    let dir = sandbox();
    let root = dir.path();
    fs::write(root.join("cwd/data.ttl"), "<urn:s> <urn:p> \"v\" .").unwrap();
    assert!(
        run(root, &["knot", "data.ttl", "--db", "data.db"])
            .status
            .success()
    );
    let before = snapshot(root);
    let output = run(
        root,
        &["explain", "urn:s", "urn:p", "v", "extra", "--db", "data.db"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("help"));
    assert_eq!(
        snapshot(root),
        before,
        "an extra operand must refuse store-free"
    );
    // Three operands pass admission and reach the handler, which needs `owl`.
    let output = run(root, &["explain", "urn:s", "urn:p", "v", "--db", "data.db"]);
    if cfg!(feature = "owl") {
        assert!(output.status.success(), "{output:?}");
    } else {
        assert_ne!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("'owl' feature"));
    }
}
#[test]
fn render_options_reach_the_render_handler() {
    // Admission fronts `render` (#559): every handler flag passes syntax and the
    // handler's own --db/--server conflict refusal answers, before any store.
    let dir = sandbox();
    let root = dir.path();
    let before = snapshot(root);
    let output = run(
        root,
        &[
            "render",
            "urn:spec",
            "--dest",
            "out",
            "--graph",
            "urn:g",
            "--valid-at",
            "2026-01-01T00:00:00Z",
            "--dry-run",
            "--db",
            "scratch.db",
            "--server",
            "http://127.0.0.1:9",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("choose --db or --server"), "{stderr}");
    let output = run(
        root,
        &[
            "render",
            "--query",
            "SELECT * {}",
            "--template",
            "t",
            "--layout",
            "single",
            "--path",
            "p",
            "--dest",
            "out",
            "--db",
            "a",
            "--server",
            "b",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(snapshot(root), before);
}

#[test]
fn help_describes_options_in_their_command_context() {
    let dir = sandbox();
    let before = snapshot(dir.path());
    for (args, expected) in [
        (
            vec!["search", "--help"],
            "--limit <VALUE>: Maximum number of results",
        ),
        (
            vec!["db", "respace", "--help"],
            "--into <VALUE>: New integer namespace space number",
        ),
        (
            vec!["audit", "--help"],
            "--from <VALUE>: Base Git revision for the audit",
        ),
        (
            vec!["project", "--help"],
            "--from <VALUE>: Start entity IRI for shortest-path projection",
        ),
    ] {
        let output = run(dir.path(), &args);
        assert!(output.status.success(), "{output:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(help.contains(expected), "{args:?}: {help}");
    }
    assert_eq!(snapshot(dir.path()), before);
}

#[test]
fn fluent_help_states_http_scope_in_every_help_form() {
    let dir = sandbox();
    let root = dir.path();
    let before = snapshot(root);
    for path in ["fluent", "fluent append", "fluent current"] {
        let words: Vec<_> = path.split_whitespace().collect();
        let forms = [
            [words.as_slice(), &["-h"]].concat(),
            [words.as_slice(), &["--help"]].concat(),
            [&["help"], words.as_slice()].concat(),
        ];
        for args in forms {
            let output = run(root, &args);
            assert!(output.status.success(), "{args:?}: {output:?}");
            assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
            let help = String::from_utf8(output.stdout).unwrap();
            assert!(
                help.contains("HTTP only: --server <URL>"),
                "{args:?}: {help}"
            );
            assert!(help.contains("--db is refused"), "{args:?}: {help}");
            assert!(
                help.contains("Requires the remote feature"),
                "{args:?}: {help}"
            );
            assert!(!help.contains("Local store"), "{args:?}: {help}");
            assert!(!help.contains(".bobbin/quipu/quipu.db"), "{args:?}: {help}");
            assert!(!help.contains("no --remote flag"), "{args:?}: {help}");
            assert_eq!(snapshot(root), before, "{args:?} changed files");
        }
    }
    let output = run(root, &["--help"]);
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains(".bobbin/quipu/quipu.db"), "{help}");
    assert!(help.contains("fluent is the exception"), "{help}");
}
