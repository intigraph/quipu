//! Real enrolled entry-point controls over the private TLS witness fixture.
use super::*;
use crate::config::IngestPilotConfig;
use crate::ownership_handoff_model::witness::s3_emulator::Emulator;
use crate::ownership_handoff_model::witness::s3_tls_bridge::TlsBridge;
use std::os::unix::fs::PermissionsExt;

#[path = "set_move_tests.rs"]
mod one_operation;
#[path = "../../tests/support/set_witness.rs"]
pub(super) mod witness;

#[test]
fn authenticated_cutover_keeps_dry_run_read_only_and_requires_fresh_routed_restart() {
    exercise(Lab::new(), Stop::Restart);
}

#[test]
fn three_member_witnessed_round_trip_and_retirement_recovery() {
    exercise(Lab::new(), Stop::Reverse);
}

#[derive(Clone, Copy)]
enum Stop {
    Restart,
    Reverse,
    Retire,
}

fn exercise(lab: Lab, stop: Stop) {
    let Lab {
        dir,
        legacy,
        owner,
        catalog,
        ..
    } = lab;
    drop((legacy, owner));
    let le = Emulator::start();
    let oe = Emulator::start();
    let lt = TlsBridge::start(&le.endpoint);
    let ot = TlsBridge::start(&oe.endpoint);
    let lc = witness::config(dir.path(), "legacy", &lt, GRAPHS[0], "test-policy");
    let oc = witness::config(dir.path(), "owner", &ot, GRAPHS[0], "test-policy");
    let lp = dir.path().join("legacy.db");
    let op = dir.path().join("owner.db");
    for (db, name, cfg) in [(&lp, "legacy", &lc), (&op, "owner", &oc)] {
        crate::store::enroll_pilot_owner(
            cfg,
            &crate::store::PilotEnroll {
                db,
                journal: &dir.path().join(format!("{name}.journal")),
                unit: "full-store",
                principal: "urn:test:operator",
                execute: true,
            },
        )
        .unwrap();
    }
    let li = dir.path().join("legacy.inventory");
    let oi = dir.path().join("owner.inventory");
    let lf = CutoverFile {
        db: &lp,
        inventory: &li,
        witness: &lc,
    };
    let of = CutoverFile {
        db: &op,
        inventory: &oi,
        witness: &oc,
    };
    let jp = dir.path().join("coordinator.json");
    let plan = dir.path().join("plan.json");
    std::fs::write(&plan, &catalog).unwrap();
    std::fs::set_permissions(&plan, std::fs::Permissions::from_mode(0o600)).unwrap();
    if jp.exists() {
        std::fs::remove_file(&jp).unwrap();
    }
    let members = GRAPHS.map(String::from);
    let admission = crate::store::set_lifecycle::admit(
        &lc,
        &oc,
        &crate::store::set_lifecycle::Admit {
            legacy: &lp,
            owner: &op,
            legacy_inventory: &li,
            owner_inventory: &oi,
            catalog: &plan,
            journal: &jp,
            graph: GRAPHS[0],
            members: &members,
            execute: true,
        },
    )
    .unwrap();
    assert_eq!(admission["catalog_published"], false);
    let cp = dir.path().join("published.json");
    let mut request = Cutover {
        catalog: &catalog,
        journal: &jp,
        publish_catalog: &cp,
        execute: false,
    };
    let bytes = [&lp, &op, &jp].map(|p| std::fs::read(p).unwrap());
    assert!(!cutover_pilot_set(&lf, &of, &request).unwrap().published);
    assert_eq!(bytes, [&lp, &op, &jp].map(|p| std::fs::read(p).unwrap()));
    request.execute = true;
    assert!(cutover_pilot_set(&lf, &of, &request).unwrap().published);
    assert!(
        Store::open(lp.to_str().unwrap()).is_err(),
        "ordinary startup remains fenced"
    );
    assert!(Store::open(op.to_str().unwrap()).is_err());
    let bytes = [&lp, &op, &jp, &cp].map(|p| std::fs::read(p).unwrap());
    assert!(cutover_pilot_set(&lf, &of, &request).unwrap().published);
    assert_eq!(
        bytes,
        [&lp, &op, &jp, &cp].map(|p| std::fs::read(p).unwrap())
    );
    // An unproven inventory cannot be replaced with ordinary writable startup.
    let inventory = std::fs::read(&oi).unwrap();
    std::fs::write(&oi, b"invalid inventory").unwrap();
    assert!(cutover_pilot_set(&lf, &of, &request).is_err());
    assert_eq!(
        bytes,
        [&lp, &op, &jp, &cp].map(|p| std::fs::read(p).unwrap())
    );
    std::fs::write(&oi, inventory).unwrap();
    let digests = |path: &Path| {
        let store = Store::open_read_only(path.to_str().unwrap()).unwrap();
        GRAPHS.map(|g| store.member_current_digest(g).unwrap())
    };
    let initial = digests(&lp);
    assert_eq!(digests(&op), initial);
    restart_enrolled_legacy(&lp, &lc, &oc, stop);
    if matches!(stop, Stop::Restart) {
        return;
    }
    let routed_state = digests(&op);
    let assert_routed_write = |path: &Path| {
        let store = Store::open_read_only(path.to_str().unwrap()).unwrap();
        let rows = store.export_routed_graph(GRAPHS[1]).unwrap();
        assert_eq!(
            rows.iter()
                .filter(
                    |r| matches!(&r.fact.object, Err(Value::Str(v)) if v == "written while routed")
                )
                .count(),
            1
        );
    };
    assert_routed_write(&op);
    if matches!(stop, Stop::Reverse) {
        assert_ne!(initial[1], routed_state[1]);
        assert_eq!(digests(&lp), initial);
    }
    use crate::graph_catalog::GraphSetCatalog;
    use crate::store::{PilotRetire, SetRetirement, set_reverse};
    let mut doc: serde_json::Value = serde_json::from_slice(&catalog).unwrap();
    doc["revision"] = json!(4);
    doc["sets"] = json!([]);
    doc["legacy"]["graphs"] = json!([
        crate::schema::ROOT_GRAPH_IRI,
        OTHER,
        GRAPHS[0],
        GRAPHS[1],
        GRAPHS[2]
    ]);
    let next = serde_json::to_vec(&doc).unwrap();
    let routed = GraphSetCatalog::from_json(&catalog).unwrap();
    let successor = GraphSetCatalog::from_json(&next).unwrap();
    let authority = dir.path().join("owner.journal");
    let run_retire = |config: &IngestPilotConfig, execute| {
        retire_reversed_set(
            config,
            &PilotRetire {
                journal: &authority,
                legacy_db: &lp,
                owner_db: &op,
                current: routed.physical(),
                next: successor.physical(),
                root_principal: "urn:test:root",
                operator: "urn:test:operator",
                execute,
            },
            SetRetirement {
                current: &catalog,
                next: &next,
            },
            &jp,
            &cp,
        )
    };
    let retire = |execute| run_retire(&oc, execute);
    let status = || coordinator_status(&op, &catalog, &jp).unwrap();
    assert_eq!(status()["members"][0]["last"]["step"], "Published");
    assert!(retire(true).is_err());
    let reverse = set_reverse::Request {
        graph_set: &catalog,
        next_catalog: &next,
        graph: GRAPHS[0],
        journal: &jp,
        catalog: &cp,
        execute: true,
    };
    let result = set_reverse::reverse_pilot_set(&oc, Some(&lc), &lp, &op, &reverse).unwrap();
    assert!(result.catalog_published);
    assert_eq!(result.members.len(), 3);
    assert_eq!(std::fs::read(&cp).unwrap(), next);
    std::fs::write(&cp, &catalog).unwrap();
    assert!(
        retire(true)
            .unwrap_err()
            .to_string()
            .contains("reverse successor is not published")
    );
    assert!(status()["next_command"].is_null());
    assert_eq!(status()["resume_if_live"]["plan"], "set-reverse");
    assert_eq!(status()["resume_if_live"]["successor"], "set-retire");
    let resumed = set_reverse::reverse_pilot_set(&oc, Some(&lc), &lp, &op, &reverse).unwrap();
    assert!(resumed.catalog_published);
    assert_eq!(std::fs::read(&cp).unwrap(), next);
    assert_eq!(digests(&lp), routed_state);
    assert_routed_write(&lp);
    for graph in GRAPHS {
        assert_eq!(successor.member_is_routed(graph), Some(false));
    }
    if matches!(stop, Stop::Reverse) {
        let legacy = Store::open_read_only(lp.to_str().unwrap()).unwrap();
        let copy = Lab::prepared(false, Some(&legacy));
        assert_ne!(copy.legacy.store_id().unwrap(), legacy.store_id().unwrap());
        exercise(copy, Stop::Retire);
        return;
    }
    let reversed = std::fs::read(&jp).unwrap();
    let original_authority = std::fs::read(&authority).unwrap();
    // Lifted SQLite proofs alone do not substitute for publication history.
    let text = std::str::from_utf8(&reversed).unwrap();
    let mut lines: Vec<_> = text.split_inclusive('\n').collect();
    let missing = lines
        .iter()
        .position(|line| line.contains("Published"))
        .unwrap();
    lines.remove(missing);
    std::fs::write(&jp, lines.concat()).unwrap();
    assert!(retire(true).is_err());
    std::fs::write(&jp, &reversed).unwrap();
    assert!(run_retire(&lc, true).is_err(), "unrelated witness");
    assert_eq!(std::fs::read(&jp).unwrap(), reversed);
    assert_eq!(std::fs::read(&authority).unwrap(), original_authority);

    assert_eq!(retire(false).unwrap()["mode"], "dry-run");
    assert_eq!(std::fs::read(&jp).unwrap(), reversed);
    let receipt = retire(true).unwrap();
    assert_eq!(receipt["receipt"]["journal_state"], "RETIRED");
    let complete = std::fs::read(&jp).unwrap();
    for n in 0..=3 {
        // Simulate loss of acknowledgement after witness completion and
        // after each durable coordinator append.
        let len = reversed.len()
            + complete[reversed.len()..]
                .split_inclusive(|b| *b == b'\n')
                .take(n)
                .map(<[u8]>::len)
                .sum::<usize>();
        std::fs::write(&jp, &complete[..len]).unwrap();
        if n == 1 || n == 2 {
            assert_eq!(status()["next_command"], "set-retire");
        }
        assert_eq!(retire(true).unwrap(), receipt);
        let final_status = status();
        let members = final_status["members"].as_array().unwrap();
        assert_eq!(members.len(), 3);
        assert!(members.iter().all(|m| m["last"]["step"] == "Retired"));
    }
}

