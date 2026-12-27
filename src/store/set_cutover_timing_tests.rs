//! Phase timings for the offline set lifecycle on a synthetic pair.
//!
//! Ignored by default: it writes about a million facts. Run it in release:
//! `QUIPU_SET_TIMING_FACTS=1000000 cargo test --release --lib
//! --no-default-features --features ownership-witness-s3
//! set_cutover::tests::timing -- --ignored --nocapture`
//!
//! `QUIPU_SET_TIMING_OPERATION=set-move` times the one-process stop instead of
//! `set-admit` and `set-cutover`. Set `TMPDIR` to the disk under test.
//!
//! `QUIPU_SET_TIMING_PAIR=<new link>` splits the run, so that the peak
//! memory of the stop is its own: the operation `prepare` builds the pair and
//! links it there, and any other operation runs the stop on it. To repeat a
//! stop, copy the saved contents back into the same files; the sealed plan
//! names their inodes.
//!
//! `QUIPU_SET_TIMING_REVERSE=1` continues after the stop: it writes
//! `QUIPU_SET_TIMING_LATER` changes at the moved owner and then times
//! `set-reverse`. An observer outside the operation reports each journaled
//! step of each member and the peak of anonymous memory in every phase.
//!
//! `QUIPU_SET_TIMING_LARGEST=80` gives the first member that percentage of
//! the set facts instead of a third, for the memory of one large member.
//!
//! The steps inside the stop run through their real enrolled entry points.
//! The primitives are timed on the same files first, so a step's total can be
//! explained by how often it repeats each of them.
use super::*;
use crate::ownership_handoff_model::witness::s3_emulator::Emulator;
use crate::ownership_handoff_model::witness::s3_tls_bridge::TlsBridge;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

const BATCH: usize = 10_000;

/// Five facts per subject: one reference, one text, three integers.
fn value(s: &Store, i: usize, revision: usize) -> Value {
    match i % 5 {
        0 => Value::Ref(s.intern(&format!("urn:kind:{}", i % 97)).unwrap()),
        1 => Value::Str(format!("text {i} revision {revision} {}", "x".repeat(80))),
        _ => Value::Typed {
            lexical: (i + revision).to_string(),
            datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
        },
    }
}

fn datum(s: &Store, i: usize, revision: usize, op: Op) -> Datum {
    Datum {
        entity: s.intern(&format!("urn:e:{}", i / 5)).unwrap(),
        attribute: s.intern(&format!("urn:p:{}", i % 5)).unwrap(),
        value: value(s, i, revision),
        valid_from: AT.into(),
        valid_to: None,
        op,
    }
}

/// Fixture only: build millions of rows in memory first and without waiting
/// for the disk, and start every step with an empty write-ahead log. The timed
/// steps open their own handles with the defaults.
fn hurry(s: &Store) {
    s.conn
        .execute_batch(
            "PRAGMA synchronous=OFF; PRAGMA temp_store=MEMORY; \
             PRAGMA cache_size=-1048576; PRAGMA wal_checkpoint(TRUNCATE)",
        )
        .unwrap();
}

/// Fixture rows for `count` distinct facts, `BATCH` facts per transaction row.
/// Written directly in one SQLite transaction: a million facts through the
/// write path would dominate the run without being any step under test.
fn bulk(s: &mut Store, graph: &str, from: usize, count: usize) {
    let g = s.graph_create(graph).unwrap();
    let outer = s.conn.unchecked_transaction().unwrap();
    for start in (from..from + count).step_by(BATCH) {
        outer
            .execute(
                "INSERT INTO transactions(timestamp, source) VALUES (?1, 'snapshot:source')",
                [LATER],
            )
            .unwrap();
        let tx = outer.last_insert_rowid();
        let mut insert = outer
            .prepare_cached(
                "INSERT INTO facts(e, a, v, g, tx, valid_from) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .unwrap();
        for i in start..(start + BATCH).min(from + count) {
            let d = datum(s, i, 0, Op::Assert);
            insert
                .execute(rusqlite::params![
                    d.entity,
                    d.attribute,
                    d.value.to_bytes(),
                    g,
                    tx,
                    d.valid_from
                ])
                .unwrap();
        }
    }
    outer.commit().unwrap();
}

/// `count` separate small writes: half replace a prepared fact, half add one.
fn later_writes(s: &mut Store, graph: &str, prepared: usize, count: usize) {
    let g = s.graph_create(graph).unwrap();
    for k in 0..count {
        let datums = if k % 2 == 0 {
            let i = (k / 2) * 5 + 2;
            vec![datum(s, i, 0, Op::Retract), datum(s, i, 1, Op::Assert)]
        } else {
            vec![datum(s, prepared + k, 0, Op::Assert)]
        };
        s.transact_to_graph(&datums, LATER, None, Some("snapshot:source"), g)
            .unwrap();
    }
}

fn timed<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    eprintln!("timing {label}: {:.3}s", start.elapsed().as_secs_f64());
    out
}

