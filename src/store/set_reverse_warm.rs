//! Fetch the pages of a member right before the full read of it.
//!
//! A member read follows an index and waits for one page at a time. On a cold
//! file larger than what `SQLite` maps, that wait is most of the read. Several
//! readers wait for several pages at once and leave them in the page cache of
//! the system: for one member at a time, because other programs can push the
//! pages out again before they are used. Nothing is concluded from what they
//! read, so an error here is not reported: the checks read the cold pages.
use crate::store::Store;
use rusqlite::{Connection, OpenFlags};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Readers for each file, and the pieces of one member that they share.
const READERS: usize = 8;
const PIECES: i64 = 256;

/// Terms `from..=to` of one graph.
type Piece = (i64, i64, i64);

/// `valid_from` is not in the index, so this reads the row of every fact. The
/// index is named because the planner may prefer one that also holds history,
/// and the subject is a subquery because a join would lose the upper bound.
const TOUCH_SQL: &str = "SELECT sum(length(f.valid_from) \
         + (SELECT length(iri) FROM terms WHERE id = f.e)) \
     FROM facts f INDEXED BY idx_current_gea \
     WHERE f.g = ?1 AND f.e BETWEEN ?2 AND ?3 AND f.op = 1 AND f.valid_to IS NULL";

/// Read this member in both files at the same time. It ends when all pages were
/// read once or an error stopped the readers. The execution holds the owner
/// exclusively, so there only the preview before it fetches the owner's pages.
pub(super) fn warm(files: [&Store; 2], graph: &str) {
    let work = files.map(|store| (store.conn.path(), pieces(store, graph).unwrap_or_default()));
    let next = [const { AtomicUsize::new(0) }; 2];
    std::thread::scope(|scope| {
        for ((path, pieces), next) in work.iter().zip(&next) {
            let Some(path) = path.filter(|path| !path.is_empty() && !pieces.is_empty()) else {
                continue;
            };
            for _ in 0..READERS {
                scope.spawn(move || touch(path, pieces, next));
            }
        }
    });
}

fn pieces(store: &Store, graph: &str) -> crate::Result<Vec<Piece>> {
    let bound = |end: &str, g: i64| -> crate::Result<Option<i64>> {
        Ok(store.conn.query_row(
            &format!("SELECT {end}(e) FROM facts WHERE g = ?1 AND op = 1 AND valid_to IS NULL"),
            [g],
            |r| r.get(0),
        )?)
    };
    let Some(g) = store.committed_graph_id(graph)? else {
        return Ok(Vec::new());
    };
    let (Some(first), Some(last)) = (bound("min", g)?, bound("max", g)?) else {
        return Ok(Vec::new());
    };
    let width = (last - first) / PIECES + 1;
    Ok((0..PIECES)
        .map(|k| {
            let from = first + k * width;
            (g, from, from + width - 1)
        })
        .collect())
}

fn touch(path: &str, pieces: &[Piece], next: &AtomicUsize) -> rusqlite::Result<()> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let reader = Connection::open_with_flags(path, flags)?;
    // An owner that is already held exclusively refuses at once.
    reader.busy_timeout(std::time::Duration::ZERO)?;
    let mut statement = reader.prepare(TOUCH_SQL)?;
    while let Some((g, from, to)) = pieces.get(next.fetch_add(1, Ordering::Relaxed)) {
        statement.query_row([g, from, to], |r| r.get::<_, Option<i64>>(0))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_readers_seek_the_member_and_cover_every_subject() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let mut store = Store::open(path.to_str().unwrap()).unwrap();
        let g = store.graph_create("urn:warm").unwrap();
        for n in 0..60 {
            let datum = crate::Datum {
                entity: store.intern(&format!("urn:e:{n}")).unwrap(),
                attribute: store.intern("urn:p").unwrap(),
                value: crate::Value::Int(n),
                valid_from: "2026-11-01T00:00:00Z".into(),
                valid_to: None,
                op: crate::Op::Assert,
            };
            store
                .transact_to_graph(&[datum], "2026-11-01T00:00:00Z", None, None, g)
                .unwrap();
        }
        let all = pieces(&store, "urn:warm").unwrap();
        assert_eq!(all.len(), 256);
        assert!(pieces(&store, "urn:absent").unwrap().is_empty());
        let covered: i64 = all
            .iter()
            .map(|(g, from, to)| -> i64 {
                store
                    .conn
                    .query_row(
                        "SELECT count(*) FROM facts WHERE g=?1 AND e BETWEEN ?2 AND ?3",
                        [g, from, to],
                        |r| r.get(0),
                    )
                    .unwrap()
            })
            .sum();
        assert_eq!(covered, 60);
        let plan: Vec<String> = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {TOUCH_SQL}"))
            .unwrap()
            .query_map([1, 1, 1], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            plan[0].contains("idx_current_gea (g=? AND e>? AND e<?)"),
            "{plan:?}"
        );
        let next = AtomicUsize::new(0);
        touch(path.to_str().unwrap(), &all, &next).unwrap();
        assert!(next.into_inner() > all.len());
        // A file that cannot be opened again is left cold without an error.
        let memory = Store::open_in_memory().unwrap();
        warm([&memory, &store], "urn:warm");
    }
}
