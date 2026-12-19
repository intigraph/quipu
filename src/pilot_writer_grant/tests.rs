use super::*;
use crate::graph_catalog::{Budget, Route};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};
const GRAPH: &str = "urn:test:pilot-grant";
fn private(path: &Path, text: impl AsRef<[u8]>) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
struct Lab {
    dir: tempfile::TempDir,
    store: Store,
    catalog: Catalog,
    pilot: IngestPilotConfig,
    server: ServerConfig,
    packet: Value,
}
impl Lab {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        let store = Store::open(root.join("owner.db").to_str().unwrap()).unwrap();
        store.graph_create(GRAPH).unwrap();
        let grant = WriteGrant {
            version: 1,
            id: "pilot-knot".into(),
            principal: "urn:test:producer".into(),
            credential_id: "pilot".into(),
            instance: store.writer_graph_instance(GRAPH).unwrap(),
            operations: BTreeSet::from([WriteOperation::Knot]),
            valid_from: 0,
            valid_until: crate::time::epoch_secs() + 3600,
            revision: 1,
            revoked: false,
            mint_scope: None,
            cas_scope: None,
            append_scope: None,
        };
        let catalog = Catalog::new(
            7,
            "legacy",
            vec![Route {
                graph: GRAPH.into(),
                file_id: "owner".into(),
                store_id: store.store_id().unwrap(),
                log_epoch: store.log_epoch().unwrap(),
                generation: 4,
                policy: "fixture-policy".into(),
            }],
            Budget {
                max_owners: 1,
                queued_per_owner: 1,
                readers_per_owner: 1,
                max_queued: 1,
                max_connections: 3,
            },
        )
        .unwrap();
        let pilot = IngestPilotConfig {
            enabled: true,
            graph: GRAPH.into(),
            root: root.clone(),
            inventory: root.join("inventory"),
            profile: "fixture".into(),
            endpoint: "https://witness.example.test".into(),
            bucket: "fixture".into(),
            region: "us-east-1".into(),
            prefix: "fixture".into(),
            timeout_secs: 2,
            witness_ca_file: None,
            installed_policy: "fixture-policy".into(),
            credentials_file: root.join("witness.json"),
            catalog_file: root.join("catalog.json"),
            memory_mib: 64,
            reads: None,
            writer_grant: Some(Config {
                enrollment_file: root.join("packet.json"),
                receipt_file: root.join("receipt.json"),
            }),
        };
        private(&root.join("inventory"), "fixture inventory");
        private(&root.join("witness.json"), "{}");
        let registry = root.join("registry.json");
        private(&registry,json!({"version":1,"credentials":[{"credential_id":"pilot","principal":"urn:test:producer","audience":"quipu","token_sha256":"a".repeat(64)}]}).to_string());
        let server = ServerConfig {
            auth_token: Some("synthetic-operator".into()),
            scoped_writer_credentials_file: Some(registry.to_str().unwrap().into()),
            ..Default::default()
        };
        let packet = json!({"version":1,"catalog_revision":7,"owner_generation":4,"policy":"fixture-policy","grant":grant});
        let lab = Self {
            dir,
            store,
            catalog,
            pilot,
            server,
            packet,
        };
        lab.write();
        lab
    }
    fn write(&self) {
        private(
            &self.pilot.writer_grant.as_ref().unwrap().enrollment_file,
            self.packet.to_string(),
        );
    }
    fn initialize(&self) -> Result<Option<Receipt>> {
        initialize(&self.store, &self.catalog, &self.pilot, &self.server)
    }
    fn rows(&self) -> i64 {
        self.store
            .conn
            .query_row("SELECT count(*) FROM writer_grants", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn absent_is_inert_and_reads_no_files() {
    let mut lab = Lab::new();
    lab.pilot.writer_grant = None;
    lab.server.scoped_writer_credentials_file = Some("/does/not/exist".into());
    assert!(lab.initialize().unwrap().is_none());
    assert_eq!(lab.rows(), 0);
}
#[test]
fn identical_restart_is_safe_but_changed_revision_is_strict() {
    let mut lab = Lab::new();
    assert!(lab.initialize().unwrap().unwrap().applied);
    assert!(!lab.initialize().unwrap().unwrap().applied);
    assert_eq!(lab.rows(), 1);
    let grant: WriteGrant = serde_json::from_value(lab.packet["grant"].clone()).unwrap();
    assert!(
        lab.store.writer_grant_apply(&grant).is_err(),
        "ordinary API remains strict"
    );
    lab.packet["grant"]["valid_until"] = json!(crate::time::epoch_secs() + 7200);
    lab.write();
    assert!(
        lab.initialize().is_err(),
        "same revision cannot change payload"
    );
    lab.packet["grant"]["revision"] = json!(2);
    lab.write();
    assert!(lab.initialize().unwrap().unwrap().applied);
    lab.packet["grant"]["revision"] = json!(1);
    lab.write();
    assert!(lab.initialize().is_err());
    assert_eq!(lab.rows(), 1);
}
#[test]
fn every_pin_and_authority_refusal_precedes_the_grant_commit() {
    let mutations: Vec<(&str, &str, Value)> = vec![
        ("", "version", json!(2)),
        ("", "catalog_revision", json!(8)),
        ("", "owner_generation", json!(5)),
        ("", "policy", json!("other")),
        ("grant", "operations", json!(["update"])),
        ("grant", "revoked", json!(true)),
        (
            "grant",
            "valid_from",
            json!(crate::time::epoch_secs() + 7200),
        ),
        ("grant", "principal", json!("urn:test:other")),
        ("grant", "credential_id", json!("other")),
        ("grant", "extra", json!(true)),
    ];
    for (scope, key, value) in mutations {
        let mut lab = Lab::new();
        if scope.is_empty() {
            lab.packet[key] = value;
        } else {
            lab.packet[scope][key] = value;
        }
        lab.write();
        assert!(lab.initialize().is_err(), "must refuse {scope}/{key}");
        assert_eq!(lab.rows(), 0);
    }
    for field in ["store_id", "generation", "graph"] {
        let mut lab = Lab::new();
        lab.packet["grant"]["instance"][field] = json!("urn:wrong");
        lab.write();
        assert!(lab.initialize().is_err());
        assert_eq!(lab.rows(), 0);
    }
}
#[test]
fn an_expired_grant_never_refuses_startup_and_installs_nothing() {
    // aegis-4qv: expiry is the one check time alone fails. A fresh owner with
    // an expired packet starts (Ok) with no grant installed.
    let mut lab = Lab::new();
    lab.packet["grant"]["valid_until"] = json!(1);
    lab.write();
    assert!(lab.initialize().unwrap().is_none());
    assert_eq!(lab.rows(), 0);
    // A packet that disagrees with the stored grant of the same id is a
    // configuration fault even when expired: skipping it would leave the
    // still-valid stored grant writing (review on #1435).
    let mut lab = Lab::new();
    assert!(lab.initialize().unwrap().unwrap().applied);
    lab.packet["grant"]["valid_until"] = json!(1);
    lab.write();
    assert!(lab.initialize().is_err());
    // A renewed packet at the next revision installs at the next start.
    lab.packet["grant"]["valid_until"] = json!(crate::time::epoch_secs() + 7200);
    lab.packet["grant"]["revision"] = json!(2);
    lab.write();
    assert!(lab.initialize().unwrap().unwrap().applied);
}
#[test]
fn after_real_expiry_a_restart_is_ok_and_pilot_writes_are_refused() {
    use crate::transaction_auth::{Identity, with_identity};
    use std::time::{Duration, Instant};
    let mut lab = Lab::new();
    let until = crate::time::epoch_secs() + 2;
    lab.packet["grant"]["valid_until"] = json!(until);
    lab.write();
    assert!(lab.initialize().unwrap().unwrap().applied);
    let producer = || Identity {
        principal: "urn:test:producer".into(),
        credential_id: Some("pilot".into()),
        auth_class: "scoped_named_bearer".into(),
        attestation: Default::default(),
    };
    let targets = BTreeSet::from([GRAPH.to_string()]);
    let write = |store: &mut Store| {
        with_identity(Some(producer()), || {
            store.with_writer_scope(WriteOperation::Knot, &targets, |_| Ok::<_, Error>(()))
        })
    };
    assert!(
        write(&mut lab.store).is_ok(),
        "control: the installed grant writes"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while crate::time::epoch_secs() <= until {
        assert!(Instant::now() < deadline, "fixture clock did not advance");
        std::thread::sleep(Duration::from_millis(20));
    }
    // The packet and the stored grant expired together: restart is Ok, the
    // stored grant is untouched, and the store refuses the producer's write.
    assert!(lab.initialize().unwrap().is_none());
    assert_eq!(lab.rows(), 1);
    assert!(
        write(&mut lab.store).is_err(),
        "expired grant must refuse writes"
    );
    // A renewed packet installs at the next start and writes resume.
    lab.packet["grant"]["valid_until"] = json!(crate::time::epoch_secs() + 7200);
    lab.packet["grant"]["revision"] = json!(2);
    lab.write();
    assert!(lab.initialize().unwrap().unwrap().applied);
    assert!(write(&mut lab.store).is_ok());
}
#[test]
fn expiry_does_not_excuse_a_configuration_fault() {
    // Skipping applies only after every pin and authority check has passed.
    for (key, value) in [("policy", json!("other")), ("owner_generation", json!(5))] {
        let mut lab = Lab::new();
        lab.packet["grant"]["valid_until"] = json!(1);
        lab.packet[key] = value;
        lab.write();
        assert!(lab.initialize().is_err(), "must refuse {key}");
        assert_eq!(lab.rows(), 0);
    }
    let mut lab = Lab::new();
    lab.packet["grant"]["valid_until"] = json!(1);
    lab.write();
    lab.server.scoped_writer_credentials_file = None;
    assert!(lab.initialize().is_err(), "missing registry still refuses");
}
#[test]
fn registry_permissions_and_aliases_refuse_without_authority() {
    let mut lab = Lab::new();
    lab.server.scoped_writer_credentials_file = None;
    assert!(lab.initialize().is_err());
    assert_eq!(lab.rows(), 0);
    // Group or other WRITE on the shared registry refuses and names the check.
    for mode in [0o660, 0o646] {
        let lab = Lab::new();
        let registry = lab.dir.path().join("registry.json");
        fs::set_permissions(&registry, fs::Permissions::from_mode(mode)).unwrap();
        let err = lab.initialize().unwrap_err().to_string();
        assert!(err.contains("no group/other write"), "{err}");
        assert_eq!(lab.rows(), 0);
    }
    let lab = Lab::new();
    let config = lab.pilot.writer_grant.as_ref().unwrap();
    fs::hard_link(&config.enrollment_file, &config.receipt_file).unwrap();
    assert!(lab.initialize().is_err());
    assert_eq!(lab.rows(), 0);
    let mut lab = Lab::new();
    lab.server.auth_token = None;
    assert!(lab.initialize().is_err());
    assert_eq!(lab.rows(), 0);
}
#[test]
fn receipt_is_private_and_binds_both_generation_kinds() {
    let lab = Lab::new();
    let receipt = lab.initialize().unwrap().unwrap();
    let config = lab.pilot.writer_grant.as_ref().unwrap();
    publish(config, &receipt).unwrap();
    let bytes = fs::read(&config.receipt_file).unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["catalog_revision"], 7);
    assert_eq!(v["owner_generation"], 4);
    assert_eq!(v["grant"]["instance"], lab.packet["grant"]["instance"]);
    assert!(!String::from_utf8_lossy(&bytes).contains("synthetic-operator"));
    assert_eq!(
        fs::metadata(&config.receipt_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let again = lab.initialize().unwrap().unwrap();
    publish(config, &again).unwrap();
    fs::set_permissions(&config.receipt_file, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(publish(config, &again).is_err());
}

#[test]
fn publish_refuses_group_writable_parent_before_creating_a_receipt() {
    let lab = Lab::new();
    let receipt = lab.initialize().unwrap().unwrap();
    let config = lab.pilot.writer_grant.as_ref().unwrap();
    fs::set_permissions(lab.dir.path(), fs::Permissions::from_mode(0o770)).unwrap();
    assert!(publish(config, &receipt).is_err());
    assert!(!config.receipt_file.exists());
}

#[test]
fn route_generation_change_requires_new_grant_revision_even_when_instance_is_unchanged() {
    let mut lab = Lab::new();
    assert!(lab.initialize().unwrap().unwrap().applied);
    let old = lab.catalog.routes().next().unwrap().clone();
    lab.catalog = Catalog::new(
        8,
        "legacy",
        vec![Route {
            generation: 5,
            ..old
        }],
        Budget {
            max_owners: 1,
            queued_per_owner: 1,
            readers_per_owner: 1,
            max_queued: 1,
            max_connections: 3,
        },
    )
    .unwrap();
    lab.packet["catalog_revision"] = json!(8);
    lab.packet["owner_generation"] = json!(5);
    lab.write();
    assert!(
        lab.initialize().is_err(),
        "same opaque graph instance does not excuse stale route enrollment"
    );
    lab.packet["grant"]["revision"] = json!(2);
    lab.write();
    assert!(lab.initialize().unwrap().unwrap().applied);
    assert!(!lab.initialize().unwrap().unwrap().applied);
}

#[test]
fn required_files_cannot_disappear_while_optional_outputs_may_be_absent() {
    let lab = Lab::new();
    let registry = lab.dir.path().join("registry.json");
    let enrollment = &lab.pilot.writer_grant.as_ref().unwrap().enrollment_file;
    let missing = lab.dir.path().join("absent-output");
    assert!(isolated(&[(&registry, true), (enrollment, true), (&missing, false)]).is_ok());
    fs::remove_file(&registry).unwrap();
    assert!(isolated(&[(&registry, true), (enrollment, true), (&missing, false)]).is_err());
    fs::remove_file(enrollment).unwrap();
    assert!(isolated(&[(enrollment, true), (&missing, false)]).is_err());
    for filename in ["inventory", "witness.json"] {
        let lab = Lab::new();
        fs::remove_file(lab.dir.path().join(filename)).unwrap();
        assert!(
            lab.initialize().is_err(),
            "required {filename} cannot disappear"
        );
        assert_eq!(lab.rows(), 0);
    }
}
fn entry(id: &str, principal: &str, digit: char) -> Value {
    json!({"credential_id":id,"principal":principal,"audience":"quipu","token_sha256":digit.to_string().repeat(64)})
}
fn with_registry(entries: &[Value]) -> Lab {
    let lab = Lab::new();
    private(
        &lab.dir.path().join("registry.json"),
        json!({"version":1,"credentials":entries}).to_string(),
    );
    lab
}
#[test]
fn shared_scoped_slot_admits_the_pilot_among_other_principals() {
    // aegis-4qv.9.2 ruling A: one scoped-writer registry, several principals,
    // per-principal grants. The pilot entry need not be first.
    let lab = with_registry(&[
        entry("other-producer-v1", "urn:test:other-producer", 'b'),
        entry("pilot", "urn:test:producer", 'a'),
    ]);
    assert!(lab.initialize().unwrap().is_some());
    assert_eq!(lab.rows(), 1);
}
#[test]
fn shared_scoped_slot_refuses_any_ambiguous_pilot_identity() {
    let cases: Vec<(&str, Vec<Value>)> = vec![
        (
            "pilot credential absent",
            vec![entry("other-producer-v1", "urn:test:other-producer", 'b')],
        ),
        (
            "pilot credential under another principal",
            vec![
                entry("other-producer-v1", "urn:test:other-producer", 'b'),
                entry("pilot", "urn:test:other", 'a'),
            ],
        ),
        (
            "pilot principal also holds a second credential",
            vec![
                entry("pilot", "urn:test:producer", 'a'),
                entry("pilot-shadow", "urn:test:producer", 'c'),
            ],
        ),
    ];
    for (name, entries) in cases {
        let lab = with_registry(&entries);
        assert!(lab.initialize().is_err(), "must refuse: {name}");
        assert_eq!(lab.rows(), 0, "no grant for: {name}");
    }
}

/// The deployed scoped-writer registry is 0640 root:<service> (verifiers, read
/// through the group, shared with scoped-writer auth); the pilot admits it.
#[test]
fn group_readable_shared_registry_is_admitted() {
    let lab = Lab::new();
    let registry = lab.dir.path().join("registry.json");
    fs::set_permissions(&registry, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(lab.initialize().unwrap().is_some());
}
