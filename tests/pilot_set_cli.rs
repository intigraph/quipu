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
    fixture_with(|_, _| ())
}

/// `setup` sees the filled legacy file before any identity is pinned.
fn fixture_with(setup: impl FnOnce(&Lab, &Store)) -> Lab {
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
    setup(&lab, &legacy);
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
    // This source has no substring index: none is built, and the receipt says so.
    for receipt in [&dry, &prepared] {
        let index = &receipt["substring_index"];
        assert_eq!(index["source_complete"], false);
        assert_eq!(index["owner_complete"], false);
        let note = index["note"].as_str().unwrap();
        assert!(note.contains("the owner file gets none"), "{note}");
    }
    let state = l.ok(&[
        "set-status",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
    ]);
    assert_eq!(state["journal"], prepared["journal"]);
    assert_eq!(state["before"], state["after"]);
    assert_eq!(state["substring_index"]["owner_complete"], false);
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
    for phase in [
        "set-admit",
        "set-cutover",
        "set-move",
        "set-reverse",
        "set-retire",
    ] {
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

#[path = "../src/server/owner_pilot_s3_fixture.rs"]
mod s3;
#[path = "support/pilot_set_stop.rs"]
mod stop;
#[path = "../src/ownership_handoff_model/witness/s3_tls_bridge.rs"]
mod tls;
#[path = "support/set_witness.rs"]
mod witness;
use quipu::config::IngestPilotConfig;
use tls::TlsBridge;

#[test]
fn resume_reverse_publishes_only_the_missing_successor() {
    use quipu::store::{PilotEnroll, enroll_pilot_owner};
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::os::unix::fs::MetadataExt;

    let l = fixture();
    let legacy = l.s("legacy.db");
    let owner = l.s("owner.db");
    let plan = l.s("plan.json");
    let live = l.s("published.json");
    let journal = l.s("coordinator.json");
    let next = l.s("next.json");
    let current = fs::read(&plan).unwrap();
    let mut successor: serde_json::Value = serde_json::from_slice(&current).unwrap();
    successor["revision"] = json!(2);
    successor["sets"] = json!([]);
    successor["legacy"]["graphs"] = json!([
        quipu::schema::ROOT_GRAPH_IRI,
        GRAPHS[0],
        GRAPHS[1],
        GRAPHS[2]
    ]);
    let successor = serde_json::to_vec(&successor).unwrap();
    fs::write(&next, &successor).unwrap();
    fs::set_permissions(&next, fs::Permissions::from_mode(0o600)).unwrap();
    l.ok(&[
        "set-prepare",
        "--db",
        &legacy,
        "--owner-file",
        &owner,
        "--graph-set",
        &plan,
        "--graph",
        GRAPHS[0],
        "--execute",
    ]);
    let enroll = |name: &str| {
        let emulator = s3::Emulator::start();
        let tls = TlsBridge::start(&emulator.endpoint);
        let config = witness::config(l.dir.path(), name, &tls, GRAPHS[0], "fixture");
        enroll_pilot_owner(
            &config,
            &PilotEnroll {
                db: &l.path(&format!("{name}.db")),
                journal: &l.path(&format!("{name}.journal")),
                unit: "full-store",
                principal: "urn:test:operator",
                execute: true,
            },
        )
        .unwrap();
        (emulator, tls)
    };
    let _legacy = enroll("legacy");
    let _owner = enroll("owner");
    let lc = l.s("legacy.toml");
    let oc = l.s("owner.toml");
    let common = [
        "--db",
        &legacy,
        "--owner-file",
        &owner,
        "--graph-set",
        &plan,
        "--legacy-witness-config",
        &lc,
        "--execute",
    ];
    let run = |args: &[&str]| l.ok(&[args, &common].concat());
    let members = l.s("members.json");
    fs::write(&members, serde_json::to_vec(&GRAPHS).unwrap()).unwrap();
    let li = l.s("legacy.inventory");
    let oi = l.s("owner.inventory");
    let forward = [
        "--journal",
        &journal,
        "--owner-witness-config",
        &oc,
        "--legacy-inventory",
        &li,
        "--owner-inventory",
        &oi,
    ];
    run(&[
        &["set-admit", "--graph", GRAPHS[0], "--members", &members][..],
        &forward,
    ]
    .concat());
    // The one-stop operation finishes the admitted set; the separate command
    // then finds nothing left to do.
    let whole = [
        "set-move",
        "--publish-catalog",
        &live,
        "--graph",
        GRAPHS[0],
        "--members",
        &members,
    ];
    let moved = run(&[&whole[..], &forward].concat());
    assert_eq!(moved["move"]["cutover"]["published"], true);
    assert_eq!(moved["move"]["legacy_full_reads"], 1);
    assert_eq!(moved["move"]["owner_full_reads"], 1);
    let journaled = fs::read(&journal).unwrap();
    run(&[&["set-cutover", "--publish-catalog", &live][..], &forward].concat());
    assert_eq!(fs::read(&journal).unwrap(), journaled);
    let reverse = [
        "set-reverse",
        "--set-journal",
        &journal,
        "--witness-config",
        &oc,
        "--graph",
        GRAPHS[0],
        "--catalog",
        &live,
        "--next-catalog",
        &next,
    ];
    let first = run(&reverse);
    assert_eq!(fs::read(&live).unwrap(), successor);
    // Restore the durable state just before the final atomic catalog rename.
    fs::write(&live, current).unwrap();
    let status = l.ok(&[
        "set-status",
        "--owner-file",
        &owner,
        "--graph-set",
        &plan,
        "--set-journal",
        &journal,
    ]);
    assert!(
        status["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["last"]["step"] == "Reversed")
    );
    assert_eq!(status["next_command"], json!(null));
    assert_eq!(status["resume_if_live"]["plan"], "set-reverse");
    let identities = || {
        let mut files = json!({});
        for (key, path) in [
            ("legacy", &legacy),
            ("owner", &owner),
            ("catalog", &live),
            ("set_journal", &journal),
        ] {
            let m = fs::metadata(path).unwrap();
            files[key] = json!({"path":path,"exists":true,"device":m.dev(),"inode":m.ino(),"len":m.len(),
                "mode":format!("{:o}",m.mode() & 0o7777),
                "sha256":hex::encode(Sha256::digest(fs::read(path).unwrap())),"wal_sha256":null});
        }
        files
    };
    let before = identities();
    let receipt = run(&[&["set-recover", "--resume"][..], &reverse].concat());
    assert_eq!(receipt["verb"], "set-reverse");
    assert_eq!(receipt["mode"], "execute");
    assert_eq!(receipt["reverse"]["catalog_published"], true);
    assert_eq!(receipt["reverse"]["catalog_revision"], 2);
    assert_eq!(receipt["reverse"]["members"].as_array().unwrap().len(), 3);
    assert_eq!(receipt["reverse"], first["reverse"]);
    assert_eq!(receipt["before"], before);
    assert_eq!(receipt["after"], identities());
    for key in ["legacy", "owner", "set_journal"] {
        assert_eq!(receipt["after"][key], before[key]);
    }
    assert_eq!(fs::read(&live).unwrap(), successor);
}

#[test]
fn interrupted_import_does_not_report_a_complete_owner_index() {
    let l = fixture_with(
        |_, legacy| {
            while !legacy.backfill_substring_batch(100).unwrap().complete {}
        },
    );
    let owner = l.s("owner.db");
    let catalog = l.s("plan.json");
    {
        let legacy = Store::open_read_only(&l.s("legacy.db")).unwrap();
        let mut candidate = Store::open(&owner).unwrap();
        let bytes = std::fs::read(&catalog).unwrap();
        let plan = candidate
            .plan_graph_set_prepare(&legacy, &bytes, GRAPHS[0])
            .unwrap();
        candidate.begin_graph_set_prepare(&plan).unwrap();
        // The index covers the empty file, before any member was imported.
        assert!(candidate.substring_index_ready().unwrap());
    }
    let status = || l.ok(&["set-status", "--owner-file", &owner]);
    let mut recover = vec![
        "set-recover",
        "--owner-file",
        &owner,
        "--graph-set",
        &catalog,
    ];
    for receipt in [status(), l.ok(&recover)] {
        assert_eq!(receipt["journal"]["phase"], "intent");
        let index = &receipt["substring_index"];
        assert_eq!(index["owner_complete"], false);
        assert!(index["note"].as_str().unwrap().contains("import"));
    }
    recover.push("--execute");
    for receipt in [l.ok(&recover), status()] {
        assert_eq!(receipt["journal"]["phase"], "awaiting-admission");
        assert_eq!(receipt["substring_index"]["owner_complete"], true);
    }
}
