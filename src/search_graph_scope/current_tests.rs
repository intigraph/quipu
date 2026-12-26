use super::*;
use crate::search_graph_scope::{GraphScope, tests::fixture};
use std::collections::BTreeSet;

fn exact(store: &Store) {
    let pairs = |sql| {
        store
            .conn
            .prepare(sql)
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<BTreeSet<_>>>()
            .unwrap()
    };
    assert_eq!(
        pairs("SELECT g,e FROM search_graph_members"),
        pairs("SELECT DISTINCT g,e FROM facts WHERE op=1 AND valid_to IS NULL")
    );
}

#[test]
fn mutations_replacements_and_rollbacks_preserve_exact_membership() {
    let s = fixture();
    exact(&s);
    // Keep a subject while any assertion survives, including another graph.
    let alpha = s.lookup("urn:alpha").unwrap().unwrap();
    let graph = s.registered_graph_id("urn:graph:a").unwrap().unwrap();
    s.conn
        .execute(
            "UPDATE facts SET g=0 WHERE e=?1 AND a=(SELECT min(a) FROM facts WHERE e=?1)",
            [alpha],
        )
        .unwrap();
    exact(&s);
    s.conn.execute_batch("SAVEPOINT mutation").unwrap();
    s.conn
        .execute("UPDATE facts SET valid_to='2027-01-01' WHERE e=?1", [alpha])
        .unwrap();
    exact(&s);
    assert!(
        !GraphScope {
            ids: vec![graph],
            explicit: true,
            prefix_excluded: 0,
            omitted: Default::default(),
            all: false
        }
        .entities(&s, None)
        .unwrap()
        .contains(&alpha)
    );
    s.conn
        .execute_batch("ROLLBACK TO mutation; RELEASE mutation")
        .unwrap();
    exact(&s);
    s.conn
        .execute("UPDATE facts SET op=0 WHERE e=?1", [alpha])
        .unwrap();
    exact(&s);
    s.conn
        .execute("UPDATE facts SET op=1 WHERE e=?1", [alpha])
        .unwrap();
    exact(&s);
    s.conn
        .execute("UPDATE OR ABORT facts SET g=g WHERE e=?1", [alpha])
        .unwrap();
    exact(&s);
    // REPLACE's implicit delete does not fire DELETE triggers by default.
    s.conn
        .execute(
            "INSERT OR REPLACE INTO facts(e,a,v,g,tx,valid_from,valid_to,op)
        SELECT e,a,v,?2,tx,valid_from,valid_to,op FROM facts WHERE e=?1",
            rusqlite::params![alpha, graph],
        )
        .unwrap();
    exact(&s);
    s.conn
        .execute(
            "INSERT OR REPLACE INTO facts(e,a,v,g,tx,valid_from,valid_to,op)
        SELECT e,a,v,g,tx,valid_from,valid_to,0 FROM facts WHERE e=?1",
            [alpha],
        )
        .unwrap();
    exact(&s);
    s.conn
        .execute("DELETE FROM facts WHERE e=?1", [alpha])
        .unwrap();
    exact(&s);
}

#[test]
fn update_or_replace_removes_the_evicted_rows_graph() {
    let s = fixture();
    let alpha = s.lookup("urn:alpha").unwrap().unwrap();
    s.conn
        .execute(
            "UPDATE facts SET g=0 WHERE e=?1 AND a=(SELECT min(a) FROM facts WHERE e=?1)",
            [alpha],
        )
        .unwrap();
    s.conn
        .execute(
            "UPDATE OR REPLACE facts SET
        a=(SELECT min(a) FROM facts WHERE e=?1),
        v=(SELECT v FROM facts WHERE e=?1 ORDER BY a LIMIT 1)
        WHERE e=?1 AND a=(SELECT max(a) FROM facts WHERE e=?1)",
            [alpha],
        )
        .unwrap();
    exact(&s);
    let root = GraphScope {
        ids: vec![0],
        explicit: true,
        prefix_excluded: 0,
        omitted: Default::default(),
        all: false,
    };
    assert!(!root.entities(&s, None).unwrap().contains(&alpha));
}