fn restart_enrolled_legacy(
    lp: &Path,
    legacy: &IngestPilotConfig,
    owner: &IngestPilotConfig,
    stop: Stop,
) {
    let path = lp.to_str().unwrap();
    let mut config = crate::QuipuConfig {
        graph_sets: Some(crate::config::GraphSetsConfig {
            enabled: true,
            catalog_file: owner.catalog_file.clone(),
            root: owner.root.clone(),
            installed_policy: owner.installed_policy.clone(),
            memory_mib: 1024,
            inventory: owner.inventory.clone(),
            legacy_witness_config: None,
            profile: owner.profile.clone(),
            endpoint: owner.endpoint.clone(),
            bucket: owner.bucket.clone(),
            region: owner.region.clone(),
            timeout_secs: owner.timeout_secs,
            witness_ca_file: owner.witness_ca_file.clone(),
            credentials_file: owner.credentials_file.clone(),
            prefixes: [(GRAPHS[0].to_owned(), owner.prefix.clone())].into(),
            reads: None,
            central_reads: false,
            episodes: false,
        }),
        ..Default::default()
    };
    let refusal = |config: &crate::QuipuConfig| {
        config
            .open_server_writer(path)
            .err()
            .expect("unauthenticated restart")
            .to_string()
    };
    assert!(refusal(&config).contains("enrolled startup requires"));
    config.graph_sets.as_mut().unwrap().legacy_witness_config =
        Some(legacy.root.join("legacy.toml"));
    let (mut writer, catalog) = config.open_server_writer(path).unwrap();
    let router = config
        .graph_sets
        .as_ref()
        .unwrap()
        .admit_enrolled(std::sync::Arc::new(catalog.unwrap()), &writer, None, |_| {
            Ok(())
        })
        .unwrap();
    for graph in GRAPHS {
        let target = router.owner(graph).unwrap();
        assert!(std::ptr::eq(target, router.owner(GRAPHS[0]).unwrap()));
    }
    assert!(router.owner(OTHER).is_none());
    if matches!(stop, Stop::Reverse) {
        router
            .owner(GRAPHS[1])
            .unwrap()
            .update(&[GRAPHS[1].to_owned()].into(), |store| {
                write(store, GRAPHS[1], Value::Str("written while routed".into()));
                Ok(())
            })
            .unwrap();
    }
    if !matches!(stop, Stop::Restart) {
        router.recheck(&writer).unwrap();
        return;
    }
    writer
        .with_legacy_update(&Default::default(), |store| -> crate::Result<()> {
            write(store, OTHER, Value::Str("restarted".into()));
            Ok(())
        })
        .unwrap();
    router.recheck(&writer).unwrap();
    drop((router, writer));
    // A successful receipt cannot authorize a restart against another lineage.
    let witness = legacy.root.join("legacy.toml");
    let text = std::fs::read_to_string(&witness).unwrap();
    std::fs::write(&witness, text.replace(&legacy.endpoint, &owner.endpoint)).unwrap();
    let error = refusal(&config);
    assert!(error.contains("witness"), "{error}");
    std::fs::write(&witness, text).unwrap();
    std::fs::remove_file(&legacy.credentials_file).unwrap();
    let error = refusal(&config);
    assert!(error.contains("cannot be opened"), "{error}");
}
