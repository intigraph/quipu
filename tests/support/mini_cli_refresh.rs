use super::*;

#[test]
fn refresh_process_advances_cut_keeps_identity_and_refuses_proposals() {
    for graph in [quipu::schema::ROOT_GRAPH_IRI, "urn:mini-data"] {
        let f = Fixture::new(graph);
        let original = f.create("register");
        let home_path = f.root.path().join("home.db");
        let mut home = Store::open(home_path.to_str().unwrap()).unwrap();
        home.require_ownership().unwrap();
        let g = if graph == quipu::schema::ROOT_GRAPH_IRI {
            0
        } else {
            home.committed_graph_id(graph).unwrap().unwrap()
        };
        let d = Datum {
            entity: home.intern("urn:changed-at-home").unwrap(),
            attribute: home.intern("urn:value").unwrap(),
            value: TermValue::Str("home-new".into()),
            valid_from: TIME.into(),
            valid_to: None,
            op: Op::Assert,
        };
        home.ownership_operation(|s| {
            s.transact_graph_batches_tx(&[(g, vec![d])], TIME, None, None)
        })
        .unwrap();
        drop(home);
        let (code, result) = f.call(&["refresh", "--timestamp", TIME]);
        assert_eq!(code, 0, "{result}");
        assert_eq!(result["refresh"]["rows_applied"], 1);
        assert_eq!(result["descriptor"]["mini"], original["mini"]);
        assert!(
            result["refresh"]["through"].as_i64().unwrap()
                > result["refresh"]["from"].as_i64().unwrap()
        );
        let (code, result) = f.call(&["refresh", "--timestamp", TIME]);
        assert_eq!(code, 0, "{result}");
        assert_eq!(result["refresh"]["rows_applied"], 0);
        f.write();
        let (code, result) = f.call(&["refresh", "--timestamp", TIME]);
        assert_eq!(code, 41, "{result}");
        assert_eq!(result["error"]["code"], "unmerged-local-writes");
    }
}
