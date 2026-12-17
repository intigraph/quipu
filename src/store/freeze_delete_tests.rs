//! The set-based graph delete leaves exactly what the per-row trigger delete
//! leaves — facts, FTS documents, entity documents, substring facts,
//! projection rows, counters and schema — and recognises every DELETE trigger
//! the store ships, so the fast path is the one production takes.

use rusqlite::params;

use super::{delete_graph_rows, plain_delete, recognise};
use crate::config::{ProjectionColumnConfig, ProjectionConfig};
use crate::store::{Datum, Store};
use crate::types::{Op, Value};

const GONE: &str = "urn:test:freeze-delete/gone";
const KEPT: &str = "urn:test:freeze-delete/kept";
const LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const STATUS: &str = "urn:test:status";
const PRIORITY: &str = "urn:test:priority";
const LINK: &str = "urn:test:link";

fn datum(s: &Store, e: &str, a: &str, value: Value, op: Op, at: &str) -> Datum {
    Datum {
        entity: s.intern(e).unwrap(),
        attribute: s.intern(a).unwrap(),
        value,
        valid_from: at.into(),
        valid_to: None,
        op,
    }
}

/// Two graphs sharing entities, with labels (FTS and substring documents),
/// projected attributes, references and retracted history, and every derived
/// index the store can carry.
fn fixture(validity: bool) -> (Store, i64) {
    let mut s = Store::open_in_memory().unwrap();
    s.search_config_mut().keyword = true;
    s.initialize_lexical_index().unwrap();
    s.initialize_substring_index().unwrap();
    let gone = s.graph_create(GONE).unwrap();
    let kept = s.graph_create(KEPT).unwrap();
    s.install_projections(&[ProjectionConfig {
        validity,
        name: "items".into(),
        key: STATUS.into(),
        columns: vec![ProjectionColumnConfig {
            name: "priority".into(),
            predicate: PRIORITY.into(),
            time: false,
            equals: None,
        }],
    }])
    .unwrap();
    for n in 0..60 {
        let e = format!("urn:test:item/{}", n % 20);
        let at = format!("2026-08-01T00:{:02}:{:02}Z", n / 60, n % 60);
        let mut d = vec![
            datum(
                &s,
                &e,
                LABEL,
                Value::Str(format!("needle item {n}")),
                Op::Assert,
                &at,
            ),
            datum(
                &s,
                &e,
                STATUS,
                Value::Str(format!("state-{}", n % 3)),
                Op::Assert,
                &at,
            ),
            datum(&s, &e, PRIORITY, Value::Int(n), Op::Assert, &at),
        ];
        if n % 4 == 0 {
            let other = s
                .intern(&format!("urn:test:item/{}", (n + 1) % 20))
                .unwrap();
            d.push(datum(&s, &e, LINK, Value::Ref(other), Op::Assert, &at));
        }
        let g = if n % 5 == 0 { kept } else { gone };
        s.transact_to_graph(&d, &at, Some("tester"), None, g)
            .unwrap();
        if n >= 20 && n % 3 == 0 {
            let r = datum(
                &s,
                &e,
                STATUS,
                Value::Str(format!("state-{}", n % 3)),
                Op::Retract,
                &at,
            );
            s.transact_to_graph(&[r], &at, Some("tester"), None, g)
                .unwrap();
        }
    }
    while !s.backfill_lexical_batch(10_000).unwrap().complete {}
    while !s.backfill_substring_batch(10_000).unwrap().complete {}
    for n in 0..20 {
        let e = s.lookup(&format!("urn:test:item/{n}")).unwrap().unwrap();
        s.refresh_entity_lexical(e, false).unwrap();
    }
    (s, gone)
}

fn dump(s: &Store, sql: &str) -> Vec<String> {
    let mut stmt = s.conn.prepare(sql).unwrap();
    let cols = stmt.column_count();
    stmt.query_map([], |r| {
        Ok((0..cols)
            .map(|i| format!("{:?}", r.get::<_, rusqlite::types::Value>(i).unwrap()))
            .collect::<Vec<_>>()
            .join("|"))
    })
    .unwrap()
    .collect::<std::result::Result<_, _>>()
    .unwrap()
}

const STATE: &[&str] = &[
    "SELECT rowid, * FROM facts ORDER BY rowid",
    "SELECT rowid, * FROM lexical_fts ORDER BY rowid",
    "SELECT * FROM lexical_progress",
    "SELECT * FROM entity_lexical_documents ORDER BY entity_id, graph_id",
    "SELECT rowid, * FROM substring_fts ORDER BY rowid",
    "SELECT * FROM substring_facts ORDER BY fact_id",
    "SELECT * FROM qp_proj_items ORDER BY g, e",
    "SELECT * FROM search_graph_members ORDER BY g, e",
    "SELECT type, name, sql FROM sqlite_master ORDER BY type, name",
];

