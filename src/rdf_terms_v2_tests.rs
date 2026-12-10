use super::*;
use crate::sparql::Bindings;
use oxrdf::vocab::{rdf, xsd};

fn selected(values: Vec<Value>) -> QueryResult {
    QueryResult::Select {
        variables: vec!["value".into(), "unbound".into()],
        rows: values
            .into_iter()
            .map(|v| Bindings::from_iter([("value".into(), v)]))
            .collect(),
    }
}

fn refused(store: &Store, value: Value, reason: &str) {
    // A good first row must not escape when conversion fails on the second.
    let result = selected(vec![Value::Str("good first row".into()), value]);
    let error = serialize_bounded(store, &result, false, MAX_RESPONSE_BYTES).unwrap_err();
    assert_eq!(error.to_string(), refusal(reason).to_string());
}

#[test]
fn unresolved_ref_refuses_whole_response() {
    refused(
        &Store::open_in_memory().unwrap(),
        Value::Ref(i64::MAX),
        "unresolved-ref",
    );
}

#[test]
fn invalid_iri_refuses_whole_response() {
    let store = Store::open_in_memory().unwrap();
    let id = store.intern("relative path").unwrap();
    refused(&store, Value::Ref(id), "invalid-iri");
    let blank = store.intern("_:invalid blank").unwrap();
    refused(&store, Value::Ref(blank), "invalid-iri");
}

#[test]
fn invalid_lang_refuses_whole_response() {
    let store = Store::open_in_memory().unwrap();
    refused(
        &store,
        Value::Lang {
            lexical: "text".into(),
            lang: "not a tag".into(),
        },
        "invalid-lang",
    );
    refused(
        &store,
        Value::Typed {
            lexical: "text".into(),
            datatype: rdf::LANG_STRING.as_str().into(),
        },
        "invalid-lang",
    );
}

#[test]
fn invalid_datatype_refuses_whole_response() {
    refused(
        &Store::open_in_memory().unwrap(),
        Value::Typed {
            lexical: "text".into(),
            datatype: "not an IRI".into(),
        },
        "invalid-datatype",
    );
}

#[test]
fn bytes_refuses_whole_response() {
    refused(
        &Store::open_in_memory().unwrap(),
        Value::Bytes(vec![1, 2]),
        "bytes",
    );
}

#[test]
fn triple_term_refuses_whole_response() {
    use crate::rdf_triple::{TripleObject, TripleValue};
    let triple = TripleValue::new(
        "urn:subject".into(),
        "urn:predicate".into(),
        TripleObject::Iri {
            iri: "urn:object".into(),
        },
    )
    .unwrap();
    refused(
        &Store::open_in_memory().unwrap(),
        Value::Triple(Box::new(triple)),
        "triple-term",
    );
}

#[test]
fn unsupported_kind_refuses_whole_response() {
    let store = Store::open_in_memory().unwrap();
    let error = serialize_bounded(&store, &QueryResult::Graph(vec![]), false, 1000).unwrap_err();
    assert_eq!(error.to_string(), refusal("unsupported-kind").to_string());
}

