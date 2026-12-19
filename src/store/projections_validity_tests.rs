//! Projection validity tokens: pages read at different transactions splice
//! only when no write could have changed the rows they cover.

use serde_json::{Value as JsonValue, json};

use super::{ProjectionRows, RowsAfter};
use crate::Store;
use crate::config::{ProjectionColumnConfig, ProjectionConfig};
use crate::types::Value;

const EX: &str = "http://ex.test/";
const G1: &str = "http://ex.test/g/one";
const G2: &str = "http://ex.test/g/two";

fn def(validity: bool) -> ProjectionConfig {
    ProjectionConfig {
        validity,
        name: "items".into(),
        key: format!("{EX}status"),
        columns: vec![ProjectionColumnConfig {
            name: "priority".into(),
            predicate: format!("{EX}priority"),
            time: false,
            equals: None,
        }],
    }
}

fn knot(store: &mut Store, graph: &str, ttl: &str) {
    crate::tool_knot(
        store,
        &json!({"turtle": format!("@prefix ex: <{EX}> . {ttl}"),
                "graph": graph, "timestamp": "2026-12-17T00:00:00Z"}),
    )
    .unwrap();
}

fn seeded(validity: bool) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.graph_create(G1).unwrap();
    store.graph_create(G2).unwrap();
    knot(
        &mut store,
        G1,
        r#"ex:a ex:status "open" ; ex:priority 1 .
           ex:b ex:status "open" ; ex:priority 2 .
           ex:c ex:status "open" ; ex:priority 3 ."#,
    );
    knot(&mut store, G2, r#"ex:z ex:status "open" ; ex:priority 1 ."#);
    store.install_projections(&[def(validity)]).unwrap();
    store
}

fn page(store: &Store, graph: &str, after: Option<&JsonValue>, limit: usize) -> JsonValue {
    let after = after.map(|a| RowsAfter {
        entity: a["entity"].as_str().unwrap(),
        graph: a["graph"].as_str().unwrap(),
    });
    store
        .projection_rows(
            &def(store_validity(store)),
            &ProjectionRows {
                graph,
                after,
                limit,
                ..Default::default()
            },
        )
        .unwrap()
}

/// Whether the installed declaration is the validity one.
fn store_validity(store: &Store) -> bool {
    store
        .installed_projections()
        .unwrap()
        .iter()
        .any(|p| p["def_hash"] == json!(super::def_hash(&def(true))))
}

fn token(store: &Store, graph: &str) -> JsonValue {
    store
        .projection_validity(&def(store_validity(store)), graph, &[])
        .unwrap()["validity"]
        .clone()
}

#[test]
fn off_by_default_reports_no_token_and_keeps_the_existing_hash() {
    let store = seeded(false);
    let p = page(&store, G1, None, 0);
    assert!(p.get("validity").is_none(), "{p}");
    assert_eq!(token(&store, G1), JsonValue::Null);
    // The flag defaults off, and off leaves the definition hash unchanged, so
    // an existing install is not rebuilt by this field existing.
    let parsed: ProjectionConfig = toml::from_str(&format!(
        "name = \"items\"\nkey = \"{EX}status\"\n[[columns]]\nname = \"priority\"\npredicate = \"{EX}priority\"\n"
    ))
    .unwrap();
    assert!(!parsed.validity);
    assert_ne!(super::def_hash(&def(true)), super::def_hash(&def(false)));
    let tables: i64 = store
        .conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'projection_versions'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 0, "no counter table without the flag");
}

