use super::*;

#[test]
fn refresh_process_advances_cut_keeps_identity_and_refuses_proposals() {
    for graph in [quipu::schema::ROOT_GRAPH_IRI, "urn:mini-data"] {
        let f = Fixture::new(graph);
        let original = f.create("register");
        let (code, result) = f.call_named(
            &["register", "--writable", graph, "--timestamp", TIME],
            "publisher",
        );
        assert_eq!(code, 0, "{result}");
        let mut publisher =
            MiniQuipu::open_recorded(&f.root.path().join("minis/publisher.db")).unwrap();
        let d = Datum {
            entity: publisher.store().intern("urn:changed-at-home").unwrap(),
            attribute: publisher.store().intern("urn:value").unwrap(),
            value: TermValue::Str("home-new".into()),
            valid_from: TIME.into(),
            valid_to: None,
            op: Op::Assert,
        };
        publisher.transact(graph, &[d], TIME, None).unwrap();
        drop(publisher);
        let (code, result) = f.call_named(&["merge", "--timestamp", TIME], "publisher");
        assert_eq!(code, 0, "{result}");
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
