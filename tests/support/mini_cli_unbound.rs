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

fn proposal(mini: &UnboundMini, value: &str) -> Datum {
    Datum {
        entity: mini.store().intern("urn:proposal").unwrap(),
        attribute: mini.store().intern("urn:value").unwrap(),
        value: TermValue::Str(value.into()),
        valid_from: TIME.into(),
        valid_to: None,
        op: Op::Assert,
    }
}

fn authorize(f: &Fixture, companion: &str) {
    unbind(f);
    edit_owners(f, |owners| {
        owners["local"]["additional_writable"] = json!([companion]);
    });
}

fn edit_owners(f: &Fixture, edit: impl FnOnce(&mut Value)) {
    let path = f.root.path().join("owners.json");
    let mut map: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    edit(&mut map["owners"]);
    private_json(&path, &map);
}

#[test]
fn unbound_member_changes_keep_existing_proposals_manageable() {
    let graph = "urn:proposals";
    let companion = "urn:audit";
    for added in [true, false] {
        let f = Fixture::new(graph);
        let recorded = if added {
            unbind(&f);
            vec![graph]
        } else {
            authorize(&f, companion);
            vec![graph, companion]
        };
        let mut register = vec!["register"];
        for member in &recorded {
            register.extend(["--writable", member]);
        }
        register.extend(["--timestamp", TIME]);
        let (exit, descriptor) = f.call(&register);
        assert_eq!(exit, 0, "{descriptor}");

        // The owner entry gains or loses the additional graph afterwards.
        if added {
            authorize(&f, companion);
        } else {
            unbind(&f);
        }
        let (exit, status) = f.call(&["status"]);
        assert_eq!(exit, 0, "added={added}: {status}");
        assert_eq!(status["descriptor"]["writable"], json!(recorded));

        // New proposals still need the exact current members.
        for verb in ["register", "materialize"] {
            register[0] = verb;
            let (exit, refused) = f.call_named(&register, "new");
            assert_eq!(exit, 64, "added={added}: {refused}");
            assert_eq!(refused["error"]["code"], "invalid-unbound-members");
        }

        // Another primary graph is refused, also when the recorded primary
        // is one of its additional graphs.
        let retire = ["retire", "--reason", "abandoned", "--timestamp", TIME];
        for additional in [json!([]), json!([graph])] {
            edit_owners(&f, |owners| {
                owners["local"]["graph"] = json!("urn:other-primary");
                owners["local"]["additional_writable"] = additional;
            });
            for args in [&["status"][..], &retire] {
                let refused = f.refuses(args, 30);
                assert_eq!(refused["error"]["code"], "wrong-owner");
                assert_eq!(refused["error"]["writes"], "NONE");
            }
        }
        // Another owner is refused, even with the same primary graph.
        edit_owners(&f, |owners| {
            owners["local"]["graph"] = json!(graph);
            owners["local"]["additional_writable"] = json!([]);
            owners["other"] = owners["local"].clone();
        });
        for args in [&["status"][..], &retire] {
            let (exit, refused) = f.call_as("other", args, "seat");
            assert_ne!(exit, 0, "added={added}: {refused}");
            assert_eq!(refused["error"]["writes"], "NONE");
        }

        if added {
            authorize(&f, companion);
        } else {
            unbind(&f);
        }
        let (exit, retired) = f.call(&retire);
        assert_eq!(exit, 0, "added={added}: {retired}");
        assert_eq!(retired["state"]["mini_fenced"], true);
    }
}

#[test]
fn unbound_admits_explicit_members_only() {
    for (graph, companion) in [
        (
            "https://example.invalid/proposals",
            "https://example.invalid/proposals#seeds-provenance",
        ),
        ("urn:proposals#main", "urn:independent"),
    ] {
        let f = Fixture::new(graph);
        authorize(&f, companion);
        let (code, d) = f.call(&[
            "register",
            "--writable",
            graph,
            "--writable",
            companion,
            "--timestamp",
            TIME,
        ]);
        assert_eq!(code, 0, "{d}");
        assert_eq!(d["base"], "UNBOUND");
        assert_eq!(
            d["writable"],
            json!([graph, companion]),
            "recorded in the given order, not expanded"
        );
        let path = f.root.path().join("minis/seat.db");
        let mut mini = UnboundMini::open(&path, "local", "seat").unwrap();
        let item = proposal(&mini, "item");
        let provenance = proposal(&mini, "provenance");
        let rejected = proposal(&mini, "rejected");
        let tx = mini
            .transact_graphs(
                &[(graph, vec![item]), (companion, vec![provenance])],
                TIME,
                None,
            )
            .unwrap();
        assert!(
            mini.transact_graphs(
                &[
                    (graph, vec![rejected.clone()]),
                    ("urn:outside", vec![rejected])
                ],
                TIME,
                None
            )
            .is_err()
        );
        drop(mini);

        let reopened = UnboundMini::open(&path, "local", "seat").unwrap();
        let store = reopened.store();
        assert_eq!(store.latest_tx_id().unwrap(), tx);
        let entity = store.lookup("urn:proposal").unwrap().unwrap();
        let attribute = store.lookup("urn:value").unwrap().unwrap();
        for (iri, expected) in [(graph, "item"), (companion, "provenance")] {
            let id = store.committed_graph_id(iri).unwrap().unwrap();
            let values: Vec<_> = store
                .entity_facts_in_graph(entity, id)
                .unwrap()
                .into_iter()
                .filter(|fact| fact.attribute == attribute)
                .map(|fact| (fact.value, fact.tx))
                .collect();
            assert_eq!(values, [(TermValue::Str(expected.into()), tx)], "{iri}");
        }
        assert_eq!(store.committed_graph_id("urn:outside").unwrap(), None);
        drop(reopened);
        let (code, status) = f.call(&["status"]);
        assert_eq!(code, 0, "status reopens a companion entry: {status}");
        assert_eq!(status["descriptor"]["writable"], json!([graph, companion]));
    }
}

#[test]
fn unbound_refuses_extra_misordered_and_lookalike_members() {
    let graph = "https://example.invalid/proposals";
    let companion = "https://example.invalid/proposals#seeds-provenance";
    let f = Fixture::new(graph);
    unbind(&f);
    let denied = f.refuses(
        &[
            "register",
            "--writable",
            graph,
            "--writable",
            companion,
            "--timestamp",
            TIME,
        ],
        64,
    );
    assert!(
        denied["error"]["message"]
            .as_str()
            .unwrap()
            .contains("additional_writable")
    );
    authorize(&f, companion);
    for writable in [
        vec![graph],
        vec![graph, companion, "urn:third"],
        vec![graph, "urn:third"],
        vec![companion, graph],
        vec![companion],
        vec![graph, graph],
        vec![graph, "https://example.invalid/proposals#seeds-provenance2"],
        vec![graph, "https://example.invalid/proposals-seeds-provenance"],
        vec![graph, "https://example.invalid/other#seeds-provenance"],
        vec![graph, "https://example.invalid/proposals#provenance"],
    ] {
        let mut args = vec!["register"];
        for w in &writable {
            args.extend(["--writable", w]);
        }
        args.extend(["--timestamp", TIME]);
        let refused = f.refuses(&args, 64);
        assert_eq!(
            refused["error"]["code"], "invalid-unbound-members",
            "{writable:?}"
        );
        assert_eq!(refused["error"]["writes"], "NONE", "{writable:?}");
    }
    assert!(!f.root.path().join("minis/seat.db").exists());
}
