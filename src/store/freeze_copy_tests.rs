//! The batched freeze copy writes exactly what the row-at-a-time copy wrote:
//! same rows, same term ids, same schema, same content hash — across many
//! commit boundaries.

use rusqlite::params;
use std::collections::HashMap;

use crate::store::{Datum, Store};
use crate::types::{Op, Value};

const GRAPH: &str = "urn:test:freeze-bulk/window";
const TXS: usize = 3_000;
const ENTITIES: usize = 200;
/// The term space both copies are built in, as a freeze builds its pack.
const SPACE: i64 = 3;

fn ts(n: usize) -> String {
    format!(
        "2026-08-24T{:02}:{:02}:{:02}Z",
        n / 3600,
        (n / 60) % 60,
        n % 60
    )
}

/// A graph with `TXS` transactions: each asserts a new state for one entity
/// and retracts that entity's previous state, and every seventh also links
/// the entity to another by `Ref` — history with retractions, many terms.
fn seed(dir: &tempfile::TempDir) -> (Store, i64) {
    let path = dir.path().join("main.db").to_string_lossy().to_string();
    let mut store = Store::open(&path).unwrap();
    store.conn.execute_batch("PRAGMA synchronous=OFF").unwrap();
    let g = store.graph_create(GRAPH).unwrap();
    let state = store.intern("urn:test:state").unwrap();
    let link = store.intern("urn:test:link").unwrap();
    let mut last: HashMap<usize, String> = HashMap::new();
    for n in 0..TXS {
        let i = n % ENTITIES;
        let e = store.intern(&format!("urn:test:entity/{i}")).unwrap();
        let at = ts(n);
        let mut datums = Vec::new();
        if let Some(prev) = last.insert(i, format!("state-{n}")) {
            datums.push(Datum {
                entity: e,
                attribute: state,
                value: Value::Str(prev),
                valid_from: at.clone(),
                valid_to: None,
                op: Op::Retract,
            });
        }
        datums.push(Datum {
            entity: e,
            attribute: state,
            value: Value::Str(format!("state-{n}")),
            valid_from: at.clone(),
            valid_to: None,
            op: Op::Assert,
        });
        if n.is_multiple_of(7) {
            let other = store.intern(&format!("urn:test:target/{}", n / 7)).unwrap();
            datums.push(Datum {
                entity: e,
                attribute: link,
                value: Value::Ref(other),
                valid_from: at.clone(),
                valid_to: None,
                op: Op::Assert,
            });
        }
        store
            .transact_to_graph(&datums, &at, Some("tester"), Some("seed"), g)
            .unwrap();
    }
    (store, g)
}

/// The copy as it was before batching: one autocommit insert per
/// transaction and per fact, each term resolved and interned per use.
fn reference_copy(store: &Store, g: i64, path: &str) {
    let out = Store::create_in_space(path, SPACE).unwrap();
    let out_g = out.graph_create(GRAPH).unwrap();
    let txs: Vec<(i64, String, Option<String>, Option<String>)> = store
        .conn
        .prepare(
            "SELECT id, timestamp, actor, source FROM transactions WHERE id IN \
               (SELECT tx FROM facts WHERE g = ?1 \
                UNION SELECT retracted_tx FROM facts WHERE g = ?1 AND retracted_tx IS NOT NULL) \
             ORDER BY id",
        )
        .unwrap()
        .query_map(params![g], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    let mut tx_map = HashMap::new();
    for (old, ts, actor, source) in &txs {
        out.conn
            .execute(
                "INSERT INTO transactions (timestamp, actor, source) VALUES (?1, ?2, ?3)",
                params![ts, actor, source],
            )
            .unwrap();
        tx_map.insert(*old, out.conn.last_insert_rowid());
    }
    type Row = (
        i64,
        i64,
        Vec<u8>,
        i64,
        String,
        Option<String>,
        i64,
        Option<i64>,
    );
    let rows: Vec<Row> = store
        .conn
        .prepare(
            "SELECT e, a, v, tx, valid_from, valid_to, op, retracted_tx \
             FROM facts WHERE g = ?1 ORDER BY rowid",
        )
        .unwrap()
        .query_map(params![g], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    for (e, a, v, tx, from, to, op, retracted) in rows {
        let e = out.intern(&store.resolve(e).unwrap()).unwrap();
        let a = out.intern(&store.resolve(a).unwrap()).unwrap();
        let v = match Value::from_bytes(&v).unwrap() {
            Value::Ref(id) => {
                Value::Ref(out.intern(&store.resolve(id).unwrap()).unwrap()).to_bytes()
            }
            other => other.to_bytes(),
        };
        out.conn
            .execute(
                "INSERT INTO facts (e,a,v,g,tx,valid_from,valid_to,op,retracted_tx) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    e,
                    a,
                    v,
                    out_g,
                    tx_map[&tx],
                    from,
                    to,
                    op,
                    retracted.map(|r| tx_map[&r])
                ],
            )
            .unwrap();
    }
}

fn dump(path: &str, sql: &str) -> Vec<Vec<String>> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    let cols = stmt.column_count();
    stmt.query_map([], |r| {
        (0..cols)
            .map(|i| {
                let v: rusqlite::types::Value = r.get(i)?;
                Ok(format!("{v:?}"))
            })
            .collect()
    })
    .unwrap()
    .collect::<std::result::Result<_, _>>()
    .unwrap()
}