#[test]
fn an_index_row_cannot_admit_an_entity_outside_its_graph() {
    use crate::vector::KnowledgeVectorStore;
    let s = fixture();
    let graph = s.registered_graph_id("urn:graph:a").unwrap().unwrap();
    let beta = s.lookup("urn:beta").unwrap().unwrap();
    for name in ["urn:root", "urn:alpha", "urn:beta"] {
        let id = s.lookup(name).unwrap().unwrap();
        s.embed_entity(id, name, &[1.0, 0.0], "2026-01-01").unwrap();
    }
    for n in 0..20 {
        let id = s.intern(&format!("urn:other:{n}")).unwrap();
        s.embed_entity(id, "other", &[1.0, 0.0], "2026-01-01")
            .unwrap();
    }
    s.conn
        .execute(
            "INSERT INTO search_graph_members VALUES(?1,?2)",
            rusqlite::params![graph, beta],
        )
        .unwrap();
    let scope = GraphScope {
        ids: vec![graph],
        explicit: true,
        prefix_excluded: 0,
        omitted: Default::default(),
        all: false,
    };
    let mut membership = scope.membership(None);
    for id in 10_000_000..10_000_000 + super::super::MEMBERSHIP_PROBES as i64 + 1 {
        assert!(!membership.contains(&s, id).unwrap());
    }
    assert!(membership.materialized());
    assert!(!membership.contains(&s, beta).unwrap());
    let out = crate::tool_search(&s, &serde_json::json!({
        "mode":"semantic", "embedding":[1.0,0.0], "graph":"urn:graph:a", "limit":10, "verbose":true
    })).unwrap();
    assert_eq!(out["count"], 1);
    assert_eq!(out["results"][0]["entity"], "urn:alpha");
}

#[test]
fn missing_maintenance_falls_back_and_writer_rebuilds() {
    let s = fixture();
    s.conn
        .execute_batch("DROP TRIGGER search_members_insert; DELETE FROM search_graph_members")
        .unwrap();
    assert!(!installed(&s.conn).unwrap());
    let scope = GraphScope {
        ids: vec![0],
        explicit: true,
        prefix_excluded: 0,
        omitted: Default::default(),
        all: false,
    };
    assert!(!scope.entities(&s, None).unwrap().is_empty());
    initialize_members(&s.conn).unwrap();
    assert!(installed(&s.conn).unwrap());
    exact(&s);
    initialize_members(&s.conn).unwrap();
    exact(&s);
}

#[test]
fn respacing_rebuilds_membership_from_remapped_facts() {
    let s = fixture();
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.db");
    let target = dir.path().join("target.db");
    s.conn
        .execute("VACUUM INTO ?1", [source.to_str().unwrap()])
        .unwrap();
    crate::store::respace::respace_file(&source, &target, 7).unwrap();
    let moved = Store::open(target.to_str().unwrap()).unwrap();
    assert!(installed(&moved.conn).unwrap());
    exact(&moved);
}

#[test]
fn readonly_legacy_fallback_and_reopen_migration_are_exact() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("members.db");
    let s = Store::open(path.to_str().unwrap()).unwrap();
    s.conn
        .execute_batch(
            "DROP TRIGGER search_members_insert; DROP TRIGGER search_members_update;
        DROP TRIGGER search_members_delete; DROP TABLE search_graph_members;
        INSERT OR IGNORE INTO transactions(id,timestamp) VALUES(1,'2026-01-01')",
        )
        .unwrap();
    s.conn
        .execute(
            "INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(10000001,1,?1,0,1,'2026-01-01',1)",
            [crate::Value::Str("member".into()).to_bytes()],
        )
        .unwrap();
    drop(s);
    let read = Store::open_read_only(path.to_str().unwrap()).unwrap();
    let scope = GraphScope {
        ids: vec![0],
        explicit: true,
        prefix_excluded: 0,
        omitted: Default::default(),
        all: false,
    };
    assert!(scope.entities(&read, None).unwrap().contains(&10000001));
    drop(read);
    let s = Store::open(path.to_str().unwrap()).unwrap();
    exact(&s);
    let read = Store::open_read_only(path.to_str().unwrap()).unwrap();
    assert!(installed(&read.conn).unwrap());
    assert_eq!(
        scope.entities(&read, None).unwrap(),
        scope.entities(&s, None).unwrap()
    );
}
