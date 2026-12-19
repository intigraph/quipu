//! A project summary answers every dimension, named count and certificate
//! from one snapshot, and its counts match the per-dimension aggregates.

use serde_json::{Value as JsonValue, json};

use super::{GroupBy, ProjectionAggregate, ProjectionCertificate, ProjectionSummary, SummaryCount};
use crate::Store;
use crate::config::{ProjectionColumnConfig, ProjectionConfig};

const EX: &str = "http://ex.test/";

fn col(name: &str) -> ProjectionColumnConfig {
    ProjectionColumnConfig {
        name: name.into(),
        predicate: format!("{EX}{name}"),
        time: false,
        equals: None,
    }
}

fn def() -> ProjectionConfig {
    ProjectionConfig {
        validity: false,
        name: "items".into(),
        key: format!("{EX}status"),
        columns: ["identifier", "kind", "priority", "assignee", "blocked_by"]
            .into_iter()
            .map(col)
            .collect(),
    }
}

fn knot(store: &mut Store, ttl: &str) {
    crate::tool_knot(
        store,
        &json!({"turtle": format!("@prefix ex: <{EX}> . {ttl}"),
                "timestamp": "2026-11-11T00:00:00Z"}),
    )
    .unwrap();
}

const BOARD: &str = r#"
    ex:a a ex:Item ; ex:status "open" ; ex:identifier "s-1" ; ex:kind "task" ;
         ex:priority "1" ; ex:assignee "ann" .
    ex:b a ex:Item ; ex:status "open" ; ex:identifier "s-2" ; ex:kind "bug" ;
         ex:priority "2" ; ex:blocked_by "s-1" .
    ex:c a ex:Item ; ex:status "closed" ; ex:identifier "s-3" ; ex:kind "task" ;
         ex:priority "1" ; ex:assignee "ann" .
    ex:d a ex:Item ; ex:status "open" ; ex:identifier "s-4" ; ex:kind "task" .
"#;

fn board() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    knot(&mut store, BOARD);
    store.install_projections(&[def()]).unwrap();
    store
}

const DIMS: &[&str] = &["key", "kind", "priority", "assignee"];
const OPEN: &[JsonValue] = &[JsonValue::Null];

fn ready_filters(open: &[JsonValue]) -> Vec<(&str, &[JsonValue])> {
    vec![("key", open), ("blocked_by", OPEN)]
}

fn summary(store: &Store, cert: Option<ProjectionCertificate<'_>>) -> JsonValue {
    let open = [json!("open")];
    let counts = [("ready", ready_filters(&open))];
    store
        .summarize_projection(
            &def(),
            &ProjectionSummary {
                dimensions: DIMS,
                counts: &counts,
                certificate: cert,
                ..Default::default()
            },
        )
        .unwrap()
}

