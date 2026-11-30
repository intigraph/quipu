//! Reuse the actual enrollment/TLS witness lab for the owner-bound CLI.
use super::{Command, Lab, Store, Value};
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn mini_adapter_uses_enrolled_owner_and_preserves_credentials() {
    let lab = Lab::new(None);
    fs::set_permissions(lab.dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut home = Store::open(lab.path("owner.db").to_str().unwrap()).unwrap();
    home.graph_create("urn:mini-owner-data").unwrap();
    quipu::tool_knot(
        &mut home,
        &json!({"graph":"urn:mini-owner-data",
        "turtle":"<urn:seed> <urn:value> \"base\" .", "timestamp":super::TS}),
    )
    .unwrap();
    drop(home);
    // Enrollment and host/path ownership adoption are separate native gates.
    Store::adopt(lab.path("owner.db").to_str().unwrap()).unwrap();
    lab.ok(&["--execute"]);
    let home = Store::open_cold_read_only(&lab.path("owner.db")).unwrap();
    let id = home.store_id().unwrap();
    let epoch = home.log_epoch().unwrap();
    drop(home);
    let catalog = json!({"version":1,"revision":1,"legacy_store_id":"urn:legacy-home",
        "max_graphs":8,"budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,
            "max_queued":1,"max_connections":8},
        "sets":[{"owner":{"graph":"urn:mini-owner-data","file_id":"owner",
            "store_id":id,"log_epoch":epoch,"generation":1,"policy":"pilot-policy"},
            "graphs":["urn:mini-owner-data"]}],
        "legacy":{"participant":{"graph":quipu::schema::ROOT_GRAPH_IRI,"file_id":"legacy",
            "store_id":"urn:legacy-home","log_epoch":"urn:legacy-epoch","generation":1,"policy":"legacy"},
            "graphs":[quipu::schema::ROOT_GRAPH_IRI]}});
    let pilot: toml::Value =
        toml::from_str(&fs::read_to_string(lab.path("witness.toml")).unwrap()).unwrap();
    let p = &pilot["quipu"]["ingest_pilot"];
    fs::create_dir(lab.path("minis")).unwrap();
    lab.chmod("minis", 0o700);
    let owners = json!({"version":1,"owners":{"local":{"kind":"enrolled",
        "catalog_file":lab.path("mini-catalog.json"),"root":lab.dir.path(),"graph":"urn:mini-owner-data",
        "mini_directory":lab.path("minis"),"installed_policy":"pilot-policy",
        "catalog_revision":1,"owner_generation":1,"policy":{},"actor":"fixture-owner",
        "enrolled":{"enabled":true,"catalog_file":lab.path("mini-catalog.json"),
            "root":lab.dir.path(),"installed_policy":"pilot-policy","memory_mib":512,
            "inventory":lab.path("owner.inventory"),"profile":"pilot","endpoint":p["endpoint"].as_str().unwrap(),
            "bucket":"witness","region":"us-east-1","timeout_secs":2,
            "witness_ca_file":lab.path("witness-ca.der"),"credentials_file":lab.path("credentials.json"),
            "prefixes":{"urn:mini-owner-data":"lineage/abc"},"reads":null}}}});
    for (name, value) in [("mini-catalog.json", catalog), ("mini-owners.json", owners)] {
        fs::write(lab.path(name), value.to_string()).unwrap();
        lab.chmod(name, 0o600);
    }
    let credentials = super::hash(&lab.path("credentials.json"));
    // Establish the fixture against the public native admission oracle before
    // the adapter runs. A broken witness/catalog fixture must fail here.
    let catalog = std::sync::Arc::new(
        quipu::graph_catalog::GraphSetCatalog::load_file(&lab.path("mini-catalog.json")).unwrap(),
    );
    let allocation = catalog.physical().memory_allocation(512, 3, 1).unwrap();
    let enrolled = quipu::store::graph_router::EnrolledPilotConfig {
        root: lab.dir.path().to_owned(),
        inventory: lab.path("owner.inventory"),
        profile: "pilot".into(),
        endpoint: p["endpoint"].as_str().unwrap().into(),
        bucket: "witness".into(),
        region: "us-east-1".into(),
        prefix: "lineage/abc".into(),
        timeout: std::time::Duration::from_secs(2),
        witness_ca_der: Some(fs::read(lab.path("witness-ca.der")).unwrap()),
        installed_policy: "pilot-policy".into(),
        allocation,
    };
    let open_owner = || {
        quipu::store::graph_owner::GraphSetOwner::open_enrolled(
            catalog.clone(),
            "urn:mini-owner-data",
            &enrolled,
            || {
                let c: Value = serde_json::from_str(super::CREDENTIALS).unwrap();
                Ok((
                    c["access_key_id"].as_str().unwrap().into(),
                    c["secret_access_key"].as_str().unwrap().into(),
                ))
            },
            |_| Ok(()),
        )
        .unwrap()
    };
    drop(open_owner());
    let call = |args: &[&str]| -> Value {
        let result = Command::new(env!("CARGO_BIN_EXE_quipu"))
            .arg("mini")
            .args(args)
            .args(["--owner", "local", "--name", "seat"])
            .env("QUIPU_MINI_OWNERS", lab.path("mini-owners.json"))
            .current_dir(lab.dir.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        let stdout = String::from_utf8(result.stdout).unwrap();
        assert_eq!(stdout.lines().count(), 1);
        assert!(
            !stdout.contains("EXAMPLEKEY")
                && !stdout.contains("https://")
                && !stdout.contains(lab.dir.path().to_str().unwrap())
        );
        serde_json::from_str(&stdout).unwrap()
    };
    let descriptor = call(&[
        "register",
        "--writable",
        "urn:mini-owner-data",
        "--timestamp",
        super::TS,
    ]);
    // A no-op merge does not witness a final merged head. Exercise an actual
    // local proposal before asking native retirement for final-merge.
    let owner = open_owner();
    let entry = owner.mini_fork("seat").unwrap().unwrap();
    drop(owner);
    let mut mini = quipu::store::graph_owner::mini_fork::local::MiniQuipu::open(
        &lab.path("minis/seat.db"),
        &entry,
    )
    .unwrap();
    let datum = quipu::store::Datum {
        entity: mini.store().intern("urn:local-item").unwrap(),
        attribute: mini.store().intern("urn:value").unwrap(),
        value: quipu::types::Value::Str("proposal".into()),
        valid_from: super::TS.into(),
        valid_to: None,
        op: quipu::types::Op::Assert,
    };
    mini.transact(
        "urn:mini-owner-data",
        &[datum],
        super::TS,
        Some("fixture-mini-writer"),
    )
    .unwrap();
    drop(mini);
    let status = call(&["status"]);
    assert_eq!(status["descriptor"]["mini"], descriptor["mini"]);
    let merged = call(&["merge", "--timestamp", super::TS]);
    let id = merged["merge_id"].as_str().unwrap();
    let receipt = call(&["receipt", "--merge-id", id]);
    assert_eq!(receipt["receipt"], merged["receipt"]);
    let repeat = call(&["merge", "--timestamp", super::TS]);
    assert_eq!(repeat["outcome"], "ALREADY_APPLIED");
    let retired = call(&[
        "retire",
        "--reason",
        "final-merge",
        "--timestamp",
        super::TS,
    ]);
    assert_eq!(retired["state"]["mini_fenced"], true);
    assert_eq!(super::hash(&lab.path("credentials.json")), credentials);
}