/// Peak resident memory since the last call, on kernels that can reset it.
fn peak_memory(label: &str) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    if let Some(peak) = status.lines().find(|l| l.starts_with("VmHWM")) {
        eprintln!("memory {label}: {peak}");
    }
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Prepared facts of each member.
fn members(total: usize) -> [usize; 3] {
    match setting("QUIPU_SET_TIMING_LARGEST", 0) {
        0 => [total / 3; 3],
        percent => {
            let largest = total * percent.min(100) / 100;
            [largest, (total - largest) / 2, (total - largest) / 2]
        }
    }
}

fn primitives(l: &Lab) {
    timed("primitive: decode and verify sealed plan", || {
        l.owner.read_prepare().unwrap().unwrap()
    });
    for graph in GRAPHS {
        let facts = timed(&format!("primitive: legacy export {graph}"), || {
            l.legacy.export_declared_set_member(graph).unwrap()
        });
        timed(&format!("primitive: legacy digest {graph}"), || {
            l.legacy.member_current_digest_of(graph, &facts).unwrap()
        });
        let owner = timed(&format!("primitive: owner export {graph}"), || {
            l.owner.export_routed_graph(graph).unwrap()
        });
        timed(&format!("primitive: owner multiset hash {graph}"), || {
            crate::store::graph_multiset_sha256(graph, &owner)
        });
    }
}

#[test]
#[ignore = "writes about a million facts; run explicitly for phase timings"]
fn phase_timings_on_a_synthetic_pair() {
    let operation = std::env::var("QUIPU_SET_TIMING_OPERATION").unwrap_or_default();
    let Some(pair) = std::env::var_os("QUIPU_SET_TIMING_PAIR").map(PathBuf::from) else {
        let l = build();
        primitives(&l);
        std::fs::write(l.dir.path().join("plan.json"), &l.catalog).unwrap();
        let dir = l.dir;
        drop((l.legacy, l.owner));
        return stop(dir.path(), &operation);
    };
    if operation != "prepare" {
        return stop(&pair, &operation);
    }
    let l = build();
    peak_memory("preparation");
    std::fs::write(l.dir.path().join("plan.json"), &l.catalog).unwrap();
    drop((l.legacy, l.owner));
    // A link: the files record the path that they were adopted under.
    std::os::unix::fs::symlink(l.dir.keep(), pair).unwrap();
}

fn build() -> Lab {
    let total = setting("QUIPU_SET_TIMING_FACTS", 30_000);
    let unrelated = setting("QUIPU_SET_TIMING_UNRELATED", total);
    let later = setting("QUIPU_SET_TIMING_LATER", 5_000);
    let sizes = members(total);
    let size = |graph: &str| GRAPHS.iter().position(|g| *g == graph).map(|k| sizes[k]);
    eprintln!("timing setup: {total} set facts, {unrelated} unrelated, {later} later writes");
    let mut l = timed("setup: build and prepare the pair", || {
        Lab::prepared_with(false, None, &hurry, &|s, g| {
            let count = match g {
                OTHER => unrelated,
                g => size(g).unwrap_or(1),
            };
            bulk(s, g, 0, count);
        })
    });
    hurry(&l.legacy);
    timed("setup: later writes", || {
        for (k, graph) in GRAPHS.iter().enumerate() {
            let share = later / GRAPHS.len() + usize::from(k < later % GRAPHS.len());
            later_writes(&mut l.legacy, graph, sizes[k], share);
        }
    });
    for s in [&l.legacy, &l.owner] {
        s.conn.execute_batch("PRAGMA cache_size=-2000").unwrap();
    }
    l
}

