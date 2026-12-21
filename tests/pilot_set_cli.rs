//! Offline set preparation through the real witness-feature CLI.
#![cfg(all(unix, feature = "shacl", feature = "ownership-witness-s3"))]
#[path = "support/pilot_lab.rs"]
mod lab;
use lab::{Lab, hash};
use quipu::Store;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

const GRAPHS: [&str; 3] = ["urn:set:project", "urn:set:ephemeral", "urn:set:provenance"];

fn fixture() -> Lab {
    let lab = Lab::new();
    let mut legacy = Store::open(&lab.s("legacy.db")).unwrap();
    for graph in GRAPHS {
        legacy
            .graph_create_recorded(graph, lab::TS, Some("fixture"))
            .unwrap();
        quipu::tool_knot(
            &mut legacy,
            &json!({"graph":graph,"turtle":lab::CODE,
            "replace_snapshot":true,"snapshot":"fixture","source":"fixture"}),
        )
        .unwrap();
    }
    drop(legacy);
    Store::adopt(&lab.s("legacy.db")).unwrap();
    Store::adopt(&lab.s("owner.db")).unwrap();
    let legacy = Store::open_read_only(&lab.s("legacy.db")).unwrap();
    let owner = Store::open_read_only(&lab.s("owner.db")).unwrap();
    let route = |s: &Store, graph: &str, file: &str| {
        json!({"graph":graph,"file_id":file,
        "store_id":s.store_id().unwrap(),"log_epoch":s.log_epoch().unwrap(),
        "generation":1,"policy":"fixture"})
    };
    let cat = json!({"version":1,"revision":1,"legacy_store_id":legacy.store_id().unwrap(),
        "max_graphs":8,"budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,
            "max_queued":1,"max_connections":4},
        "sets":[{"owner":route(&owner,GRAPHS[0],"owner"),"graphs":GRAPHS}],
        "legacy":{"participant":route(&legacy,quipu::schema::ROOT_GRAPH_IRI,"legacy"),
            "graphs":[quipu::schema::ROOT_GRAPH_IRI]}});
    std::fs::write(
        lab.path("plan.json"),
        serde_json::to_vec_pretty(&cat).unwrap(),
    )
    .unwrap();
    std::fs::set_permissions(
        lab.path("plan.json"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    lab
}

#[test]
fn dry_run_preparation_status_recovery_and_abort_preserve_legacy_authority() {
    let l = fixture();
    let (legacy, owner, catalog) = (l.s("legacy.db"), l.s("owner.db"), l.s("plan.json"));
    let args = [
        "set-prepare",
        "--db",
        &legacy,
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
        "--graph",
        GRAPHS[0],
    ];
    let source_before = hash(&l.path("legacy.db"));
    let owner_before = hash(&l.path("owner.db"));
    let dry = l.ok(&args);
    assert_eq!(dry["mode"], "dry-run");
    assert_eq!(dry["journal"]["phase"], "intent");
    assert_eq!(dry["journal"]["members"].as_array().unwrap().len(), 3);
    assert_eq!(hash(&l.path("owner.db")), owner_before);
    assert_eq!(dry["before"], dry["after"]);
    let mut execute = args.to_vec();
    execute.push("--execute");
    let prepared = l.ok(&execute);
    assert_eq!(prepared["journal"]["phase"], "awaiting-admission");
    assert_eq!(prepared["legacy_authoritative"], true);
    assert!(
        prepared["next_command"].is_null(),
        "offline P1 must not invent a P2 admission"
    );
    assert_eq!(prepared["before"]["legacy"], prepared["after"]["legacy"]);
    let state = l.ok(&[
        "set-status",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
    ]);
    assert_eq!(state["journal"], prepared["journal"]);
    assert_eq!(state["before"], state["after"]);
    let recovered = l.ok(&[
        "set-recover",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
        "--execute",
    ]);
    assert_eq!(recovered["journal"], prepared["journal"]);
    let dry_abort = l.ok(&[
        "set-recover",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
        "--abort",
    ]);
    assert_eq!(dry_abort["journal"]["phase"], "awaiting-admission");
    assert_eq!(dry_abort["before"], dry_abort["after"]);
    let abandoned = l.ok(&[
        "set-recover",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
        "--abort",
        "--execute",
    ]);
    assert_eq!(abandoned["journal"]["phase"], "abandoned");
    assert!(l.path("owner.db").exists());
    assert_eq!(source_before, hash(&l.path("legacy.db")));
    let source = Store::open_read_only(&legacy).unwrap();
    assert!(source.routed_graphs_fenced().unwrap().is_empty());
}

#[test]
fn exact_flags_and_protected_catalog_refuse_before_import() {
    let l = fixture();
    let (legacy, owner, catalog) = (l.s("legacy.db"), l.s("owner.db"), l.s("plan.json"));
    l.refuses(
        "owner.db",
        &[
            "set-prepare",
            "--db",
            &legacy,
            "--owner-file",
            &owner,
            "--graph-set",
            &catalog,
            "--graph",
            GRAPHS[0],
            "--token",
            "do-not-echo",
        ],
        "secrets are never accepted",
    );
    l.refuses(
        "owner.db",
        &["set-status", "--owner-file", &owner, "--execute"],
        "unknown argument",
    );
    std::fs::set_permissions(l.path("plan.json"), std::fs::Permissions::from_mode(0o666)).unwrap();
    l.refuses(
        "owner.db",
        &[
            "set-prepare",
            "--db",
            &legacy,
            "--owner-file",
            &owner,
            "--graph-set",
            &catalog,
            "--graph",
            GRAPHS[0],
            "--execute",
        ],
        "protected regular file",
    );
}

#[test]
fn coordinator_uses_explicit_phase_and_preserves_each_verbs_flag_checks() {
    let l = fixture();
    for phase in ["set-admit", "set-cutover", "set-reverse", "set-retire"] {
        l.refuses(
            "owner.db",
            &["set-recover", "--resume", phase, "--execute"],
            "is required",
        );
    }
    l.refuses(
        "owner.db",
        &["set-retire", "--execute"],
        "--witness-config is required",
    );
    l.refuses(
        "owner.db",
        &["set-retire", "--legacy-db", "legacy.db"],
        "--journal is required",
    );
    l.refuses(
        "owner.db",
        &[
            "set-retire",
            "--legacy-db",
            "legacy.db",
            "--set-journal",
            "j",
        ],
        "unknown argument `--set-journal`",
    );
    l.refuses(
        "owner.db",
        &["set-recover", "--resume", "retire"],
        "expected set-admit",
    );
    l.refuses(
        "owner.db",
        &[
            "set-status",
            "--set-journal",
            "missing",
            "--owner-file",
            &l.s("owner.db"),
        ],
        "--graph-set is required",
    );
}
