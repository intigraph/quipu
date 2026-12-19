use crate::{Op, Store, Value};
use serde_json::{Value as Json, json};

const T1: &str = "2026-01-01T00:00:00Z";
const LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";

fn fact(s: &Store, entity: &str, attribute: &str, value: Value, ts: &str, op: Op) -> crate::Datum {
    crate::Datum {
        entity: s.intern(entity).unwrap(),
        attribute: s.intern(attribute).unwrap(),
        value,
        valid_from: ts.into(),
        valid_to: None,
        op,
    }
}

const COMMENT: &str = "http://www.w3.org/2000/01/rdf-schema#comment";

fn fixture(store: &mut Store) {
    store.search_config_mut().keyword = true;
    store.initialize_lexical_index().unwrap();
    let graph = store.graph_create("urn:test:fields").unwrap();
    for (iri, predicate, text, named) in [
        ("urn:one", LABEL, "needle title", true),
        ("urn:one", COMMENT, "ordinary description", true),
        ("urn:two", LABEL, "ordinary title", true),
        ("urn:two", COMMENT, "needle description", true),
        ("urn:root", LABEL, "needle root", false),
        ("urn:three", "urn:attribute", "needle attribute", true),
    ] {
        let datum = fact(
            store,
            iri,
            predicate,
            Value::Str(text.into()),
            T1,
            Op::Assert,
        );
        if named {
            store
                .transact_to_graph(&[datum], T1, None, None, graph)
                .unwrap();
        } else {
            store.transact(&[datum], T1, None, None).unwrap();
        }
    }
    for iri in ["urn:one", "urn:two", "urn:three", "urn:root"] {
        store
            .refresh_entity_lexical(store.lookup(iri).unwrap().unwrap(), false)
            .unwrap();
    }
}

fn search(store: &Store, mut options: Json) -> crate::Result<Json> {
    options["query"] = json!("needle");
    options["mode"] = json!("keyword");
    options["graph"] = json!("urn:test:fields");
    options["verbose"] = json!(true);
    crate::tool_search(store, &options)
}

fn check(store: &Store) {
    let title = search(store, json!({"fields":["title"]})).unwrap();
    assert_eq!(title["count"], 1);
    assert_eq!(title["results"][0]["entity"], "urn:one");
    assert_eq!(title["complete"], true);
    let description = search(store, json!({"fields":["description"]})).unwrap();
    assert_eq!(description["count"], 1);
    assert_eq!(description["results"][0]["entity"], "urn:two");
    let both = search(store, json!({"fields":["title","description"],"limit":1})).unwrap();
    assert_eq!(both["count"], 1);
    assert_eq!(both["truncated"], true);
    assert_eq!(both["complete"], false);
    assert!(
        search(
            store,
            json!({"fields":["title","description"],"limit":1,"require_complete":true})
        )
        .is_err()
    );
    let both = search(
        store,
        json!({"fields":["title","description"],"limit":2,"require_complete":true}),
    )
    .unwrap();
    assert_eq!(both["count"], 2);
    assert_eq!(both["complete"], true);
    assert_eq!(both["truncated"], false);
    let all = search(store, json!({})).unwrap();
    assert_eq!(all["count"], 3);
    let empty = crate::tool_search(store, &json!({"mode":"keyword","query":"absentword","graph":"urn:test:fields","fields":["title"],"require_complete":true})).unwrap();
    assert_eq!(empty["count"], 0);
    assert_eq!(empty["complete"], true);
}

#[test]
fn field_selection_and_complete_results_serial() {
    let mut store = Store::open_in_memory().unwrap();
    fixture(&mut store);
    check(&store);
    for fields in [json!([]), json!(["unknown"]), json!([1]), json!("title")] {
        assert!(search(&store, json!({"fields":fields})).is_err());
    }
    for request in [
        json!({"mode":"semantic","fields":["title"]}),
        json!({"mode":"hybrid","fields":["title"]}),
        json!({"mode":"keyword","require_complete":"true"}),
    ] {
        assert!(crate::tool_search(&store, &request).is_err());
    }
}

#[test]
fn field_selection_and_complete_results_parallel() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("fields.db").to_str().unwrap()).unwrap();
    fixture(&mut store);
    store.search_config_mut().parallel = true;
    check(&store);
    let response = crate::tool_search(&store, &json!({"mode":"keyword","query":"needle","graphs":["urn:quipu:graph:root","urn:test:fields"],"fields":["title","description"],"limit":2})).unwrap();
    assert_eq!(response["count"], 2);
    assert_eq!(response["complete"], false);
    assert_eq!(response["truncated"], true);
    let response = crate::tool_search(&store, &json!({"mode":"keyword","query":"needle","graphs":["urn:quipu:graph:root","urn:test:fields"],"fields":["title","description"],"limit":3,"require_complete":true})).unwrap();
    assert_eq!(response["count"], 3);
    assert_eq!(response["complete"], true);
}

#[test]
fn schema_and_dublin_core_fields_use_original_predicates() {
    for (title, description) in [
        ("http://schema.org/name", "http://schema.org/description"),
        ("https://schema.org/name", "https://schema.org/description"),
        (
            "http://purl.org/dc/terms/title",
            "http://purl.org/dc/terms/description",
        ),
        (
            "http://purl.org/dc/elements/1.1/title",
            "http://purl.org/dc/elements/1.1/description",
        ),
    ] {
        let mut store = Store::open_in_memory().unwrap();
        store.search_config_mut().keyword = true;
        store.initialize_lexical_index().unwrap();
        let facts = [
            fact(
                &store,
                "urn:title",
                title,
                Value::Str("needle".into()),
                T1,
                Op::Assert,
            ),
            fact(
                &store,
                "urn:description",
                description,
                Value::Str("needle".into()),
                T1,
                Op::Assert,
            ),
            fact(
                &store,
                "urn:other",
                "urn:unrelated",
                Value::Str("needle".into()),
                T1,
                Op::Assert,
            ),
        ];
        store.transact(&facts, T1, None, None).unwrap();
        for (field, expected) in [("title", "urn:title"), ("description", "urn:description")] {
            let response = crate::tool_search(&store, &json!({"mode":"keyword","query":"needle","graph":"urn:quipu:graph:root","fields":[field],"verbose":true,"require_complete":true})).unwrap();
            assert_eq!(response["count"], 1, "{title} {field}");
            assert_eq!(response["results"][0]["entity"], expected);
        }
    }
}
