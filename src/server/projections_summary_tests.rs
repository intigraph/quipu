//! `POST /projections` `summary` action: the HTTP contract over
//! `Store::summarize_projection`.

use std::sync::Arc;

use axum::extract::State;
use serde_json::{Value as JsonValue, json};

use super::super::projections;

const EX: &str = "http://ex.test/";

fn handle() -> (tempfile::TempDir, super::super::SharedStore) {
    let (dir, h) = super::super::super::tests::pooled_handle(0);
    let col = |name: &str| quipu::config::ProjectionColumnConfig {
        name: name.into(),
        predicate: format!("{EX}{name}"),
        time: false,
        equals: None,
    };
    let def = quipu::config::ProjectionConfig {
        validity: false,
        name: "items".into(),
        key: format!("{EX}status"),
        columns: vec![col("identifier"), col("assignee"), col("blocked_by")],
    };
    {
        let mut store = h.lock();
        quipu::tool_knot(
            &mut store,
            &json!({"turtle": format!(
                "@prefix ex: <{EX}> .
                 ex:a a ex:Item ; ex:status \"open\" ; ex:identifier \"s-1\" ; ex:assignee \"wu\" .
                 ex:b a ex:Item ; ex:status \"open\" ; ex:identifier \"s-2\" ; ex:blocked_by \"s-1\" .
                 ex:c a ex:Item ; ex:status \"closed\" ; ex:identifier \"s-3\" ; ex:assignee \"wu\" ."
            )}),
        )
        .unwrap();
        store.set_projection_defs(vec![def.clone()]);
        store.install_projections(&[def]).unwrap();
    }
    (dir, Arc::new(h))
}

async fn call(s: &super::super::SharedStore, body: JsonValue) -> Result<JsonValue, String> {
    projections(State(s.clone()), axum::Json(body))
        .await
        .map(|a| a.0)
        .map_err(|e| format!("{e:?}"))
}

#[tokio::test]
async fn summary_answers_dimensions_counts_and_certificate_in_one_snapshot() {
    let (_dir, s) = handle();
    let out = call(
        &s,
        json!({"action": "summary", "name": "items",
            "dimensions": ["key", "assignee"],
            "counts": {"ready": {"key": ["open"], "blocked_by": [null]}},
            "certificate": {"class": format!("{EX}Item"), "unique": ["identifier"]}}),
    )
    .await
    .unwrap();
    assert_eq!(out["total"], 3, "{out}");
    assert_eq!(out["counts"]["ready"], 1);
    assert_eq!(out["dimensions"]["key"]["truncated"], false);
    assert_eq!(out["certificate"]["tx"], out["tx"]);
    assert_eq!(out["certificate"]["members_without_key"], 0);
    assert_eq!(out["freshness"]["as_of_tx"], out["tx"]);
    let list = call(&s, json!({"action": "list"})).await.unwrap();
    assert!(
        list["actions"]
            .as_array()
            .unwrap()
            .contains(&json!("summary"))
    );
}

#[tokio::test]
async fn summary_refuses_fields_it_does_not_take() {
    let (_dir, s) = handle();
    for (field, value) in [
        ("graphs", json!(["urn:g"])),
        (
            "since",
            json!({"column": "x", "at": "2026-01-01T00:00:00Z"}),
        ),
        ("group_by", json!("key")),
        ("key_in", json!(["open"])),
    ] {
        let mut body = json!({"action": "summary", "name": "items", "dimensions": ["key"]});
        body[field] = value;
        let err = call(&s, body).await.unwrap_err();
        assert!(err.contains("does not take"), "{field}: {err}");
    }
    for body in [
        json!({"action": "summary", "name": "items", "dimensions": "key"}),
        json!({"action": "summary", "name": "items", "counts": []}),
        json!({"action": "summary", "name": "items", "counts": {"ready": ["open"]}}),
        json!({"action": "summary", "name": "items", "counts": {"ready": {"key": "open"}}}),
        json!({"action": "summary", "name": "nope", "dimensions": ["key"]}),
    ] {
        assert!(call(&s, body.clone()).await.is_err(), "{body}");
    }
}