#[test]
fn positive_cells_preserve_kind_metadata_lexical_content_null_and_duplicates() {
    let store = Store::open_in_memory().unwrap();
    let iri = "https://example.org/same";
    let id = store.intern(iri).unwrap();
    let blank = store.intern("_:alias").unwrap();
    let values = vec![
        Value::Ref(id),
        Value::Str(iri.into()),
        Value::Str("_:alias".into()),
        Value::Ref(blank),
        Value::Ref(blank),
        Value::Str("hello".into()),
        Value::Int(9_007_199_254_740_993),
        Value::Bool(true),
        Value::Float(1.5),
        Value::Typed {
            lexical: "0001".into(),
            datatype: xsd::INTEGER.as_str().into(),
        },
        Value::Typed {
            lexical: "not-an-integer".into(),
            datatype: xsd::INTEGER.as_str().into(),
        },
        Value::Typed {
            lexical: "2026-12-05".into(),
            datatype: xsd::DATE.as_str().into(),
        },
        Value::Typed {
            lexical: "2026-12-05T00:00:00Z".into(),
            datatype: xsd::DATE_TIME.as_str().into(),
        },
        Value::Lang {
            lexical: "hello".into(),
            lang: "en-US".into(),
        },
        Value::Typed {
            lexical: "uninterpreted".into(),
            datatype: "urn:custom:type".into(),
        },
    ];
    let bytes = serialize_bounded(&store, &selected(values), false, MAX_RESPONSE_BYTES).unwrap();
    let output: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(output["contract"], CONTRACT);
    assert_eq!(output["count"], 15);
    let rows = output["rows"].as_array().unwrap();
    assert_eq!(rows[0]["value"], json!({"type":"uri","value":iri}));
    assert_eq!(
        rows[1]["value"],
        json!({"type":"literal","value":iri,"datatype":xsd::STRING.as_str()})
    );
    assert_eq!(rows[2]["value"]["type"], "literal");
    assert_eq!(rows[3], rows[4]);
    assert_eq!(rows[3]["value"], json!({"type":"bnode","value":"alias"}));
    assert_eq!(rows[6]["value"]["value"], "9007199254740993");
    assert_eq!(rows[7]["value"]["datatype"], xsd::BOOLEAN.as_str());
    assert_eq!(rows[8]["value"]["datatype"], xsd::DOUBLE.as_str());
    assert_eq!(rows[9]["value"]["value"], "0001");
    assert_eq!(rows[10]["value"]["value"], "not-an-integer");
    assert_ne!(rows[11]["value"]["datatype"], rows[12]["value"]["datatype"]);
    assert_eq!(rows[13]["value"]["xml:lang"], "en-us");
    assert_eq!(rows[13]["value"]["datatype"], rdf::LANG_STRING.as_str());
    assert_eq!(rows[14]["value"]["datatype"], "urn:custom:type");
    assert!(rows.iter().all(|row| row.as_object().unwrap().contains_key("unbound") && row["unbound"].is_null()));
}

#[test]
fn ask_and_response_limits_and_truncation_are_explicit() {
    let store = Store::open_in_memory().unwrap();
    let result = QueryResult::Ask(true);
    let bytes = serialize_bounded(&store, &result, false, 1000).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
        json!({"contract":CONTRACT,"result_kind":"ask","result":true})
    );
    assert_eq!(
        serialize_bounded(&store, &result, false, bytes.len()).unwrap(),
        bytes
    );
    for limit in [0, bytes.len() - 1] {
        assert!(
            serialize_bounded(&store, &result, false, limit)
                .unwrap_err()
                .to_string()
                .contains("response-limit")
        );
    }
    assert!(
        serialize_bounded(&store, &result, true, 1000)
            .unwrap_err()
            .to_string()
            .contains("truncated")
    );
}

#[test]
fn streamed_select_refuses_before_returning_a_partial_body() {
    let store = Store::open_in_memory().unwrap();
    let result = selected(vec![
        Value::Str("first".into()),
        Value::Str("quoted \" λ".into()),
    ]);
    let bytes = serialize_bounded(&store, &result, false, 1000).unwrap();
    assert_eq!(
        serialize_bounded(&store, &result, false, bytes.len()).unwrap(),
        bytes
    );
    assert!(
        serialize_bounded(&store, &result, false, bytes.len() - 1)
            .unwrap_err()
            .to_string()
            .contains("response-limit")
    );
}

#[test]
fn malformed_columns_and_undeclared_cells_refuse() {
    let store = Store::open_in_memory().unwrap();
    for result in [
        QueryResult::Select {
            variables: vec!["x".into(), "x".into()],
            rows: vec![],
        },
        QueryResult::Select {
            variables: vec!["bad name".into()],
            rows: vec![],
        },
        QueryResult::Select {
            variables: vec![],
            rows: vec![[("extra".into(), Value::Int(1))].into_iter().collect()],
        },
    ] {
        assert!(
            serialize_bounded(&store, &result, false, 1000)
                .unwrap_err()
                .to_string()
                .contains("malformed-result")
        );
    }
}

#[test]
fn strict_opt_in_does_not_change_legacy_negotiation() {
    assert!(accepts(MEDIA_TYPE));
    for accept in [
        "",
        "*/*",
        "application/json",
        "application/sparql-results+json",
        "application/vnd.quipu.rdf-terms.v2+json; charset=utf-8",
        "application/vnd.quipu.rdf-terms.v2+json, application/json",
    ] {
        assert!(!accepts(accept));
    }
    assert!(crate::w3c::negotiate(MEDIA_TYPE).is_none());
}
