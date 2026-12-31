//! What a follower started from a backup may still write, and what no other
//! program may: its own bookkeeping after the last frame, and nothing from a
//! Quipu version that does not know the marker.
use super::*;
use crate::applier::Applier;

/// How a run ends once `spoil` changed the source, and what readiness says.
fn end_of(
    replica: &mut Store,
    live: &Live,
    by_stream: bool,
) -> (std::result::Result<(), String>, Readiness) {
    let lineage = live.0.borrow().store_id().unwrap();
    let mut follower = Follower::open(replica, live.clone()).unwrap();
    let ended = if by_stream {
        follower.tail_once(None)
    } else {
        follower.bootstrap(PACE, &mut |_| {}).map(|_| ())
    };
    let ended = ended.map_err(|halt| match halt {
        Halt::Rebuild(reason) => reason,
        other => panic!("the source changed, but the run ended with {other:?}"),
    });
    drop(follower);
    (ended, readiness(replica, Some(&lineage)).unwrap())
}

/// A caught-up follower of `lab`: from its backup, or from transaction 0.
fn caught_up(lab: &Lab, name: &str, from_backup: bool) -> Store {
    let target = lab.path(name);
    if from_backup {
        lab.start(&target).unwrap();
    }
    let mut replica = Store::open(&target).unwrap();
    let (ended, ready) = end_of(&mut replica, &lab.live, false);
    ended.unwrap();
    assert!(matches!(ready, Readiness::Ready { .. }), "{ready:?}");
    replica
}

/// A source with no unservable transaction, so that both kinds can follow it.
fn plain_lab() -> Lab {
    let mut store = Store::open_in_memory().unwrap();
    write(&mut store, "ROOT", "urn:e:1", "a", Op::Assert, "2024-01-01");
    write(
        &mut store,
        "urn:g:a",
        "urn:e:2",
        "b",
        Op::Assert,
        "2024-01-02",
    );
    Lab {
        dir: tempfile::tempdir().unwrap(),
        live: Live(Rc::new(RefCell::new(store))),
    }
}

#[test]
fn a_new_source_epoch_ends_a_follower_from_a_backup_like_an_ordinary_one() {
    for by_stream in [false, true] {
        let lab = plain_lab();
        let mut followers =
            [false, true].map(|backup| caught_up(&lab, &format!("{backup}.db"), backup));
        lab.live.0.borrow().mint_log_epoch("restored").unwrap();
        write(
            &mut lab.live.0.borrow_mut(),
            "ROOT",
            "urn:e:9",
            "after",
            Op::Assert,
            "2024-02-01",
        );
        let ends = followers.each_mut().map(|replica| {
            // Twice: a restart by a supervisor finds the same end.
            let first = end_of(replica, &lab.live, by_stream);
            assert_eq!(end_of(replica, &lab.live, by_stream), first);
            first
        });
        assert_eq!(ends[0], ends[1]);
        let (ended, ready) = &ends[1];
        assert!(ended.as_ref().unwrap_err().contains("source changed"));
        assert!(
            matches!(ready, Readiness::NotReady { reason } if reason.contains("lineage ended")),
            "{ready:?}"
        );
        // Recording the end does not leave the handle open to other writes.
        assert!(followers[1].graph_create("urn:g:mine").is_err());
    }
}

#[test]
fn every_way_a_frame_ends_the_run_is_recorded_like_in_an_ordinary_follower() {
    let lab = plain_lab();
    let mut replicas = [false, true].map(|backup| caught_up(&lab, &format!("{backup}.db"), backup));
    let last = write(
        &mut lab.live.0.borrow_mut(),
        "ROOT",
        "urn:e:3",
        "c",
        Op::Assert,
        "2024-01-03",
    );
    let page = lab.live.page_json(last - 1, 1).unwrap();
    let altered = page.replace("\"c\"", "\"changed\"");
    assert_ne!(page, altered);
    let results = replicas.each_mut().map(|replica| {
        let mut applier = Applier::open(replica).unwrap();
        let mut apply = |event: &str, data: &str| {
            let outcome = applier.apply_frame(replica, event, data, 0).unwrap();
            let open = replica
                .conn
                .execute("DELETE FROM replica_tx_map WHERE 0", []);
            (format!("{outcome:?}"), open.is_ok())
        };
        let ends = [
            apply("quipu.changes", &page),
            apply("quipu.changes", &page),
            apply("quipu.changes.tx_too_large", "{}"),
            // The same transaction with other content stops it for good.
            apply("quipu.changes", &altered),
            apply("quipu.changes", &page),
        ];
        let again = Applier::open(replica).unwrap();
        let ready = readiness(replica, Some(&again.progress().unwrap().source.store_id));
        (ends.map(|(outcome, open)| (outcome, open)), ready.unwrap())
    });
    let outcomes = |i: usize| results[i].0.clone().map(|(outcome, _)| outcome);
    assert_eq!(outcomes(0), outcomes(1));
    assert!(outcomes(1)[0].starts_with("Applied"), "{:?}", outcomes(1));
    assert!(outcomes(1)[3].contains("DigestMismatch"));
    assert_eq!(results[0].1, results[1].1);
    assert!(
        matches!(&results[1].1, Readiness::NotReady { reason } if reason.contains("stopped")),
        "{:?}",
        results[1].1
    );
    // The ordinary follower's handle takes writes; the other's never does.
    assert!(results[0].0.iter().all(|(_, open)| *open));
    assert!(results[1].0.iter().all(|(_, open)| !*open));
}

