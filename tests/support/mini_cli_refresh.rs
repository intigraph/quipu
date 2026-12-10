use super::*;

#[test]
fn refresh_advances_a_clean_file_and_the_subsequent_merge_baseline() {
    for graph in [quipu::schema::ROOT_GRAPH_IRI, "urn:mini-data"] {
        let f = Fixture::new(graph);
        let original = f.create("materialize");
        let mut home = Store::open(f.root.path().join("home.db").to_str().unwrap()).unwrap();
        let g = if graph == quipu::schema::ROOT_GRAPH_IRI {
            0
        } else {
            home.committed_graph_id(graph).unwrap().unwrap()
        };
        let row = Datum {
            entity: home.intern("urn:home-added").unwrap(),
            attribute: home.intern("urn:value").unwrap(),
            value: TermValue::Str("home".into()),
            valid_from: TIME.into(),
            valid_to: None,
            op: Op::Assert,
        };
        home.ownership_operation(|s| s.transact_to_graph(&[row], TIME, None, None, g))
            .unwrap();
        let cut = home.latest_tx_id().unwrap();
        drop(home);
        let (exit, refreshed) = f.call(&["refresh"]);
        assert_eq!(exit, 0, "{refreshed}");
        assert_eq!(refreshed["refresh"]["rows_applied"], 1);
        assert_eq!(refreshed["descriptor"]["mini"], original["mini"]);
        assert_eq!(refreshed["descriptor"]["base"]["local_tx"], cut);
        let local = MiniQuipu::open_recorded(&f.root.path().join("minis/seat.db")).unwrap();
        let query = if graph == quipu::schema::ROOT_GRAPH_IRI {
            "ASK { <urn:home-added> <urn:value> \"home\" }".to_string()
        } else {
            format!("ASK FROM <{graph}> {{ <urn:home-added> <urn:value> \"home\" }}")
        };
        assert!(matches!(
            quipu::sparql::query(local.store(), &query).unwrap(),
            quipu::sparql::QueryResult::Ask(true)
        ));
        drop(local);
        f.write();
        let (exit, merged) = f.call(&["merge", "--timestamp", TIME]);
        assert_eq!(exit, 0, "{merged}");
        assert_eq!(merged["receipt"]["held"], 0);
    }
}

#[test]
fn refresh_refusals_have_typed_codes_and_do_not_mutate_the_file() {
    let f = Fixture::new("urn:mini-data");
    f.create("register");
    f.write();
    let refused = f.refuses(&["refresh"], 41);
    assert_eq!(refused["error"]["code"], "unmerged-local-changes");
    assert_eq!(refused["error"]["writes"], "NONE");

    let clean = Fixture::new("urn:mini-data");
    clean.create("register");
    let mut home = Store::open(clean.root.path().join("home.db").to_str().unwrap()).unwrap();
    home.ownership_operation(|s| s.mint_log_epoch("fixture history removal"))
        .unwrap();
    drop(home);
    // The protected owner binding also checks epochs. Keep that independently
    // trusted binding current so this probe reaches the recorded-cut check.
    let home = Store::open_cold_read_only(&clean.root.path().join("home.db")).unwrap();
    let mut catalog: Value =
        serde_json::from_slice(&fs::read(clean.root.path().join("catalog.json")).unwrap()).unwrap();
    catalog["legacy"]["participant"]["log_epoch"] = json!(home.log_epoch().unwrap());
    drop(home);
    private_json(&clean.root.path().join("catalog.json"), &catalog);
    let refused = clean.refuses(&["refresh"], 45);
    assert_eq!(refused["error"]["code"], "refork-required");
    assert_eq!(refused["error"]["writes"], "NONE");
}