fn group_n(dim: &JsonValue, value: &JsonValue) -> i64 {
    dim["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| &g["value"] == value)
        .map_or(0, |g| g["n"].as_i64().unwrap())
}

#[test]
fn a_summary_counts_every_dimension_and_the_ready_count() {
    let out = summary(&board(), None);
    assert_eq!(out["total"], 4, "{out}");
    let d = &out["dimensions"];
    assert_eq!(group_n(&d["key"], &json!("open")), 3);
    assert_eq!(group_n(&d["key"], &json!("closed")), 1);
    assert_eq!(group_n(&d["kind"], &json!("task")), 3);
    assert_eq!(group_n(&d["priority"], &JsonValue::Null), 1);
    assert_eq!(group_n(&d["assignee"], &json!("ann")), 2);
    assert_eq!(group_n(&d["assignee"], &JsonValue::Null), 2);
    // Open and not blocked: s-1 and s-4.
    assert_eq!(out["counts"]["ready"], 2);
    // Every untruncated dimension partitions the same total.
    for dim in DIMS {
        let groups = d[*dim]["groups"].as_array().unwrap();
        let sum: i64 = groups.iter().map(|g| g["n"].as_i64().unwrap()).sum();
        assert_eq!(sum, 4, "dimension {dim} sums to the total");
        assert_eq!(d[*dim]["truncated"], false);
    }
}

#[test]
fn a_summary_states_its_freshness_and_matches_the_aggregates() {
    let store = board();
    let out = summary(&store, None);
    let f = &out["freshness"];
    assert_eq!(f["maintained"], "in-write-transaction");
    assert_eq!(f["snapshot"], "single");
    assert_eq!(f["cached"], false);
    assert_eq!(f["as_of_tx"], out["tx"]);
    assert!(f["as_of"].is_string(), "{f}");
    // Parity with one aggregate per dimension at the same tx.
    for dim in DIMS {
        let a = store
            .aggregate_projection(
                &def(),
                &ProjectionAggregate {
                    group_by: &[GroupBy::Column(dim)],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(a["tx"], out["tx"]);
        assert_eq!(a["groups"], out["dimensions"][*dim]["groups"], "{dim}");
    }
}

#[test]
fn a_write_moves_the_summary_without_any_rebuild() {
    let mut store = board();
    let before = summary(&store, None);
    knot(
        &mut store,
        r#"ex:e a ex:Item ; ex:status "open" ; ex:identifier "s-5" ."#,
    );
    let after = summary(&store, None);
    assert_eq!(after["total"], 5);
    assert_eq!(after["counts"]["ready"], 3);
    assert_ne!(after["tx"], before["tx"]);
}

#[test]
fn a_certified_summary_shares_the_snapshot_and_counts_anomalies() {
    let mut store = board();
    // A duplicate identifier and an item with no status.
    knot(
        &mut store,
        r#"ex:x a ex:Item ; ex:status "open" ; ex:identifier "s-1" .
           ex:y a ex:Item ; ex:identifier "s-9" ."#,
    );
    let class = format!("{EX}Item");
    let out = summary(
        &store,
        Some(ProjectionCertificate {
            class: &class,
            unique: &["identifier"],
        }),
    );
    let c = &out["certificate"];
    assert_eq!(c["tx"], out["tx"]);
    assert_eq!(c["members_without_key"], 1);
    assert_eq!(c["unique"]["identifier"]["duplicated"], 2);
}

#[test]
fn an_uninstalled_projection_refuses_instead_of_answering() {
    let mut store = Store::open_in_memory().unwrap();
    knot(&mut store, BOARD);
    let err = store
        .summarize_projection(
            &def(),
            &ProjectionSummary {
                dimensions: &["kind"],
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(!err.to_string().is_empty());
}

#[test]
fn malformed_summaries_are_refused() {
    let store = board();
    let open = [json!("open")];
    let run = |dims: &[&str], counts: &[SummaryCount<'_>], base| {
        store
            .summarize_projection(
                &def(),
                &ProjectionSummary {
                    dimensions: dims,
                    counts,
                    filters: base,
                    ..Default::default()
                },
            )
            .unwrap_err()
            .to_string()
    };
    let nine = ["key"; 9];
    assert!(run(&nine, &[], &[]).contains("at most 8 dimensions"));
    assert!(run(&["kind", "kind"], &[], &[]).contains("listed twice"));
    assert!(run(&[], &[], &[]).contains("at least one"));
    assert!(run(&["nope"], &[], &[]).contains("nope"));
    assert!(run(&[], &[("Bad-Name", ready_filters(&open))], &[]).contains("count name"));
    assert!(run(&[], &[("ready", vec![])], &[]).contains("needs a where"));
    let base: &[(&str, &[JsonValue])] = &[("key", &open)];
    assert!(run(&[], &[("ready", ready_filters(&open))], base).contains("already filters"));
    let many: Vec<SummaryCount<'_>> = ["a", "b", "c", "d", "e", "f", "g", "h", "i"]
        .into_iter()
        .map(|n| (n, ready_filters(&open)))
        .collect();
    assert!(run(&[], &many, &[]).contains("at most 8 counts"));
}