#[test]
fn batched_copy_writes_what_the_row_at_a_time_copy_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let (store, g) = seed(&dir);
    let canonical = super::super::freeze_io::history_canonical(&store.conn, g).unwrap();
    let hash = crate::pack::content_hash(&canonical);

    let reference = dir
        .path()
        .join("reference.db")
        .to_string_lossy()
        .to_string();
    reference_copy(&store, g, &reference);
    let batched = dir.path().join("batched.db").to_string_lossy().to_string();
    let (facts, txs, _) = super::super::freeze_io::export_graph_history(
        &store,
        GRAPH,
        g,
        &batched,
        SPACE,
        &hash,
        "2026-08-25T00:00:00Z",
    )
    .unwrap();
    assert_eq!(txs, TXS, "every transaction is carried");
    assert!(
        facts > 2 * TXS - ENTITIES,
        "history, retractions included: {facts}"
    );
    assert!(
        facts > 5 * super::COPY_BATCH,
        "the copy crosses many commit boundaries"
    );

    // The batched export's history rows are the reference's, row for row,
    // including transaction ids and term ids. The full export goes on to
    // write the archive label, so its transactions and terms extend the
    // reference's rather than equal them.
    let facts_sql = "SELECT rowid, * FROM facts WHERE g = \
        (SELECT id FROM terms WHERE iri = 'urn:test:freeze-bulk/window') ORDER BY rowid";
    assert_eq!(dump(&reference, facts_sql), dump(&batched, facts_sql));
    for sql in [
        "SELECT * FROM transactions ORDER BY id",
        "SELECT id, iri FROM terms ORDER BY id",
    ] {
        let reference_rows = dump(&reference, sql);
        let batched_rows = dump(&batched, sql);
        assert!(reference_rows.len() >= TXS.min(ENTITIES));
        assert_eq!(
            reference_rows[..],
            batched_rows[..reference_rows.len()],
            "{sql}"
        );
    }
    // The deferred indexes came back exactly as the schema defines them.
    let index_sql = "SELECT name, sql FROM sqlite_master WHERE type = 'index' AND tbl_name = 'facts' ORDER BY name";
    assert_eq!(dump(&reference, index_sql), dump(&batched, index_sql));
    assert!(!dump(&batched, index_sql).is_empty());

    // Same content hash from the reference rows, the batched rows and main.
    for path in [&reference, &batched] {
        super::super::freeze_io::verify_history_pack(path, GRAPH, &hash).unwrap();
    }
}

#[test]
fn a_multi_thousand_transaction_graph_freezes_verifies_and_thaws_with_one_hash() {
    let dir = tempfile::tempdir().unwrap();
    let (mut store, g) = seed(&dir);
    let before = crate::pack::content_hash(
        &super::super::freeze_io::history_canonical(&store.conn, g).unwrap(),
    );
    let out = dir.path().to_string_lossy().to_string();
    let report = store
        .freeze_graph(GRAPH, &out, "2026-08-25T00:00:00Z", Some("tester"))
        .unwrap();
    assert_eq!(report.content_hash, before);
    assert_eq!(report.transactions, TXS);
    let local: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM main.facts WHERE g = ?1",
            params![g],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(local, 0, "the local rows moved into the pack");
    Store::verify_frozen_pack(&report.path, GRAPH, &before).unwrap();

    let (restored, _) = store
        .thaw_graph(GRAPH, "2026-08-25T00:00:01Z", Some("tester"))
        .unwrap();
    assert_eq!(restored, report.facts);
    let after = crate::pack::content_hash(
        &super::super::freeze_io::history_canonical(&store.conn, g).unwrap(),
    );
    assert_eq!(after, before, "thaw brings back the identical history");
}

#[test]
fn a_frozen_pack_is_built_and_sealed_in_its_own_term_space() {
    let dir = tempfile::tempdir().unwrap();
    let (mut store, _) = seed(&dir);
    let out = dir.path().to_string_lossy().to_string();
    let report = store
        .freeze_graph(GRAPH, &out, "2026-08-25T00:00:00Z", Some("tester"))
        .unwrap();
    let space: i64 = store
        .conn
        .query_row(
            "SELECT space FROM frozen_packs WHERE graph_iri = ?1",
            params![GRAPH],
            |r| r.get(0),
        )
        .unwrap();
    assert!(space > 0, "a pack never shares space 0 with its store");
    let lo = space * crate::schema::SPACE_SIZE;
    let pack = rusqlite::Connection::open(&report.path).unwrap();
    let one = |sql: &str| -> i64 { pack.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(
        one("SELECT term_space FROM pack_manifest WHERE id = 1"),
        space
    );
    assert_eq!(one("SELECT space FROM term_spaces WHERE local = 1"), space);
    assert_eq!(
        one(&format!(
            "SELECT COUNT(*) FROM terms WHERE id < {lo} OR id >= {}",
            lo + crate::schema::SPACE_SIZE
        )),
        0,
        "every pack term lies in the pack's space"
    );
    assert_eq!(one("SELECT COUNT(*) FROM writer_grants"), 0);
    assert!(
        !std::path::Path::new(&format!("{}.building", report.path)).exists(),
        "the scratch build file is removed"
    );
}