fn stop(dir: &Path, operation: &str) {
    let emulators = [Emulator::start(), Emulator::start()];
    let bridges = [0, 1].map(|i| TlsBridge::start(&emulators[i].endpoint));
    let config = |i: usize, name: &str| {
        auth::witness::config(dir, name, &bridges[i], GRAPHS[0], "test-policy")
    };
    let (lc, oc) = (config(0, "legacy"), config(1, "owner"));
    let file = |name: &str| dir.join(name);
    let (lp, op) = (file("legacy.db"), file("owner.db"));
    let (li, oi) = (file("legacy.inventory"), file("owner.inventory"));
    let (plan, journal) = (file("plan.json"), file("coordinator.json"));
    let catalog = std::fs::read(&plan).unwrap();
    std::fs::set_permissions(&plan, std::fs::Permissions::from_mode(0o600)).unwrap();

    let stop = Instant::now();
    for (db, name, cfg) in [(&lp, "legacy", &lc), (&op, "owner", &oc)] {
        timed(&format!("stop: enroll {name}"), || {
            crate::store::enroll_pilot_owner(
                cfg,
                &crate::store::PilotEnroll {
                    db,
                    journal: &file(&format!("{name}.journal")),
                    unit: "full-store",
                    principal: "urn:test:operator",
                    execute: true,
                },
            )
            .unwrap()
        });
    }
    peak_memory("enroll");
    let members = GRAPHS.map(String::from);
    let published = file("published.json");
    let files = [
        CutoverFile {
            db: &lp,
            inventory: &li,
            witness: &lc,
        },
        CutoverFile {
            db: &op,
            inventory: &oi,
            witness: &oc,
        },
    ];
    if operation == "set-move" {
        let receipt = timed("stop: set-move", || {
            move_pilot_set(
                &files[0],
                &files[1],
                &Move {
                    catalog: &plan,
                    journal: &journal,
                    publish_catalog: &published,
                    graph: GRAPHS[0],
                    members: &members,
                    execute: true,
                },
            )
            .unwrap()
        });
        peak_memory("set-move");
        eprintln!("receipt {}", receipt["move"]);
    } else {
        timed("stop: set-admit", || {
            crate::store::set_lifecycle::admit(
                &lc,
                &oc,
                &crate::store::set_lifecycle::Admit {
                    legacy: &lp,
                    owner: &op,
                    legacy_inventory: &li,
                    owner_inventory: &oi,
                    catalog: &plan,
                    journal: &journal,
                    graph: GRAPHS[0],
                    members: &members,
                    execute: true,
                },
            )
            .unwrap()
        });
        peak_memory("set-admit");
        timed("stop: set-cutover", || {
            cutover_pilot_set(
                &files[0],
                &files[1],
                &Cutover {
                    catalog: &catalog,
                    journal: &journal,
                    publish_catalog: &published,
                    execute: true,
                },
            )
            .unwrap()
        });
        peak_memory("set-cutover");
    }
    eprintln!("timing stop total: {:.3}s", stop.elapsed().as_secs_f64());
    assert_eq!(std::fs::read(&published).unwrap(), catalog);
    let [legacy, owner] = [&lp, &op].map(|p| Store::open_read_only(p.to_str().unwrap()).unwrap());
    for graph in GRAPHS {
        assert_eq!(
            current_digest(&owner, graph).unwrap(),
            current_digest(&legacy, graph).unwrap()
        );
    }
    drop((legacy, owner));
    if setting("QUIPU_SET_TIMING_REVERSE", 0) != 0 {
        reverse(&files, &catalog, &journal, &published);
    }
}