#[test]
fn pages_across_an_unrelated_write_splice_to_the_full_listing() {
    let mut store = seeded(true);
    let first = page(&store, G1, None, 2);
    assert_eq!(first["truncated"], true);
    let t1 = first["tx"].as_i64().unwrap();
    // The store moves on: an unprojected predicate in the same graph, and a
    // projected one in another graph.
    knot(&mut store, G1, r#"ex:a ex:note "unrelated" ."#);
    knot(&mut store, G2, r#"ex:y ex:status "open" ."#);
    let second = page(&store, G1, Some(&first["next_after"]), 2);
    assert!(
        second["tx"].as_i64().unwrap() > t1,
        "the store moved: {second}"
    );
    assert_eq!(first["validity"], second["validity"], "{first} {second}");
    let mut spliced = first["rows"].as_array().unwrap().clone();
    spliced.extend(second["rows"].as_array().unwrap().iter().cloned());
    assert_eq!(json!(spliced), page(&store, G1, None, 0)["rows"]);
}

#[test]
fn a_projected_write_changes_only_its_graphs_token() {
    let mut store = seeded(true);
    let (g1, g2) = (token(&store, G1), token(&store, G2));
    assert!(g1.is_string(), "{g1}");
    knot(&mut store, G1, r#"ex:b ex:priority 9 ."#);
    assert_ne!(token(&store, G1), g1);
    assert_eq!(token(&store, G2), g2);
    // The multi-graph token covers each graph it names.
    let both =
        |s: &Store| s.projection_validity(&def(true), "", &[G1, G2]).unwrap()["validity"].clone();
    let before = both(&store);
    knot(&mut store, G2, r#"ex:z ex:priority 5 ."#);
    assert_ne!(both(&store), before);
}

#[test]
fn a_retraction_changes_the_token() {
    let mut store = seeded(true);
    let before = token(&store, crate::schema::ROOT_GRAPH_IRI);
    knot(&mut store, "", r#"ex:r ex:status "open" ."#);
    let after_assert = token(&store, crate::schema::ROOT_GRAPH_IRI);
    assert_ne!(after_assert, before);
    let r = store.lookup(&format!("{EX}r")).unwrap().unwrap();
    let st = store.lookup(&format!("{EX}status")).unwrap().unwrap();
    store
        .retract_triples(
            r,
            Some(st),
            Some(&Value::Str("open".into())),
            "2026-12-17T01:00:00Z",
            None,
            false,
            None,
        )
        .unwrap();
    assert_ne!(token(&store, crate::schema::ROOT_GRAPH_IRI), after_assert);
}

#[test]
fn a_rebuild_or_a_toggle_starts_a_new_epoch() {
    let store = seeded(true);
    let t0 = token(&store, G1);
    store.rebuild_projection(&def(true)).unwrap();
    let t1 = token(&store, G1);
    assert_ne!(t1, t0, "same facts, new build: no proof across it");
    // Off then on again: writes while off bumped nothing, so the toggle must.
    let off = store.install_projections(&[def(false)]).unwrap();
    assert_eq!(off[0].action, "built");
    let on = store.install_projections(&[def(true)]).unwrap();
    assert_eq!(on[0].action, "built");
    assert_ne!(token(&store, G1), t1);
}

#[test]
fn an_unknown_graph_is_zero_until_its_first_projected_write() {
    let mut store = seeded(true);
    let later = "http://ex.test/g/later";
    let before = token(&store, later);
    assert!(before.as_str().unwrap().ends_with(".0"), "{before}");
    store.graph_create(later).unwrap();
    knot(&mut store, later, r#"ex:n ex:status "open" ."#);
    assert_ne!(token(&store, later), before);
}

#[test]
fn a_refused_write_leaves_the_token_unchanged() {
    let mut store = seeded(true);
    let before = token(&store, "");
    let shapes = format!(
        "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <{EX}> .
         ex:S a sh:NodeShape ; sh:targetSubjectsOf ex:status ;
             sh:property [ sh:path ex:priority ; sh:maxCount 1 ] ."
    );
    let refused = crate::tool_knot(
        &mut store,
        &json!({"turtle": format!("@prefix ex: <{EX}> . ex:g ex:status \"open\" ; ex:priority 1, 2 ."),
                "shapes": shapes, "timestamp": "2026-12-17T00:00:00Z"}),
    );
    let refused = match refused {
        Err(_) => true,
        Ok(r) => r["conforms"] == json!(false),
    };
    assert!(refused, "the control write must be refused");
    assert_eq!(token(&store, ""), before);
}

#[test]
fn the_check_refuses_an_uninstalled_declaration() {
    let store = seeded(false);
    let err = store.projection_validity(&def(true), G1, &[]).unwrap_err();
    assert!(err.to_string().contains("not installed"), "{err}");
}

#[test]
fn aggregates_and_rows_share_the_selected_graphs_watermark() {
    use super::{GroupBy, ProjectionAggregate};

    let mut store = seeded(true);
    let read = |s: &Store, graphs: &[&str]| {
        let rows = s
            .projection_rows(
                &def(true),
                &ProjectionRows {
                    graphs,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(rows["validity"].is_string());
        for dims in [
            &[][..],
            &[GroupBy::Column("priority")],
            &[GroupBy::Column("key"), GroupBy::Column("priority")],
        ] {
            let aggregate = s
                .aggregate_projection(
                    &def(true),
                    &ProjectionAggregate {
                        graphs,
                        group_by: dims,
                        ..Default::default()
                    },
                )
                .unwrap();
            assert_eq!(aggregate["validity"], rows["validity"]);
        }
        rows["validity"].clone()
    };
    let both = read(&store, &[G1, G2]);
    let one = read(&store, &[G1]);
    knot(&mut store, G1, r#"ex:a ex:note "other" ."#);
    assert_eq!(read(&store, &[G1, G2]), both);
    knot(&mut store, G2, r#"ex:z ex:priority 9 ."#);
    assert_ne!(read(&store, &[G1, G2]), both);
    assert_eq!(read(&store, &[G1]), one);
}

#[test]
fn empty_aggregates_require_evidence_too() {
    let graph = "http://ex.test/g/unknown";
    let q = super::ProjectionAggregate {
        graph,
        ..Default::default()
    };
    let off = seeded(false).aggregate_projection(&def(false), &q).unwrap();
    assert!(off.get("validity").is_none());
    let store = seeded(true);
    let aggregate = || store.aggregate_projection(&def(true), &q).unwrap();
    let empty = aggregate();
    assert_eq!(empty["total"], 0);
    assert!(empty["validity"].is_string());
    assert_eq!(empty["validity"], page(&store, graph, None, 0)["validity"]);
    store
        .conn
        .execute("DELETE FROM projection_versions WHERE g = -1", [])
        .unwrap();
    assert!(aggregate().get("validity").is_none());
    store
        .conn
        .execute("DROP TABLE projection_versions", [])
        .unwrap();
    assert!(aggregate().get("validity").is_none());
}

#[test]
fn missing_graph_counter_cannot_replay_an_earlier_token() {
    for reinstall in [false, true] {
        let mut store = seeded(true);
        let initial = token(&store, G1);
        assert!(initial.is_string());
        knot(&mut store, G1, r#"ex:d ex:status "open" ."#);
        let changed = token(&store, G1);
        assert_ne!(changed, initial);
        let g = store.lookup(G1).unwrap().unwrap();
        assert_eq!(
            store
                .conn
                .execute(
                    "DELETE FROM projection_versions WHERE name = 'items' AND g = ?1",
                    [g],
                )
                .unwrap(),
            1
        );
        let check = |s: &Store, total: i64| {
            let rows = page(s, G1, None, 0);
            let agg = s
                .aggregate_projection(
                    &def(true),
                    &super::ProjectionAggregate {
                        graph: G1,
                        ..Default::default()
                    },
                )
                .unwrap();
            assert_eq!(agg["total"], total);
            assert_eq!(rows["validity"], agg["validity"]);
            assert_eq!(rows["validity"], token(s, G1));
            rows["validity"].clone()
        };
        assert_eq!(check(&store, 4), JsonValue::Null);
        assert!(
            store
                .projection_validity(&def(true), "", &[G2, G1])
                .unwrap()["validity"]
                .is_null()
        );
        if reinstall {
            store.install_projections(&[def(true)]).unwrap();
        } else {
            knot(&mut store, G1, r#"ex:e ex:status "open" ."#);
        }
        let recovered = check(&store, if reinstall { 4 } else { 5 });
        assert!(recovered.is_string());
        assert_ne!(recovered, initial);
        assert_ne!(recovered, changed);
    }
}

#[test]
fn install_seeds_populated_graphs_and_repairs_lost_epochs() {
    let store = seeded(true);
    let count = || {
        store
            .conn
            .query_row(
                "SELECT count(*) FROM projection_versions WHERE name = 'items' AND g >= 0",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert_eq!(count(), 2);
    let mut prior = token(&store, G1);
    store.install_projections(&[def(true)]).unwrap();
    assert_eq!(token(&store, G1), prior);
    for sql in [
        "DELETE FROM projection_versions WHERE g = -1",
        "DROP TABLE projection_versions",
    ] {
        store.conn.execute(sql, []).unwrap();
        assert!(token(&store, G1).is_null());
        store.install_projections(&[def(true)]).unwrap();
        assert_eq!(count(), 2);
        let repaired = token(&store, G1);
        assert!(repaired.is_string());
        assert_ne!(repaired, prior);
        prior = repaired;
    }
}
