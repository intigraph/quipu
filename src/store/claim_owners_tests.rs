//! Co-owner claims, differentially against the former one-row-per-owner layout.
use super::LEGACY_ROWS;
use crate::episode::{Episode, ingest_episode};
use crate::store::AsOf;
use crate::{Fact, Store, Value};
use serde_json::json;
use std::collections::BTreeSet;

const TIMES: [&str; 10] = [
    "2026-12-01T00:00:01Z",
    "2026-12-01T00:00:02Z",
    "2026-12-01T00:00:03Z",
    "2026-12-01T00:00:04Z",
    "2026-12-01T00:00:05Z",
    "2026-12-01T00:00:06Z",
    "2026-12-01T00:00:07Z",
    "2026-12-01T00:00:08Z",
    "2026-12-01T00:00:09Z",
    "2026-12-01T00:00:10Z",
];

fn delivery(name: &str, description: &str, snapshot: bool) -> Episode {
    serde_json::from_value(json!({
        "name": name, "episode_body": format!("delivery {name}"), "source": "github:test",
        "replace_snapshot": snapshot,
        "nodes": [{"name": "example.repo", "type": "Thing", "description": description},
                  {"name": format!("example.run.{name}"), "type": "Thing"}],
        "edges": [{"source": format!("example.run.{name}"), "target": "example.repo",
                   "relation": "relatesTo"}]
    }))
    .unwrap()
}