fn delete_triggers(s: &Store) -> Vec<(String, String)> {
    s.conn
        .prepare(
            "SELECT name, sql FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'facts' \
             ORDER BY rowid",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<std::result::Result<Vec<(String, String)>, _>>()
        .unwrap()
        .into_iter()
        .filter(|(_, sql)| super::normalise(sql).contains(" DELETE ON "))
        .collect()
}

#[test]
fn the_bulk_path_is_taken_for_every_shipped_delete_trigger() {
    for validity in [false, true] {
        let (s, g) = fixture(validity);
        assert_recognised(&s);
        if validity {
            let version = |graph: i64| -> i64 {
                s.conn
                    .query_row(
                        "SELECT v FROM projection_versions WHERE name = 'items' AND g = ?1",
                        [graph],
                        |row| row.get(0),
                    )
                    .unwrap()
            };
            let kept = s.intern(KEPT).unwrap();
            let before = (version(g), version(kept));
            s.conn.execute_batch("SAVEPOINT t").unwrap();
            assert!(delete_graph_rows(&s.conn, g).unwrap() > 100);
            s.conn.execute_batch("RELEASE t").unwrap();
            // A fallback would increment once per matching fact.
            assert_eq!((version(g), version(kept)), (before.0 + 1, before.1));
        }
    }
}

fn assert_recognised(s: &Store) {
    s.fence_routed_graph("urn:test:freeze-delete/elsewhere", 1, 1)
        .unwrap();
    let triggers = delete_triggers(s);
    let names: Vec<&str> = triggers.iter().map(|(n, _)| n.as_str()).collect();
    for expected in [
        "search_members_delete",
        "substring_delete",
        "lexical_delete",
        "entity_lexical_delete",
        "fluent_fact_delete",
        "quipu_routed_fence_facts_g_delete",
        "qp_proj_items_del",
    ] {
        assert!(
            names.contains(&expected),
            "{expected} missing from {names:?}"
        );
    }
    for (name, sql) in &triggers {
        assert!(
            recognise(name, sql).is_some(),
            "{name} is not recognised, so freeze would fall back to the per-row delete:\n{sql}"
        );
    }
}

#[test]
fn the_bulk_delete_leaves_what_the_per_row_delete_leaves() {
    let (bulk, g) = fixture(false);
    let (per_row, g2) = fixture(false);
    assert_eq!(g, g2);
    let before: Vec<_> = STATE.iter().map(|q| dump(&bulk, q)).collect();
    assert!(before[1].len() > 40 && before[5].len() > 20 && before[6].len() > 5);

    bulk.conn.execute_batch("SAVEPOINT t").unwrap();
    let removed = delete_graph_rows(&bulk.conn, g).unwrap();
    bulk.conn.execute_batch("RELEASE t").unwrap();
    let removed_per_row = plain_delete(&per_row.conn, g).unwrap();
    assert_eq!(removed, removed_per_row);
    assert!(removed > 100, "{removed}");

    for (q, before) in STATE.iter().zip(&before) {
        let (a, b) = (dump(&bulk, q), dump(&per_row, q));
        assert_eq!(a, b, "{q}");
        if !q.contains("sqlite_master") && !q.contains("progress") {
            assert_ne!(&a, before, "{q} should have changed");
        }
    }
    for fts in ["lexical_fts", "substring_fts"] {
        bulk.conn
            .execute(
                &format!("INSERT INTO {fts}({fts}) VALUES ('integrity-check')"),
                [],
            )
            .unwrap();
    }
    // The DELETE triggers keep their relative order, so a later delete fires
    // them as before.
    let order =
        |s: &Store| -> Vec<String> { delete_triggers(s).into_iter().map(|t| t.0).collect() };
    assert_eq!(order(&bulk), order(&per_row));
}

#[test]
fn an_unrecognised_delete_trigger_falls_back_to_the_per_row_delete() {
    let (s, g) = fixture(false);
    s.conn
        .execute_batch(
            "CREATE TABLE audit (fact INTEGER); \
             CREATE TRIGGER audit_delete AFTER DELETE ON facts BEGIN \
             INSERT INTO audit VALUES (OLD.rowid); END;",
        )
        .unwrap();
    let rows: i64 = s
        .conn
        .query_row("SELECT count(*) FROM facts WHERE g = ?1", params![g], |r| {
            r.get(0)
        })
        .unwrap();
    s.conn.execute_batch("SAVEPOINT t").unwrap();
    let removed = delete_graph_rows(&s.conn, g).unwrap();
    s.conn.execute_batch("RELEASE t").unwrap();
    let audited: i64 = s
        .conn
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    assert_eq!(removed as i64, rows);
    assert_eq!(audited, rows, "the unknown trigger fired for every row");
}

#[test]
fn the_guards_still_refuse_for_the_whole_graph() {
    // Routed-graph fence on the graph being deleted.
    let (s, g) = fixture(false);
    s.fence_routed_graph(GONE, 1, 1).unwrap();
    s.conn.execute_batch("SAVEPOINT t").unwrap();
    let err = delete_graph_rows(&s.conn, g).unwrap_err().to_string();
    s.conn.execute_batch("ROLLBACK TO t; RELEASE t").unwrap();
    assert!(err.contains("legacy write refused"), "{err}");
    assert!(plain_delete(&s.conn, g).is_err(), "the trigger refuses too");

    // A fluent immutable record among the graph's entities.
    let (mut s, g) = fixture(false);
    let kind = s.intern("urn:test:fluent-kind").unwrap();
    let e = "urn:test:item/3";
    let typed = datum(
        &s,
        e,
        crate::namespace::RDF_TYPE,
        Value::Ref(kind),
        Op::Assert,
        "2026-08-02T00:00:00Z",
    );
    s.transact_to_graph(&[typed], "2026-08-02T00:00:00Z", None, None, g)
        .unwrap();
    s.conn
        .execute(
            "INSERT INTO fluent_type_codes(id, value) VALUES (?1, ?2)",
            params![kind, Value::Ref(kind).to_bytes()],
        )
        .unwrap();
    s.conn.execute_batch("SAVEPOINT t").unwrap();
    let err = delete_graph_rows(&s.conn, g).unwrap_err().to_string();
    s.conn.execute_batch("ROLLBACK TO t; RELEASE t").unwrap();
    assert!(
        err.contains("fluent immutable record cannot be deleted"),
        "{err}"
    );
    assert!(plain_delete(&s.conn, g).is_err(), "the trigger refuses too");
}