/// The ordinary tables of a file, as any SQLite program sees them.
fn tables(conn: &Connection) -> Vec<String> {
    conn.prepare(
        "SELECT name FROM pragma_table_list WHERE schema = 'main' AND type = 'table' \
         AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name",
    )
    .unwrap()
    .query_map([], |r| r.get(0))
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

/// Every write statement on every table fails for a program without the guard
/// function, which is what an older Quipu version is.
fn refuses_unknown_programs(path: &str) {
    let conn = Connection::open(path).unwrap();
    let tables = tables(&conn);
    assert!(tables.len() > 20 && tables.iter().any(|t| t == "facts"));
    for table in tables {
        let column: String = conn
            .query_row(
                "SELECT name FROM pragma_table_info(?1) LIMIT 1",
                [&table],
                |r| r.get(0),
            )
            .unwrap();
        let table = table.replace('"', "\"\"");
        for statement in [
            format!("INSERT OR IGNORE INTO \"{table}\" DEFAULT VALUES"),
            format!("UPDATE \"{table}\" SET \"{column}\" = \"{column}\""),
            format!("DELETE FROM \"{table}\""),
        ] {
            let error = conn.execute(&statement, []).unwrap_err().to_string();
            assert!(
                error.contains("no such function: quipu_replica_from_backup_is_read_only"),
                "{statement}: {error}"
            );
        }
    }
    // Reading needs nothing.
    let facts: i64 = conn
        .query_row("SELECT COUNT(*) FROM facts", [], |r| r.get(0))
        .unwrap();
    assert!(facts > 0);
}

#[test]
fn a_program_that_does_not_know_the_marker_cannot_write_to_the_file_or_a_copy() {
    let lab = Lab::new();
    let target = lab.path("follower.db");
    lab.start(&target).unwrap();
    refuses_unknown_programs(&target);

    // Following adds tables; a table added since gets its guard at the open.
    let mut replica = Store::open(&target).unwrap();
    end_of(&mut replica, &lab.live, false).0.unwrap();
    replica
        .as_replica_apply(|| Ok(replica.conn.execute_batch("CREATE TABLE \"od\"\"d\"(a)")?))
        .unwrap();
    replica.initialize_lexical_index().unwrap();
    while !replica.backfill_lexical_batch(2).unwrap().complete {}
    drop(replica);
    drop(Store::open(&target).unwrap());
    let copy = lab.path("copy.db");
    Connection::open(&target)
        .unwrap()
        .execute("VACUUM INTO ?1", [&copy])
        .unwrap();
    for path in [&target, &copy] {
        refuses_unknown_programs(path);
        // The first write of every older writable open, and of `store adopt`.
        let open = Connection::open(path).unwrap().execute(
            "INSERT OR IGNORE INTO log_epoch (id, epoch, minted_at, reason) VALUES (1, 'x', 'x', 'x')",
            [],
        );
        assert!(open.unwrap_err().to_string().contains("no such function"));
    }

    // Control: the guard is only on such a follower. An ordinary one, and the
    // source, stay open to the same program.
    let ordinary = lab.path("ordinary.db");
    drop(Store::open(&ordinary).unwrap());
    let conn = Connection::open(&ordinary).unwrap();
    assert!(
        conn.execute("UPDATE log_epoch SET reason = 'mine'", [])
            .is_ok()
    );
}
