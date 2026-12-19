//! `quipu import promote` admits the move options its handler reads: the
//! parser no longer refuses `--into`, `--retire-from` or `--dry-run`, the
//! library's combination refusals reach the operator, a dry run writes
//! nothing, and promotion without `--into` still lands in ROOT.

#![cfg(feature = "shacl")]

use std::path::Path;
use std::process::{Command, Output};

const BOARD: &str = "urn:test:board";
const INBOX: &str = "urn:test:inbox";

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_quipu"))
        .current_dir(root)
        .env("HOME", root)
        .args(args)
        .output()
        .unwrap()
}

fn ok(output: &Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn refused(output: &Output, needle: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "accepted: {stderr}");
    assert!(output.stdout.is_empty(), "printed a result on refusal");
    assert!(stderr.contains(needle), "{needle:?} not in: {stderr}");
}

/// Stages one share holding `<urn:item>` in a fresh database whose BOARD
/// graph already holds the same subject. Returns (database, share id).
fn staged(root: &Path) -> (String, String) {
    let mut source = quipu::Store::open_in_memory().unwrap();
    quipu::ingest_rdf(
        &mut source,
        &b"<urn:item> <urn:p> \"moved\" ."[..],
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-12-18",
        None,
        None,
    )
    .unwrap();
    let dir = root.join("share");
    quipu::share::share(
        &source,
        dir.to_str().unwrap(),
        &quipu::share::ShareOptions {
            no_shapes: true,
            destination: quipu::share::ShareDestination::Internal,
            ..Default::default()
        },
    )
    .unwrap();
    let db = root.join("receiver.db").to_str().unwrap().to_string();
    let mut receiver = quipu::Store::open(&db).unwrap();
    let board = receiver.graph_create(BOARD).unwrap();
    quipu::rdf::ingest_rdf_to_graph(
        &mut receiver,
        &b"<urn:item> <urn:p> \"old\" .\n<urn:other> <urn:p> \"stays\" ."[..],
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-12-18",
        None,
        Some("board"),
        board,
    )
    .unwrap();
    drop(receiver);
    let imported = ok(&run(root, &["import", dir.to_str().unwrap(), "--db", &db]));
    assert_eq!(imported["outcome"], "staged", "{imported}");
    (db, imported["share_id"].as_str().unwrap().to_string())
}

fn ask(db: &str, pattern: &str) -> bool {
    let store = quipu::Store::open(db).unwrap();
    matches!(
        quipu::sparql::query(&store, &format!("ASK {{ {pattern} }}")).unwrap(),
        quipu::sparql::QueryResult::Ask(true)
    )
}

/// What a write would change: ROOT, both named graphs, and the review state.
fn snapshot(db: &str) -> [bool; 5] {
    [
        ask(db, "<urn:item> ?p ?o"),
        ask(db, &format!("GRAPH <{INBOX}> {{ ?s ?p ?o }}")),
        ask(db, &format!("GRAPH <{BOARD}> {{ <urn:item> ?p ?o }}")),
        ask(db, &format!("GRAPH <{BOARD}> {{ <urn:other> ?p ?o }}")),
        quipu::Store::open(db)
            .unwrap()
            .lookup(INBOX)
            .unwrap()
            .is_some(),
    ]
}

#[test]
fn move_options_pass_the_parser_and_a_dry_run_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let (db, share) = staged(root.path());
    let before = snapshot(&db);
    assert_eq!(before, [false, false, true, true, false]);
    let preview = ok(&run(
        root.path(),
        &[
            "import",
            "promote",
            &share,
            "--into",
            INBOX,
            "--retire-from",
            BOARD,
            "--dry-run",
            "--db",
            &db,
        ],
    ));
    assert_eq!(preview["outcome"], "dry_run", "{preview}");
    assert_eq!(preview["target_graph"], INBOX);
    assert_eq!(preview["retired"], 1, "{preview}");
    assert_eq!(preview["tx_id"], 0);
    assert_eq!(snapshot(&db), before, "a dry run wrote");
    // The review stays open: the real move still runs, and does what the
    // preview reported.
    let moved = ok(&run(
        root.path(),
        &[
            "import",
            "promote",
            &share,
            "--into",
            INBOX,
            "--retire-from",
            BOARD,
            "--db",
            &db,
        ],
    ));
    assert_eq!(moved["target_graph"], INBOX, "{moved}");
    assert_eq!(
        (&moved["retired"], &moved["triples"]),
        (&preview["retired"], &preview["triples"])
    );
    assert_eq!(snapshot(&db), [false, true, false, true, true]);
}

#[test]
fn invalid_combinations_are_refused_by_promotion_without_writing() {
    let root = tempfile::tempdir().unwrap();
    let (db, share) = staged(root.path());
    let before = snapshot(&db);
    let promote = |extra: &[&str]| {
        let mut args = vec!["import", "promote", share.as_str()];
        args.extend_from_slice(extra);
        args.extend_from_slice(&["--db", &db]);
        run(root.path(), &args)
    };
    refused(
        &promote(&["--retire-from", BOARD]),
        "retire_from requires target_graph",
    );
    refused(&promote(&["--dry-run"]), "dry_run requires target_graph");
    refused(
        &promote(&["--into", BOARD, "--retire-from", BOARD]),
        "retire_from must differ from target_graph",
    );
    refused(
        &promote(&["--into", BOARD, "--retire-from", BOARD, "--dry-run"]),
        "retire_from must differ from target_graph",
    );
    // Options the command does not take are still refused by the parser.
    refused(&promote(&["--graph", INBOX]), "--graph");
    refused(&promote(&["--into"]), "for import promote");
    assert_eq!(snapshot(&db), before, "a refusal wrote");
}

#[test]
fn promotion_without_into_still_lands_in_root() {
    let root = tempfile::tempdir().unwrap();
    let (db, share) = staged(root.path());
    let promoted = ok(&run(
        root.path(),
        &["import", "promote", &share, "--db", &db],
    ));
    assert_eq!(promoted["outcome"], "promoted", "{promoted}");
    assert!(promoted.get("target_graph").is_none(), "{promoted}");
    assert_eq!(snapshot(&db), [true, false, true, true, false]);
}