enum Step {
    Post(&'static str, &'static str, bool),
    RetractEpisode(&'static str),
    RetractSource(&'static str),
}

/// Re-sent unchanged values, a changed description that moves every owner's
/// copy of the old text to its episode, a co-owned changed value whose owners
/// retract in turn, and a snapshot that leaves.
const SCENARIO: [Step; 10] = [
    Step::Post("d1", "v1", false),
    Step::Post("d2", "v1", false),
    Step::Post("d3", "v1", false),
    Step::Post("snap", "v1", true),
    Step::Post("d4", "v2", false),
    Step::Post("d5", "v2", false),
    Step::RetractEpisode("d4"),
    Step::RetractSource("episode:d5"),
    Step::Post("d6", "v2", false),
    Step::RetractEpisode("snap"),
];

fn apply(store: &mut Store, step: &Step, at: &str) {
    let ns = store.base_ns().to_string();
    match step {
        Step::Post(name, description, snapshot) => {
            ingest_episode(store, &delivery(name, description, *snapshot), at, &ns).unwrap();
        }
        Step::RetractEpisode(name) => {
            store.retract_episode(name, at, None).unwrap();
        }
        Step::RetractSource(source) => {
            let request = json!({"source": source, "repair": "test", "timestamp": at});
            let plan = crate::tool_retract_source(store, &request).unwrap();
            let mut apply = request.clone();
            apply["apply"] = json!(true);
            apply["expect"] = plan["planned"].clone();
            crate::tool_retract_source(store, &apply).unwrap();
        }
    }
}

type Key = (String, String, String);

fn key(store: &Store, f: &Fact) -> Key {
    let value = match &f.value {
        Value::Ref(id) => store.resolve(*id).unwrap(),
        other => format!("{other:?}"),
    };
    (
        store.resolve(f.entity).unwrap(),
        store.resolve(f.attribute).unwrap(),
        value,
    )
}

/// ROOT as of `valid_at`, or its current (open) statements when `None`.
fn visible(store: &Store, valid_at: Option<&str>) -> BTreeSet<Key> {
    let facts = match valid_at {
        Some(at) => store
            .facts_as_of(&AsOf {
                tx: None,
                valid_at: Some(at.to_owned()),
            })
            .unwrap(),
        None => {
            let mut stmt = store
                .conn
                .prepare(
                    "SELECT e, a, v, tx, valid_from, valid_to, op FROM facts \
                     WHERE g = 0 AND op = 1 AND valid_to IS NULL",
                )
                .unwrap();
            Store::collect_facts(&mut stmt, []).unwrap()
        }
    };
    facts.iter().map(|f| key(store, f)).collect()
}

fn repo(store: &Store) -> i64 {
    let iri = format!("{}example.repo", store.base_ns());
    store.lookup(&iri).unwrap().unwrap()
}

/// One history row: `(attribute, value, valid_from, valid_to, op)`.
type Row = (String, String, String, Option<String>, i32);
/// Validity intervals per `(attribute, value)`.
type Validity = std::collections::BTreeMap<(String, String), Vec<(String, Option<String>)>>;

fn history(store: &Store) -> Vec<Row> {
    let mut rows: Vec<_> = store
        .entity_history(repo(store))
        .unwrap()
        .iter()
        .map(|f| {
            let (_, a, v) = key(store, f);
            (a, v, f.valid_from.clone(), f.valid_to.clone(), f.op as i32)
        })
        .collect();
    rows.sort();
    rows
}

/// Per `(attribute, value)`, the union of its assertions' validity intervals.
fn validity(history: &[Row]) -> Validity {
    let mut by_value = std::collections::BTreeMap::<_, Vec<(String, Option<String>)>>::new();
    for (a, v, from, to, op) in history {
        if *op == 1 {
            by_value
                .entry((a.clone(), v.clone()))
                .or_default()
                .push((from.clone(), to.clone()));
        }
    }
    for spans in by_value.values_mut() {
        spans.sort();
        let mut merged: Vec<(String, Option<String>)> = Vec::new();
        for (from, to) in spans.drain(..) {
            match merged.last_mut() {
                Some((_, end)) if end.as_ref().is_none_or(|e| *e >= from) => {
                    if end.is_some() && to.as_ref().is_none_or(|t| Some(t) > end.as_ref()) {
                        *end = to;
                    }
                }
                _ => merged.push((from, to)),
            }
        }
        *spans = merged;
    }
    by_value
}

fn current_rows(store: &Store) -> i64 {
    store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM facts WHERE e=?1 AND op=1 AND valid_to IS NULL",
            [repo(store)],
            |r| r.get(0),
        )
        .unwrap()
}

fn store(legacy: bool) -> Store {
    LEGACY_ROWS.with(|flag| flag.set(legacy));
    Store::open_in_memory_test_ns().unwrap()
}

fn run(store: &mut Store, legacy: bool, step: usize) {
    LEGACY_ROWS.with(|flag| flag.set(legacy));
    apply(store, &SCENARIO[step], TIMES[step]);
    LEGACY_ROWS.with(|flag| flag.set(false));
}

#[test]
fn co_owners_match_the_former_layout_except_for_dropped_rows() {
    let mut new = store(false);
    let mut old = store(true);
    for step in 0..SCENARIO.len() {
        run(&mut new, false, step);
        run(&mut old, true, step);
        assert_eq!(
            visible(&new, None),
            visible(&old, None),
            "current, step {step}"
        );
        for at in &TIMES[..=step] {
            assert_eq!(
                visible(&new, Some(at)),
                visible(&old, Some(at)),
                "valid_at {at}, step {step}"
            );
        }
        // History differs only by the re-assertion rows no longer written.
        let (new_history, mut old_history) = (history(&new), history(&old));
        for row in &new_history {
            let i = old_history
                .iter()
                .position(|r| r == row)
                .unwrap_or_else(|| panic!("row {row:?} is not in the former history, step {step}"));
            old_history.remove(i);
        }
        // Dropped rows are a co-owner's own assertion and its closing record:
        // the value itself is still in the new history.
        for dropped in &old_history {
            assert!(
                new_history
                    .iter()
                    .any(|r| r.0 == dropped.0 && r.1 == dropped.1),
                "a whole value vanished from history, step {step}: {dropped:?}"
            );
        }
        // Every value, changed or not, was valid over exactly the same time.
        assert_eq!(
            validity(&history(&new)),
            validity(&history(&old)),
            "step {step}"
        );
    }
}

#[test]
fn identical_deliveries_keep_one_current_row_per_value() {
    for (legacy, per_value) in [(true, 5), (false, 1)] {
        let mut s = store(legacy);
        for (n, at) in TIMES.iter().take(5).enumerate() {
            LEGACY_ROWS.with(|flag| flag.set(legacy));
            let ns = s.base_ns().to_string();
            ingest_episode(&mut s, &delivery(&format!("d{n}"), "v1", false), at, &ns).unwrap();
        }
        LEGACY_ROWS.with(|flag| flag.set(false));
        // label, type and comment are re-sent unchanged; each delivery adds
        // its own distinct prov:wasGeneratedBy.
        assert_eq!(current_rows(&s), 3 * per_value + 5, "legacy={legacy}");
    }
}

#[test]
fn the_heir_keeps_its_own_transaction_and_validity() {
    let mut s = store(false);
    let ns = s.base_ns().to_string();
    let (first, _) = ingest_episode(&mut s, &delivery("d1", "v1", false), TIMES[0], &ns).unwrap();
    let (second, _) = ingest_episode(&mut s, &delivery("d2", "v1", false), TIMES[1], &ns).unwrap();
    let owners: i64 = s
        .conn
        .query_row(
            "SELECT COUNT(*) FROM claim_owners WHERE tx=?1",
            [second],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(owners, 3, "label, type and comment");
    s.retract_episode("d1", TIMES[2], None).unwrap();
    let rows: Vec<(i64, String)> = s
        .conn
        .prepare(
            "SELECT tx, valid_from FROM facts f WHERE e=?1 AND op=1 AND valid_to IS NULL \
             AND a <> (SELECT id FROM terms WHERE iri LIKE '%wasGeneratedBy')",
        )
        .unwrap()
        .query_map([repo(&s)], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(
        rows.iter()
            .all(|(tx, from)| *tx == second && from == TIMES[1]),
        "{rows:?}"
    );
    assert_ne!(first, second);
    let left: i64 = s
        .conn
        .query_row(
            "SELECT COUNT(*) FROM claim_owners WHERE retracted_tx IS NULL OR valid_to IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        left, 0,
        "the heir moved into facts, and only that is recorded"
    );
}

/// A co-owner older than another owner's own row takes over although that row
/// is still current: it would otherwise lapse, and go with that row's owner.
#[test]
fn a_co_owner_outlives_the_owner_of_a_later_row() {
    let mut s = store(false);
    let (e, a) = (s.intern("urn:e").unwrap(), s.intern("urn:p").unwrap());
    let mut write = |source: &str, step: usize, op: crate::Op| {
        let claim = crate::Datum {
            entity: e,
            attribute: a,
            value: Value::Str("v1".into()),
            valid_from: TIMES[step].into(),
            valid_to: None,
            op,
        };
        s.transact_to_graph_scoped(&[claim], TIMES[step], None, Some(source), 0, Some(source))
            .unwrap();
        !visible(&s, None).is_empty()
    };
    // Only episodes become co-owners: the producer holds a row of its own.
    for (step, owner) in ["episode:d1", "episode:d2", "producer:s"]
        .iter()
        .enumerate()
    {
        assert!(write(owner, step, crate::Op::Assert));
    }
    assert!(write("episode:d1", 3, crate::Op::Retract));
    assert!(write("producer:s", 4, crate::Op::Retract), "d2 holds it");
    assert!(!write("episode:d2", 5, crate::Op::Retract));
}

#[test]
fn a_full_close_ends_co_ownership_and_a_later_assertion_does_not_revive_it() {
    let mut s = store(false);
    let ns = s.base_ns().to_string();
    ingest_episode(&mut s, &delivery("d1", "v1", false), TIMES[0], &ns).unwrap();
    ingest_episode(&mut s, &delivery("d2", "v1", false), TIMES[1], &ns).unwrap();
    let e = repo(&s);
    let comment = s
        .lookup(&format!("{}comment", crate::namespace::RDFS))
        .unwrap()
        .unwrap();
    // An unscoped retraction closes every owner of the value.
    s.transact(
        &[crate::Datum {
            entity: e,
            attribute: comment,
            value: Value::Str("v1".into()),
            valid_from: TIMES[2].into(),
            valid_to: None,
            op: crate::Op::Retract,
        }],
        TIMES[2],
        None,
        Some("repair:test"),
    )
    .unwrap();
    assert!(!visible(&s, None).iter().any(|k| k.2.contains("v1")));
    // A new owner opens a fresh row; d2's closed claim stays closed.
    ingest_episode(&mut s, &delivery("d3", "v1", false), TIMES[3], &ns).unwrap();
    s.retract_episode("d3", TIMES[4], None).unwrap();
    assert!(!visible(&s, None).iter().any(|k| k.2.contains("v1")));
}

const COMPACTION: &str = include_str!("../../scripts/claim-owners/compaction.sql");

fn compact(store: &Store, apply: bool) -> i64 {
    let (dry, rest) = COMPACTION.split_once("-- @apply").unwrap();
    let start = dry.find("SELECT COUNT").unwrap();
    let candidates = store
        .conn
        .query_row(&dry[start..], [], |r| r.get(0))
        .unwrap();
    if apply {
        store
            .conn
            .execute_batch(&format!("BEGIN;{rest}COMMIT;"))
            .unwrap();
    }
    candidates
}

#[test]
fn the_proposed_compaction_reaches_the_new_layout() {
    // Former layout for the re-sent deliveries, then compacted, then the rest
    // of the scenario on the new write path: same reads as never having them.
    let mut new = store(false);
    let mut old = store(true);
    let posts = 4;
    for step in 0..posts {
        run(&mut new, false, step);
        run(&mut old, true, step);
    }
    assert_eq!(
        compact(&new, false),
        0,
        "the new layout has nothing to compact"
    );
    // d2, d3 and snap each duplicate the repo's label, type and comment.
    assert_eq!(compact(&old, true), 9);
    assert_eq!(compact(&old, false), 0, "compaction is idempotent");
    assert_eq!(current_rows(&old), current_rows(&new));
    for step in posts..SCENARIO.len() {
        run(&mut new, false, step);
        run(&mut old, false, step);
        assert_eq!(
            visible(&new, None),
            visible(&old, None),
            "current, step {step}"
        );
        for at in &TIMES[..=step] {
            assert_eq!(
                visible(&new, Some(at)),
                visible(&old, Some(at)),
                "{at}, step {step}"
            );
        }
    }
}

#[test]
fn named_graph_deliveries_keep_one_row_and_survive_a_scoped_repair() {
    const GRAPH: &str = "https://example.test/operational/github";
    let mut s = store(false);
    let g = s.graph_create(GRAPH).unwrap();
    let ns = s.base_ns().to_string();
    for (n, at) in TIMES.iter().take(5).enumerate() {
        let mut episode = serde_json::to_value(json!({
            "name": format!("g{n}"), "graph": GRAPH, "source": "github:test",
            "nodes": [{"name": "example.repo", "type": "Thing", "description": "v1"}]
        }))
        .unwrap();
        episode["episode_body"] = json!(format!("delivery {n}"));
        let episode: Episode = serde_json::from_value(episode).unwrap();
        ingest_episode(&mut s, &episode, at, &ns).unwrap();
    }
    let e = repo(&s);
    let rows = |s: &Store| -> i64 {
        s.conn
            .query_row(
                "SELECT COUNT(*) FROM facts WHERE e=?1 AND g=?2 AND op=1 AND valid_to IS NULL \
                 AND a NOT IN (SELECT id FROM terms WHERE iri LIKE '%wasGeneratedBy')",
                [e, g],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(rows(&s), 3, "label, type and comment, once each");
    let request = json!({"source": "episode:g0", "graph": GRAPH, "repair": "test"});
    let plan = crate::tool_retract_source(&mut s, &request).unwrap();
    let mut apply = request.clone();
    apply["apply"] = json!(true);
    apply["expect"] = plan["planned"].clone();
    crate::tool_retract_source(&mut s, &apply).unwrap();
    assert_eq!(rows(&s), 3, "g1 inherits every value g0 owned");
    let owners: i64 = s
        .conn
        .query_row(
            "SELECT COUNT(*) FROM claim_owners WHERE g=?1 AND retracted_tx IS NULL",
            [g],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(owners, 9, "g2..g4 still co-own label, type and comment");
}

#[test]
fn the_source_check_seeks_the_source_not_every_co_owner() {
    let s = store(false);
    let details: Vec<String> = s
        .conn
        .prepare(&format!(
            "EXPLAIN QUERY PLAN {}",
            super::source_co_owner_sql()
        ))
        .unwrap()
        .query_map(rusqlite::params![1, 2, vec![0u8], 0, "episode:x"], |r| {
            r.get(3)
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(
        details.iter().any(|d| d.contains("idx_tx_source")),
        "{details:?}"
    );
    assert!(
        details
            .iter()
            .any(|d| d.contains("claim_owners") && d.contains("tx=?")),
        "each co-owner probe must bind the exact key, {details:?}"
    );
}
