//! Real enrolled entry-point controls over the private TLS witness fixture.
use super::*;
use crate::config::IngestPilotConfig;
use crate::ownership_handoff_model::witness::s3_emulator::Emulator;
use crate::ownership_handoff_model::witness::s3_tls_bridge::TlsBridge;
use std::os::unix::fs::PermissionsExt;

fn config(dir: &Path, name: &str, tls: &TlsBridge) -> IngestPilotConfig {
    let credentials = dir.join(format!("{name}.credentials"));
    let ca = dir.join(format!("{name}.der"));
    std::fs::write(&credentials,br#"{"access_key_id":"AKIAIOSFODNN7EXAMPLE","secret_access_key":"wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"}"#).unwrap();
    std::fs::write(&ca, &tls.der).unwrap();
    for p in [&credentials, &ca] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let text = format!(
        r#"
enabled = true
graph = "urn:set:a"
root = "{}"
inventory = "{}"
profile = "test-witness"
endpoint = "{}"
bucket = "witness"
region = "us-east-1"
prefix = "lineage/test"
timeout_secs = 1
installed_policy = "test-policy"
credentials_file = "{}"
witness_ca_file = "{}"
catalog_file = "{}"
memory_mib = 64
"#,
        dir.display(),
        dir.join(format!("{name}.inventory")).display(),
        tls.endpoint,
        credentials.display(),
        ca.display(),
        dir.join("published.json").display()
    );
    let path = dir.join(format!("{name}.toml"));
    std::fs::write(&path, &text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    toml::from_str(&text).unwrap()
}

#[test]
fn authenticated_cutover_keeps_dry_run_read_only_and_requires_fresh_routed_restart() {
    let Lab {
        dir,
        legacy,
        owner,
        catalog,
        ..
    } = Lab::new();
    drop((legacy, owner));
    let le = Emulator::start();
    let oe = Emulator::start();
    let lt = TlsBridge::start(&le.endpoint);
    let ot = TlsBridge::start(&oe.endpoint);
    let lc = config(dir.path(), "legacy", &lt);
    let oc = config(dir.path(), "owner", &ot);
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
    std::fs::remove_file(&jp).unwrap();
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
    restart_enrolled_legacy(&lp, &lc, &oc);
}

fn restart_enrolled_legacy(lp: &Path, legacy: &IngestPilotConfig, owner: &IngestPilotConfig) {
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
