use super::*;
use quipu::store::graph_owner::mini_fork::local::unbound::UnboundMini;

fn unbind(f: &Fixture) -> Value {
    let path = f.root.path().join("owners.json");
    let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    private_json(
        &path,
        &json!({"version":1,"owners":{"local":{
        "graph":f.graph,"mini_directory":f.root.path().join("minis")}}}),
    );
    original
}

#[test]
fn unbound_register_list_status_write_and_abandon_without_home() {
    for verb in ["register", "materialize"] {
        let f = Fixture::new("https://example.invalid/proposals");
        unbind(&f);
        fs::remove_file(f.root.path().join("home.db")).unwrap();
        fs::remove_file(f.root.path().join("catalog.json")).unwrap();
        let descriptor = f.create(verb);
        assert_eq!(descriptor["base"], "UNBOUND");
        assert_eq!(descriptor["state"], "unbound");
        assert!(descriptor["home"].is_null());
        let path = f.root.path().join("minis/seat.db");
        let mut mini = UnboundMini::open(&path, "local", "seat").unwrap();
        assert_eq!(mini.store().latest_tx_id().unwrap(), 0);
        let datum = Datum {
            entity: mini.store().intern("urn:proposal").unwrap(),
            attribute: mini.store().intern("urn:value").unwrap(),
            value: TermValue::Str("proposed".into()),
            valid_from: TIME.into(),
            valid_to: None,
            op: Op::Assert,
        };
        mini.transact(&f.graph, std::slice::from_ref(&datum), TIME, None)
            .unwrap();
        assert!(mini.transact("urn:outside", &[datum], TIME, None).is_err());
        drop(mini);
        let before = f.snapshot();
        let (exit, listing) = super::registration::list_owner(&f, "local");
        assert_eq!(exit, 0, "{listing}");
        assert_eq!(listing["listing"][0]["name"], "seat");
        let (exit, status) = f.call(&["status"]);
        assert_eq!(exit, 0, "{status}");
        assert_eq!(status["descriptor"]["base"], "UNBOUND");
        assert_eq!(status["descriptor"]["mini"], descriptor["mini"]);
        assert_eq!(before, f.snapshot());
        for verb in ["plan", "merge", "refresh"] {
            let refused = f.refuses(&[verb, "--timestamp", TIME], 47);
            assert_eq!(refused["error"]["code"], "catalog-unbound");
            assert_eq!(refused["error"]["writes"], "NONE");
        }
        for verb in ["bind", "promote", "release"] {
            let refused = f.refuses(&[verb], 47);
            assert_eq!(refused["error"]["code"], "catalog-unbound");
            assert_eq!(refused["error"]["writes"], "NONE");
        }
        let refused = f.refuses(
            &["retire", "--reason", "final-merge", "--timestamp", TIME],
            47,
        );
        assert_eq!(refused["error"]["code"], "catalog-unbound");
        let (exit, retired) = f.call(&["retire", "--reason", "abandoned", "--timestamp", TIME]);
        assert_eq!(exit, 0, "{retired}");
        assert_eq!(retired["state"]["registry"], "retired");
        assert_eq!(retired["state"]["mini_fenced"], true);
        let mut mini = UnboundMini::open(&path, "local", "seat").unwrap();
        assert!(mini.transact(&f.graph, &[], TIME, None).is_err());
        assert!(!f.root.path().join("home.db").exists());
    }
}

#[test]
fn unbound_adding_catalog_fields_does_not_bind_a_proposal() {
    let f = Fixture::new("urn:proposals");
    let original = unbind(&f);
    f.create("register");
    let (exit, descriptor) = f.call_named(
        &["register", "--writable", &f.graph, "--timestamp", TIME],
        "listing",
    );
    assert_eq!(exit, 0, "{descriptor}");
    private_json(&f.root.path().join("owners.json"), &original);
    let (exit, listing) = super::registration::list_owner(&f, "local");
    assert_eq!(exit, 0, "{listing}");
    assert_eq!(listing["listing"]["schema"], "quipu-mini-list/v1");
    let (exit, status) = f.call(&["status"]);
    assert_eq!(exit, 0, "{status}");
    assert_eq!(status["descriptor"]["base"], "UNBOUND");
    for verb in ["plan", "merge"] {
        let refused = f.refuses(&[verb, "--timestamp", TIME], 47);
        assert_eq!(refused["error"]["code"], "catalog-unbound");
        assert_eq!(refused["error"]["writes"], "NONE");
    }
}

#[test]
fn unbound_partial_catalog_configuration_refuses_without_defaults() {
    for field in [
        "kind",
        "root",
        "policy",
        "catalog_file",
        "catalog_revision",
        "owner_generation",
        "installed_policy",
    ] {
        let f = Fixture::new("urn:proposals");
        unbind(&f);
        let path = f.root.path().join("owners.json");
        let mut map: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        map["owners"]["local"][field] = json!(null);
        private_json(&path, &map);
        let value = f.refuses(&["status"], 64);
        assert_eq!(value["error"]["owner"], "local");
    }
}