/// The planned way back of the pair that [`stop`] just moved.
fn reverse(files: &[CutoverFile<'_>; 2], current: &[u8], journal: &Path, live: &Path) {
    use crate::store::set_reverse::{Request, reverse_pilot_set};
    let [lf, of] = files;
    let later = setting("QUIPU_SET_TIMING_LATER", 5_000);
    let sizes = members(setting("QUIPU_SET_TIMING_FACTS", 30_000));
    let routed = crate::graph_catalog::GraphSetCatalog::from_json(current).unwrap();
    timed("reverse setup: later writes at the owner", || {
        let route = routed.logical_route(GRAPHS[0]).unwrap();
        let witness = io::routed_witness(of.witness, &route).unwrap();
        let mut owner = Store::open_enrolled(
            of.db.to_str().unwrap(),
            &crate::store::ownership_admission::EnrolledStartup {
                inventory: of.inventory,
                witness: &witness,
            },
        )
        .unwrap();
        owner.conn.execute_batch("PRAGMA synchronous=OFF").unwrap();
        for (k, graph) in GRAPHS.iter().enumerate() {
            let share = later / GRAPHS.len() + usize::from(k < later % GRAPHS.len());
            // Past the facts that the legacy file received before the stop.
            owner
                .ownership_operation(|s| {
                    later_writes(s, graph, sizes[k] + 2 * later, share);
                    Ok(())
                })
                .unwrap();
        }
    });
    let mut next: serde_json::Value = serde_json::from_slice(current).unwrap();
    next["revision"] = json!(4);
    next["sets"] = json!([]);
    next["legacy"]["graphs"] = json!([
        crate::schema::ROOT_GRAPH_IRI,
        OTHER,
        GRAPHS[0],
        GRAPHS[1],
        GRAPHS[2]
    ]);
    let next = serde_json::to_vec(&next).unwrap();
    // The stop ran in this process, so the peak includes heap that it kept:
    // the observer reports the level at the start next to every peak.
    let start = Instant::now();
    let done = std::sync::atomic::AtomicBool::new(false);
    let status = std::thread::scope(|scope| {
        let observer = scope.spawn(|| observe(lf.db, start, &done));
        let status = reverse_pilot_set(
            of.witness,
            Some(lf.witness),
            lf.db,
            of.db,
            &Request {
                graph_set: current,
                next_catalog: &next,
                graph: GRAPHS[0],
                journal,
                catalog: live,
                execute: true,
            },
        );
        done.store(true, std::sync::atomic::Ordering::Release);
        observer.join().unwrap();
        status.unwrap()
    });
    eprintln!(
        "timing reverse total: {:.3}s",
        start.elapsed().as_secs_f64()
    );
    eprintln!("receipt {}", serde_json::to_string(&status).unwrap());
    assert!(status.catalog_published);
    let [legacy, owner] =
        [lf.db, of.db].map(|p| Store::open_read_only(p.to_str().unwrap()).unwrap());
    for graph in GRAPHS {
        assert_eq!(
            current_digest(&legacy, graph).unwrap(),
            current_digest(&owner, graph).unwrap()
        );
    }
}

/// Report each committed step of the reverse as another reader sees it, with
/// the peak of anonymous memory since the step before.
fn observe(legacy: &Path, start: Instant, done: &std::sync::atomic::AtomicBool) {
    let reader =
        rusqlite::Connection::open_with_flags(legacy, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let steps = || -> rusqlite::Result<Vec<String>> {
        reader
            .prepare("SELECT iri || ' ' || state FROM routed_graph_reconcile ORDER BY rowid")?
            .query_map([], |r| r.get(0))?
            .collect()
    };
    let anonymous = || -> u64 {
        std::fs::read_to_string("/proc/self/status")
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix("RssAnon:"))
            .and_then(|v| v.trim().trim_end_matches(" kB").parse().ok())
            .unwrap_or(0)
    };
    let (mut seen, mut peak, mut highest, mut last) = (Vec::<String>::new(), 0, 0, 0.0);
    eprintln!("memory reverse start: {} MiB", anonymous() / 1024);
    let mut ticks = 0_u32;
    loop {
        let finished = done.load(std::sync::atomic::Ordering::Acquire);
        peak = anonymous().max(peak);
        if finished || ticks.is_multiple_of(10) {
            let now = steps().unwrap_or_default();
            if now != seen || finished {
                let at = start.elapsed().as_secs_f64();
                let new: Vec<_> = now.iter().filter(|s| !seen.contains(*s)).collect();
                eprintln!(
                    "timing reverse step at {at:.1}s (+{:.1}s), anonymous peak {} MiB: {new:?}",
                    at - last,
                    peak / 1024
                );
                highest = highest.max(peak);
                (seen, peak, last) = (now, 0, at);
            }
        }
        if finished {
            break;
        }
        ticks += 1;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    eprintln!("memory reverse anonymous peak: {} MiB", highest / 1024);
}

#[test]
fn catch_up_writes_only_the_facts_changed_after_preparation() {
    let mut l = Lab::prepared_filled(false, None, &|s, g| bulk(s, g, 0, 40));
    bulk(&mut l.legacy, GRAPHS[0], 40, 2);
    l.seal();
    let rows = |s: &Store, graph: &str| -> i64 {
        let g = s.committed_graph_id(graph).unwrap().unwrap();
        s.conn
            .query_row("SELECT count(*) FROM facts WHERE g = ?1", [g], |r| r.get(0))
            .unwrap()
    };
    let before: Vec<_> = GRAPHS.iter().map(|g| rows(&l.owner, g)).collect();
    assert!(l.run(true, |_| Ok(())).unwrap().published);
    // Two arrivals in the changed member; no rows at all in unchanged ones.
    assert_eq!(rows(&l.owner, GRAPHS[0]), before[0] + 2);
    for (k, graph) in GRAPHS.iter().enumerate().skip(1) {
        assert_eq!(rows(&l.owner, graph), before[k]);
    }
    for graph in GRAPHS {
        assert_eq!(
            current_digest(&l.owner, graph).unwrap(),
            current_digest(&l.legacy, graph).unwrap()
        );
    }
}
