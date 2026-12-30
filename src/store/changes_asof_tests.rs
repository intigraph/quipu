//! As-of share conformance (as-of-share.md §Verification plan; aegis-s24.1).
//!
//! A follower bootstraps from a cut at `T`, then tails `/changes` from `T`.
//! It must equal its source at `T` and again at the tail's end, by the same
//! live-fact digest the feed-replay tests use.

use std::path::Path;

use serde_json::Value as Json;

use super::Capture;
use super::replay_tests::{apply_tx, datum, replay_onto};
use crate::applier::live_digest;
use crate::asof_share::{AbortReason, Cut, CutError, Limits, Request, cut, cut_with_control};
use crate::store::Store;
use crate::types::{Op, Value};

const G: &str = "http://example.org/graph/hosts";
const TS1: &str = "2026-04-01T00:00:00Z";
const TS2: &str = "2026-04-02T00:00:00Z";
const TS3: &str = "2026-04-03T00:00:00Z";

fn request(store: &Store, tx: Option<i64>) -> Request {
    Request {
        graphs: vec![G.into()],
        context_graphs: Vec::new(),
        tx,
        expected_store_id: store.store_id().unwrap(),
        destination: Default::default(),
    }
}

/// Every record the spool holds, in order, after checking each part's
/// running digest and the cut's final one.
fn spooled_records(cut: &Cut) -> Vec<Json> {
    use sha2::{Digest, Sha256};
    let text = std::fs::read_to_string(&cut.spool).unwrap();
    let mut hasher = Sha256::new();
    let mut records = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let part: Json = serde_json::from_str(line).unwrap();
        assert_eq!(part["index"], index, "{line}");
        assert_eq!(
            part["digest_before"],
            hex::encode(hasher.clone().finalize()),
            "part {index} digest_before"
        );
        assert_eq!(part["source_tx"], cut.manifest.watermark_tx);
        hasher.update(line.as_bytes());
        records.extend(part["records"].as_array().unwrap().iter().cloned());
    }
    assert_eq!(hex::encode(hasher.finalize()), cut.parts.digest);
    assert_eq!(text.lines().count(), cut.parts.parts);
    assert_eq!(records.len(), cut.parts.records);
    records
}

/// Load a cut into an empty replica: one transaction per graph.
fn bootstrap(cut: &Cut) -> Store {
    let mut replica = Store::open_in_memory().unwrap();
    let records = spooled_records(cut);
    let mut by_graph: Vec<(String, Vec<&Json>)> = Vec::new();
    for record in &records {
        let graph = record["graph"].as_str().unwrap().to_string();
        match by_graph.last_mut() {
            Some((last, list)) if *last == graph => list.push(record),
            _ => by_graph.push((graph, vec![record])),
        }
    }
    for (_, records) in by_graph {
        apply_tx(&mut replica, &records, TS1);
    }
    replica
}

fn assert_equal(source: &Store, replica: &Store, when: &str) {
    let (want, got) = (live_digest(source), live_digest(replica));
    assert!(!want.is_empty(), "fixture wrote nothing live");
    let missing: Vec<_> = want.difference(&got).collect();
    let extra: Vec<_> = got.difference(&want).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "{when}: replica diverges from source\n  missing: {missing:#?}\n  extra: {extra:#?}"
    );
}

/// A graph with bounded and open valid time, a byte value, a retract, and a
/// ref, all in `G`.
fn fixture(store: &mut Store) -> i64 {
    let g = store.graph_create(G).unwrap();
    let host = store.intern("http://example.org/korimako").unwrap();
    let cores = store.intern("http://example.org/cpuCores").unwrap();
    let lease = store.intern("http://example.org/lease").unwrap();
    let blob = store.intern("http://example.org/body").unwrap();
    let runs = store.intern("http://example.org/runsOn").unwrap();
    let node = store.intern("http://example.org/pve1").unwrap();
    let mut bounded = datum(
        host,
        lease,
        Value::Str("globex".into()),
        "2024-01-01T00:00:00Z",
        Op::Assert,
    );
    bounded.valid_to = Some("2024-12-31T00:00:00Z".into());
    store
        .transact_to_graph(
            &[
                datum(host, cores, Value::Int(4), TS1, Op::Assert),
                datum(
                    host,
                    lease,
                    Value::Str("acme".into()),
                    "2025-01-01T00:00:00Z",
                    Op::Assert,
                ),
                bounded,
                datum(
                    host,
                    blob,
                    Value::Bytes(vec![0, 159, 146, 150]),
                    TS1,
                    Op::Assert,
                ),
                datum(host, runs, Value::Ref(node), TS1, Op::Assert),
            ],
            TS1,
            None,
            None,
            g,
        )
        .unwrap();
    store
        .transact_to_graph(
            &[datum(host, cores, Value::Int(4), TS2, Op::Retract)],
            TS2,
            None,
            None,
            g,
        )
        .unwrap();
    g
}

/// Positive control and the core claim: a cut at the head equals the source,
/// and tailing after later writes keeps it equal.
#[test]
fn a_cut_then_the_tail_equals_the_source() {
    let mut source = Store::open_in_memory().unwrap();
    let g = fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let cut = cut(
        &source,
        &request(&source, None),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    let replica = bootstrap(&cut);
    assert_equal(&source, &replica, "at T");

    let host = source.intern("http://example.org/korimako").unwrap();
    let lease = source.intern("http://example.org/lease").unwrap();
    let mem = source.intern("http://example.org/memGiB").unwrap();
    source
        .transact_to_graph(
            &[
                datum(host, mem, Value::Int(32), TS3, Op::Assert),
                datum(
                    host,
                    lease,
                    Value::Str("acme".into()),
                    "2025-01-01T00:00:00Z",
                    Op::Retract,
                ),
            ],
            TS3,
            None,
            None,
            g,
        )
        .unwrap();
    let replica = replay_onto(&source, cut.manifest.watermark_tx, replica);
    assert_equal(&source, &replica, "after the tail");
}

/// A cut pinned before a retract carries the fact as live; the tail then
/// delivers the retract once.
#[test]
fn a_cut_pinned_before_a_retract_carries_the_fact_and_the_tail_closes_it() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    let before_retract = source.latest_tx_id().unwrap() - 1;
    let spool = tempfile::tempdir().unwrap();
    let cut = cut(
        &source,
        &request(&source, Some(before_retract)),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(cut.manifest.watermark_tx, before_retract);
    let cores: Vec<_> = spooled_records(&cut)
        .into_iter()
        .filter(|r| r["attribute"] == "http://example.org/cpuCores")
        .collect();
    assert_eq!(cores.len(), 1, "the later-retracted fact is live at T");
    assert!(cores[0]["valid_to"].is_null(), "{cores:?}");
    let replica = replay_onto(&source, cut.manifest.watermark_tx, bootstrap(&cut));
    assert_equal(&source, &replica, "after the tail");
}

#[test]
fn a_cut_between_retraction_and_reassertion_restores_the_value_only_in_the_tail() {
    let mut source = Store::open_in_memory().unwrap();
    let g = source.graph_create(G).unwrap();
    let host = source.intern("http://example.org/host").unwrap();
    let peer = source.intern("http://example.org/peer").unwrap();
    let cores = source.intern("http://example.org/cpuCores").unwrap();
    let fact = |entity, ts, op| datum(entity, cores, Value::Int(4), ts, op);
    source
        .transact_to_graph(
            &[fact(host, TS1, Op::Assert), fact(peer, TS1, Op::Assert)],
            TS1,
            None,
            None,
            g,
        )
        .unwrap();
    let pinned = source
        .transact_to_graph(&[fact(host, TS2, Op::Retract)], TS2, None, None, g)
        .unwrap();
    let at_cut = live_digest(&source);
    assert_eq!(at_cut.len(), 1);
    assert!(at_cut.iter().any(|f| f.contains("http://example.org/peer")));

    source
        .transact_to_graph(&[fact(host, TS3, Op::Assert)], TS3, None, None, g)
        .unwrap();
    let spool = tempfile::tempdir().unwrap();
    let cut = cut(
        &source,
        &request(&source, Some(pinned)),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(cut.manifest.watermark_tx, pinned);
    let replica = bootstrap(&cut);
    assert_eq!(live_digest(&replica), at_cut, "only the peer is live at T");

    let replica = replay_onto(&source, cut.manifest.watermark_tx, replica);
    let restored = live_digest(&replica);
    assert_eq!(restored.len(), 2);
    assert!(at_cut.is_subset(&restored), "the peer must stay unchanged");
    assert_equal(&source, &replica, "after reassertion");
}

fn file_store(dir: &Path) -> (Store, String) {
    let path = dir.join("source.db").to_str().unwrap().to_string();
    (Store::open(&path).unwrap(), path)
}

/// A write committed while the cut's read transaction is open is not in the
/// cut and arrives exactly once in the tail.
#[test]
fn a_write_during_the_cut_arrives_once_in_the_tail() {
    let dir = tempfile::tempdir().unwrap();
    let (mut source, path) = file_store(dir.path());
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let mut wrote = None;
    let cut = cut_with_control(
        &source,
        &request(&source, None),
        spool.path(),
        &Limits::default(),
        |seen| {
            if seen == 0 && wrote.is_none() {
                let mut writer = Store::open(&path).unwrap();
                let g = writer.graph_create(G).unwrap();
                let host = writer.intern("http://example.org/korimako").unwrap();
                let disk = writer.intern("http://example.org/diskGiB").unwrap();
                wrote = Some(
                    writer
                        .transact_to_graph(
                            &[datum(host, disk, Value::Int(512), TS3, Op::Assert)],
                            TS3,
                            None,
                            None,
                            g,
                        )
                        .unwrap(),
                );
            }
            Ok(())
        },
    )
    .unwrap();
    let wrote = wrote.expect("the hook wrote during the cut");
    assert!(cut.manifest.watermark_tx < wrote, "{:?}", cut.manifest);
    assert!(
        !spooled_records(&cut)
            .iter()
            .any(|r| r["attribute"] == "http://example.org/diskGiB"),
        "a write after T leaked into the cut"
    );
    let replica = replay_onto(&source, cut.manifest.watermark_tx, bootstrap(&cut));
    assert_equal(&source, &replica, "after the tail");
    let disk = live_digest(&replica)
        .into_iter()
        .filter(|f| f.contains("diskGiB"))
        .count();
    assert_eq!(disk, 1, "the concurrent write arrived exactly once");
}

/// A cut larger than one part arrives as numbered parts whose running
/// digests chain to the final digest, and reassembles to the same replica.
#[test]
fn a_cut_over_the_part_budget_splits_and_reassembles() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let limits = Limits {
        part_max_len: 900,
        ..Limits::default()
    };
    let cut = cut(&source, &request(&source, None), spool.path(), &limits).unwrap();
    assert!(cut.parts.parts > 1, "{:?}", cut.parts);
    assert_equal(&source, &bootstrap(&cut), "reassembled");
}

/// The manifest names the source, scope and per-graph totals, and its hash
/// names the spool.
#[test]
fn the_manifest_binds_source_scope_and_counts() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let cut = cut(
        &source,
        &request(&source, None),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    let m = &cut.manifest;
    assert_eq!(m.schema, "quipu-asof-share/v1");
    assert_eq!(m.source.store_id, source.store_id().unwrap());
    assert_eq!(m.source.log_epoch, source.log_epoch().unwrap());
    assert_eq!(m.watermark_tx, source.latest_tx_id().unwrap());
    assert_eq!(m.scope, vec![G.to_string()]);
    assert!(m.completeness.valid_time);
    assert_eq!(m.completeness.bytes, "lossless");
    // Four live facts: cpuCores was retracted.
    assert_eq!(m.completeness.graphs[G].records, 4);
    assert!(
        cut.spool
            .to_str()
            .unwrap()
            .contains(cut.manifest_sha256.trim_start_matches("sha256:"))
    );
    // The same source at the same T cuts identically.
    let again = cut_again(&source, spool.path());
    assert_eq!(again.manifest_sha256, cut.manifest_sha256);
    assert_eq!(again.parts.digest, cut.parts.digest);
}

fn cut_again(source: &Store, spool: &Path) -> Cut {
    cut(source, &request(source, None), spool, &Limits::default()).unwrap()
}

fn aborted(result: Result<Cut, CutError>) -> AbortReason {
    match result {
        Err(CutError::Aborted(reason)) => reason,
        other => panic!("expected an abort, got {other:?}"),
    }
}

fn spool_is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().next().is_none()
}

#[test]
fn a_time_ceiling_aborts_the_cut_and_leaves_no_spool() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let limits = Limits {
        read_timeout: std::time::Duration::ZERO,
        ..Limits::default()
    };
    let reason = aborted(cut(&source, &request(&source, None), spool.path(), &limits));
    assert_eq!(reason, AbortReason::TimeCeiling);
    assert!(spool_is_empty(spool.path()));
}

/// WAL growth past the ceiling aborts the cut; afterwards the read
/// transaction is closed, so a checkpoint can complete.
#[test]
fn a_wal_ceiling_aborts_the_cut_and_releases_the_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let (mut source, path) = file_store(dir.path());
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let limits = Limits {
        wal_growth_max_bytes: 0,
        ..Limits::default()
    };
    let reason = aborted(cut_with_control(
        &source,
        &request(&source, None),
        spool.path(),
        &limits,
        |seen| {
            if seen == 0 {
                let mut writer = Store::open(&path).unwrap();
                let host = writer.intern("http://example.org/korimako").unwrap();
                let disk = writer.intern("http://example.org/diskGiB").unwrap();
                writer
                    .transact(
                        &[datum(host, disk, Value::Int(512), TS3, Op::Assert)],
                        TS3,
                        None,
                        None,
                    )
                    .unwrap();
            }
            Ok(())
        },
    ));
    assert_eq!(reason, AbortReason::WalCeiling);
    assert!(spool_is_empty(spool.path()));
    let (busy, _, _): (i64, i64, i64) = source
        .conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!(busy, 0, "a checkpoint is blocked after the abort");
}

#[test]
fn a_full_spool_quota_refuses_the_cut() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let limits = Limits {
        spool_quota_bytes: 1,
        ..Limits::default()
    };
    let reason = aborted(cut(&source, &request(&source, None), spool.path(), &limits));
    assert_eq!(reason, AbortReason::SpoolQuota);
    assert!(spool_is_empty(spool.path()));
}

#[test]
fn invalid_selections_are_refused() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let refuse = |request: Request| {
        assert!(
            matches!(
                cut(&source, &request, spool.path(), &Limits::default()),
                Err(CutError::Refused(_))
            ),
            "{request:?}"
        );
    };
    let mut r = request(&source, None);
    r.graphs = Vec::new();
    refuse(r);
    let mut r = request(&source, None);
    r.graphs = vec![G.into(), G.into()];
    refuse(r);
    let mut r = request(&source, None);
    r.graphs = vec!["http://example.org/graph/unregistered".into()];
    refuse(r);
    let mut r = request(&source, None);
    r.context_graphs = vec![G.into()];
    refuse(r);
    let mut r = request(&source, None);
    r.expected_store_id = "urn:uuid:not-this-store".into();
    refuse(r);
    assert!(spool_is_empty(spool.path()));
}

/// The scan is one sequential pass over facts in rowid order: no index
/// lookups per row and no temporary B-tree, however large the graphs are.
#[test]
fn the_cut_scan_is_one_sequential_pass() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    let mut stmt = source
        .conn
        .prepare(
            "EXPLAIN QUERY PLAN SELECT g, e, a, v, tx, valid_from, \
                    CASE WHEN retracted_tx IS NULL THEN valid_to END \
             FROM facts NOT INDEXED \
             WHERE g IN (1, 2) AND op = 1 AND tx <= ?1 \
               AND (retracted_tx IS NULL OR retracted_tx > ?1) \
             ORDER BY rowid",
        )
        .unwrap();
    let plan: Vec<String> = stmt
        .query_map([1], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(plan, vec!["SCAN facts".to_string()], "{plan:?}");
}

/// A cut pinned at an earlier `T` leaves out an assert committed after `T`;
/// the tail delivers it once.
#[test]
fn a_pinned_cut_leaves_out_later_asserts_for_the_tail() {
    let mut source = Store::open_in_memory().unwrap();
    let g = fixture(&mut source);
    let pinned = source.latest_tx_id().unwrap();
    let host = source.intern("http://example.org/korimako").unwrap();
    let mem = source.intern("http://example.org/memGiB").unwrap();
    source
        .transact_to_graph(
            &[datum(host, mem, Value::Int(32), TS3, Op::Assert)],
            TS3,
            None,
            None,
            g,
        )
        .unwrap();
    let spool = tempfile::tempdir().unwrap();
    let cut = cut(
        &source,
        &request(&source, Some(pinned)),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    assert!(
        !spooled_records(&cut)
            .iter()
            .any(|r| r["attribute"] == "http://example.org/memGiB"),
        "an assert after T is in the cut"
    );
    let replica = replay_onto(&source, cut.manifest.watermark_tx, bootstrap(&cut));
    assert_equal(&source, &replica, "after the tail");
}

/// The applier's digest, verbatim from quipu #803
/// (`applier::share_graph_digest`). It is the oracle here until that PR
/// lands; then this test calls the applier's function directly.
fn applier_share_graph_digest(records: &[&Json]) -> String {
    use sha2::{Digest, Sha256};
    fn canonical(v: &Json) -> String {
        match v {
            Json::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                let body: Vec<String> = keys
                    .into_iter()
                    .map(|k| format!("{}:{}", Json::String(k.clone()), canonical(&map[k])))
                    .collect();
                format!("{{{}}}", body.join(","))
            }
            Json::Array(items) => {
                let body: Vec<String> = items.iter().map(canonical).collect();
                format!("[{}]", body.join(","))
            }
            other => other.to_string(),
        }
    }
    let mut lines: Vec<String> = records.iter().map(|r| canonical(r)).collect();
    lines.sort();
    hex::encode(Sha256::digest(lines.join("\n").as_bytes()))
}

/// The producer's per-graph digest equals the applier's, both when it sorts
/// in memory and when it spills sorted runs to disk and merges them.
#[test]
fn the_graph_digest_is_the_appliers_with_and_without_spilled_runs() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    for run_bytes in [usize::MAX, 64, 700] {
        let spool = tempfile::tempdir().unwrap();
        let limits = Limits {
            digest_run_bytes: run_bytes,
            ..Limits::default()
        };
        let cut = cut(&source, &request(&source, None), spool.path(), &limits).unwrap();
        let records = spooled_records(&cut);
        let refs: Vec<&Json> = records.iter().collect();
        assert_eq!(
            cut.manifest.completeness.graphs[G].digest,
            format!("sha256:{}", applier_share_graph_digest(&refs)),
            "run_bytes {run_bytes}"
        );
        // The run directory is gone; only the spool remains.
        let left: Vec<_> = std::fs::read_dir(spool.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }
}

/// Records carry the /changes transaction fields the applier reads.
#[test]
fn records_carry_their_transaction_time_actor_and_source() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let cut = cut(
        &source,
        &request(&source, None),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    for record in spooled_records(&cut) {
        assert_eq!(record["timestamp"], TS1, "{record}");
        assert!(record.get("actor").is_some() && record.get("source").is_some());
    }
}

/// ROOT is cut only when named, and then equals the source with the tail.
#[test]
fn root_is_cut_when_named_and_tails_to_equality() {
    let mut source = Store::open_in_memory().unwrap();
    let e = source.intern("http://example.org/korimako").unwrap();
    let a = source.intern("http://example.org/name").unwrap();
    source
        .transact(
            &[datum(e, a, Value::Str("korimako".into()), TS1, Op::Assert)],
            TS1,
            None,
            None,
        )
        .unwrap();
    let spool = tempfile::tempdir().unwrap();
    let mut r = request(&source, None);
    r.graphs = vec!["ROOT".into()];
    let cut = cut(&source, &r, spool.path(), &Limits::default()).unwrap();
    assert_eq!(cut.manifest.completeness.graphs["ROOT"].records, 1);
    let records = spooled_records(&cut);
    assert_eq!(records[0]["graph"], "ROOT");
    let b = source.intern("http://example.org/cpuCores").unwrap();
    source
        .transact(
            &[datum(e, b, Value::Int(8), TS2, Op::Assert)],
            TS2,
            None,
            None,
        )
        .unwrap();
    let replica = replay_onto(&source, cut.manifest.watermark_tx, bootstrap(&cut));
    assert_equal(&source, &replica, "ROOT after the tail");
}

/// One slow SQLite step cannot outrun the time ceiling: the progress handler
/// interrupts it mid-statement, without waiting for a 10,000-record check.
#[test]
fn the_time_ceiling_interrupts_a_single_slow_step() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU8, Ordering};
    let source = Store::open_in_memory().unwrap();
    let slow = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000000) \
                SELECT COUNT(*) FROM n";
    let run = |timeout: std::time::Duration| {
        let flag = Arc::new(AtomicU8::new(0));
        let limits = Limits {
            read_timeout: timeout,
            ..Limits::default()
        };
        let guard = crate::asof_share::ReadPhaseGuard::install(
            &source,
            &crate::asof_share::PinnedSince::now(&source).unwrap(),
            &limits,
            Arc::clone(&flag),
        )
        .unwrap();
        let started = std::time::Instant::now();
        let result: Result<i64, _> = source.conn.query_row(slow, [], |r| r.get(0));
        drop(guard);
        (
            result.is_ok(),
            flag.load(Ordering::Acquire),
            started.elapsed(),
        )
    };
    let (ok, flag, took) = run(std::time::Duration::ZERO);
    assert!(!ok, "the step ran to completion");
    assert_eq!(flag, 1, "interrupted by the time ceiling");
    assert!(took < std::time::Duration::from_secs(1), "{took:?}");
    // Control: removed on drop, so the same step now completes.
    let done: i64 = source.conn.query_row(slow, [], |r| r.get(0)).unwrap();
    assert_eq!(done, 5_000_000);
}

/// grant's counterexample: moving an IRI between scope and context must
/// change the scope digest; reordering a list must not.
#[test]
fn the_scope_digest_binds_each_list_separately() {
    use crate::asof_share::scope_digest;
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
    assert_ne!(
        scope_digest(&s(&["urn:a"]), &s(&["urn:b", "urn:c"])),
        scope_digest(&s(&["urn:a", "urn:b"]), &s(&["urn:c"])),
        "boundary shift collided"
    );
    assert_ne!(
        scope_digest(&s(&["urn:a"]), &s(&[])),
        scope_digest(&s(&[]), &s(&["urn:a"])),
        "a list swap collided"
    );
    assert_eq!(
        scope_digest(&s(&["urn:b", "urn:a"]), &s(&["urn:d", "urn:c"])),
        scope_digest(&s(&["urn:a", "urn:b"]), &s(&["urn:c", "urn:d"])),
        "order changed the digest"
    );
}

/// A cut with no records at all still meets the final ceiling check before
/// any manifest exists.
#[test]
fn an_empty_cut_past_its_time_ceiling_is_aborted_without_a_spool() {
    let mut source = Store::open_in_memory().unwrap();
    source.graph_create(G).unwrap();
    let e = source.intern("http://example.org/x").unwrap();
    let a = source.intern("http://example.org/y").unwrap();
    source
        .transact(
            &[datum(e, a, Value::Int(1), TS1, Op::Assert)],
            TS1,
            None,
            None,
        )
        .unwrap();
    let spool = tempfile::tempdir().unwrap();
    let limits = Limits {
        read_timeout: std::time::Duration::ZERO,
        ..Limits::default()
    };
    let reason = aborted(cut(&source, &request(&source, None), spool.path(), &limits));
    assert_eq!(reason, AbortReason::TimeCeiling);
    assert!(spool_is_empty(spool.path()));
}

/// With no allowance (the disk floor above any free space) the cut is
/// refused before its read transaction opens.
#[test]
fn no_disk_allowance_refuses_before_reading() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let limits = Limits {
        disk_floor_bytes: u64::MAX,
        ..Limits::default()
    };
    let mut reads = 0;
    let reason = aborted(cut_with_control(
        &source,
        &request(&source, None),
        spool.path(),
        &limits,
        |_| {
            reads += 1;
            Ok(())
        },
    ));
    assert_eq!(reason, AbortReason::SpoolQuota);
    assert_eq!(reads, 0, "the read phase started");
    assert!(spool_is_empty(spool.path()));
}

/// Bytes anywhere under the spool directory (a nested run directory, say)
/// count against the quota.
#[test]
fn nested_spool_bytes_count_against_the_quota() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    std::fs::create_dir(spool.path().join("digest-runs-old")).unwrap();
    std::fs::write(spool.path().join("digest-runs-old/run-0"), vec![b'x'; 4096]).unwrap();
    let limits = Limits {
        spool_quota_bytes: 4096,
        ..Limits::default()
    };
    let reason = aborted(cut(&source, &request(&source, None), spool.path(), &limits));
    assert_eq!(reason, AbortReason::SpoolQuota);
}

/// Each record carries its own transaction's time, across transactions with
/// different times, so the per-transaction metadata cache cannot go stale.
#[test]
fn each_record_carries_its_own_transactions_time() {
    let mut source = Store::open_in_memory().unwrap();
    let g = source.graph_create(G).unwrap();
    let e = source.intern("http://example.org/korimako").unwrap();
    let a = source.intern("http://example.org/cpuCores").unwrap();
    let b = source.intern("http://example.org/memGiB").unwrap();
    source
        .transact_to_graph(
            &[datum(e, a, Value::Int(4), TS1, Op::Assert)],
            TS1,
            None,
            None,
            g,
        )
        .unwrap();
    source
        .transact_to_graph(
            &[datum(e, b, Value::Int(32), TS2, Op::Assert)],
            TS2,
            None,
            None,
            g,
        )
        .unwrap();
    let spool = tempfile::tempdir().unwrap();
    let cut = cut(
        &source,
        &request(&source, None),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    for record in spooled_records(&cut) {
        let want = if record["attribute"] == "http://example.org/cpuCores" {
            TS1
        } else {
            TS2
        };
        assert_eq!(record["timestamp"], want, "{record}");
    }
}

/// The record struct serializes to exactly the canonical line a `Value`
/// with sorted keys gives, including null fields and nested values.
#[test]
fn an_assert_record_serializes_as_the_canonical_line() {
    use crate::asof_share::AssertRecord;
    let value = serde_json::json!({"bytes_len": 3, "base64": "AJ/u"});
    for (actor, valid_to) in [
        (None, None),
        (
            Some("malcolm".to_string()),
            Some("2026-12-31T00:00:00Z".to_string()),
        ),
    ] {
        let record = AssertRecord {
            actor: &actor,
            attribute: "http://example.org/body",
            declared: None,
            entity: "http://example.org/\"quoted\" é",
            graph: "ROOT",
            op: "assert",
            source: &None,
            timestamp: &Some(TS1.to_string()),
            tx: 42,
            valid_from: TS1,
            valid_to: &valid_to,
            value: &value,
        };
        let want = serde_json::json!({
            "op": "assert",
            "tx": 42,
            "timestamp": TS1,
            "actor": actor,
            "source": null,
            "graph": "ROOT",
            "entity": "http://example.org/\"quoted\" é",
            "attribute": "http://example.org/body",
            "value": value,
            "valid_from": TS1,
            "valid_to": valid_to,
        })
        .to_string();
        assert_eq!(serde_json::to_string(&record).unwrap(), want);
    }
}

/// grant's R2: merging digest runs and writing the last part happen after
/// the read transaction closes, so they never pin the WAL. At that point a
/// TRUNCATE checkpoint from another connection completes.
#[test]
fn digest_merging_runs_after_the_read_transaction_closes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut source, path) = file_store(dir.path());
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let limits = Limits {
        digest_run_bytes: 64,
        ..Limits::default()
    };
    let mut checked = None;
    let mut inside = None;
    cut_with_control(
        &source,
        &request(&source, None),
        spool.path(),
        &limits,
        |seen| {
            let other = rusqlite::Connection::open(&path).unwrap();
            // Write so the WAL has frames a checkpoint must move past the reader.
            other
                .execute_batch("CREATE TABLE IF NOT EXISTS t(x); INSERT INTO t VALUES (1);")
                .unwrap();
            let busy: i64 = other
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
                .unwrap();
            if seen == crate::asof_share::AFTER_READ {
                checked = Some(busy);
            } else if inside.is_none() {
                inside = Some(busy);
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        inside,
        Some(1),
        "control: while reading, the snapshot blocks it"
    );
    assert_eq!(
        checked,
        Some(0),
        "after the read closed, nothing pins the WAL"
    );
}

/// Live facts of one graph only, by the same canonical form as `live_digest`.
fn graph_digest(store: &Store, graph: &str) -> std::collections::BTreeSet<String> {
    let prefix = format!("{graph} ");
    live_digest(store)
        .into_iter()
        .filter(|line| line.starts_with(&prefix))
        .collect()
}

/// s24.1.1: a frozen graph is cut from its mounted pack as of T, so a replica
/// bootstrapped from the cut equals the graph as it was before the freeze.
/// The freeze moved the rows out of main; without the pack read the replica
/// would hold nothing for the graph.
#[test]
fn a_frozen_graph_is_cut_from_its_pack() {
    let dir = tempfile::tempdir().unwrap();
    let (mut source, path) = file_store(dir.path());
    fixture(&mut source);
    let before = graph_digest(&source, G);
    assert!(!before.is_empty(), "fixture wrote nothing to G");
    let report = source
        .freeze_graph(G, dir.path().to_str().unwrap(), TS3, None)
        .unwrap();
    assert!(report.facts > 0, "the freeze moved rows: {report:?}");
    let spool = tempfile::tempdir().unwrap();
    let first = cut(
        &source,
        &request(&source, None),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    let frozen = first.manifest.completeness.graphs[G]
        .frozen
        .clone()
        .expect("the manifest names the pack");
    assert_eq!(frozen["pack_content_hash"], report.content_hash);
    let replica = bootstrap(&first);
    assert_eq!(
        graph_digest(&replica, G),
        before,
        "replica equals the pre-freeze graph"
    );
    // The same after reopening, when the pack is mounted from the registry.
    drop(source);
    let reopened = Store::open(&path).unwrap();
    let again = cut(
        &reopened,
        &request(&reopened, None),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(graph_digest(&bootstrap(&again), G), before, "after reopen");
}

/// A pack whose content no longer matches its recorded hash refuses the cut;
/// it is never cut without that graph or from an unverified pack.
#[test]
fn a_frozen_graph_whose_pack_fails_verification_refuses_the_cut() {
    let dir = tempfile::tempdir().unwrap();
    let (mut source, _path) = file_store(dir.path());
    fixture(&mut source);
    source
        .freeze_graph(G, dir.path().to_str().unwrap(), TS3, None)
        .unwrap();
    source
        .conn
        .execute(
            "UPDATE frozen_packs SET content_hash = 'sha256:00' WHERE graph_iri = ?1",
            [G],
        )
        .unwrap();
    let spool = tempfile::tempdir().unwrap();
    let result = cut(
        &source,
        &request(&source, None),
        spool.path(),
        &Limits::default(),
    );
    assert!(matches!(result, Err(CutError::Refused(_))), "{result:?}");
    assert!(spool_is_empty(spool.path()));
}

/// s24.1.1 epoch conformance: a follower bootstrapped before another graph is
/// frozen sees the next page name a new log epoch, refuses to splice, and a
/// fresh cut (now reading that graph from its pack) equals the source again.
#[test]
fn a_freeze_after_bootstrap_changes_the_epoch_and_a_fresh_cut_reequals() {
    let dir = tempfile::tempdir().unwrap();
    let (mut source, _path) = file_store(dir.path());
    fixture(&mut source);
    let before = graph_digest(&source, G);
    let spool = tempfile::tempdir().unwrap();
    let first = cut(
        &source,
        &request(&source, None),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    let epoch = first.manifest.source.log_epoch.clone();
    source
        .freeze_graph(G, dir.path().to_str().unwrap(), TS3, None)
        .unwrap();
    let page = source
        .changes_after(
            first.manifest.watermark_tx,
            10,
            Capture::OldAndNewValues,
            None,
        )
        .unwrap()
        .to_json();
    assert_ne!(
        page["source"]["log_epoch"], epoch,
        "the freeze moved rows, so the follower's next page names a new epoch"
    );
    // The follower refuses to splice and bootstraps again.
    let second = cut(
        &source,
        &request(&source, None),
        spool.path(),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(
        second.manifest.source.log_epoch,
        page["source"]["log_epoch"]
    );
    assert_eq!(graph_digest(&bootstrap(&second), G), before);
}

const G2: &str = "http://example.org/graph/notes";

/// A frozen graph's live facts, read from its mounted pack in the same
/// canonical form as `live_digest`. The pack keeps its own term ids, so every
/// id resolves through the pack's terms, never main's.
fn pack_digest(store: &Store, alias: &str, graph: &str) -> std::collections::BTreeSet<String> {
    let term = |id: i64| -> String {
        store
            .conn
            .query_row(
                &format!("SELECT iri FROM {alias}.terms WHERE id = ?1"),
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    let mut stmt = store
        .conn
        .prepare(&format!(
            "SELECT e, a, v, valid_from, valid_to FROM {alias}.facts \
             WHERE op = 1 AND retracted_tx IS NULL \
               AND g = (SELECT id FROM {alias}.terms WHERE iri = ?1)"
        ))
        .unwrap();
    type Row = (i64, i64, Vec<u8>, String, Option<String>);
    let rows: Vec<Row> = stmt
        .query_map([graph], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    rows.into_iter()
        .map(|(e, a, v, from, to)| {
            let value = match Value::from_bytes(&v).unwrap() {
                Value::Ref(id) => format!("ref:{}", term(id)),
                Value::Bytes(b) => format!("bytes:{b:?}"),
                other => format!("{other:?}"),
            };
            format!("{graph} {} {} {value} [{from}, {to:?})", term(e), term(a))
        })
        .collect()
}

fn note(store: &mut Store, text: &str, timestamp: &str) {
    let g = store.graph_create(G2).unwrap();
    let subject = store.intern("http://example.org/note").unwrap();
    let body = store.intern("http://example.org/text").unwrap();
    store
        .transact_to_graph(
            &[datum(
                subject,
                body,
                Value::Str(text.into()),
                timestamp,
                Op::Assert,
            )],
            timestamp,
            None,
            None,
            g,
        )
        .unwrap();
}

fn both(store: &Store) -> Request {
    Request {
        graphs: vec![G.into(), G2.into()],
        ..request(store, None)
    }
}

/// s24.1.1 DELIVER 2, the whole sequence: source freeze, the epoch change on
/// the follower's next page, a refusal to splice, a re-bootstrap from the cut
/// at N, the tail resumed from N, and a follower equal to the source in every
/// named graph, the frozen one included (read from its pack, since main no longer holds
/// it). Control: with no freeze, the first bootstrap already equals.
#[test]
fn a_follower_rebootstraps_across_a_freeze_and_equals_every_named_graph() {
    let dir = tempfile::tempdir().unwrap();
    let (mut source, _path) = file_store(dir.path());
    fixture(&mut source);
    note(&mut source, "before the freeze", TS2);
    let spool = tempfile::tempdir().unwrap();

    let first = cut(&source, &both(&source), spool.path(), &Limits::default()).unwrap();
    assert_equal(&source, &bootstrap(&first), "control: no freeze");
    let held_epoch = first.manifest.source.log_epoch.clone();

    let report = source
        .freeze_graph(G, dir.path().to_str().unwrap(), TS3, None)
        .unwrap();
    assert!(
        graph_digest(&source, G).is_empty(),
        "the freeze emptied main of G"
    );
    let page = source
        .changes_after(
            first.manifest.watermark_tx,
            10,
            Capture::OldAndNewValues,
            None,
        )
        .unwrap()
        .to_json();
    // The follower compares the page's epoch with the one it holds; on a
    // mismatch it refuses to splice and bootstraps again.
    assert_ne!(page["source"]["log_epoch"], held_epoch);

    let second = cut(&source, &both(&source), spool.path(), &Limits::default()).unwrap();
    assert_eq!(
        second.manifest.source.log_epoch,
        page["source"]["log_epoch"]
    );
    let n = second.manifest.watermark_tx;
    note(&mut source, "after N", TS3);
    let follower = replay_onto(&source, n, bootstrap(&second));

    let frozen = pack_digest(&source, &report.alias, G);
    assert!(!frozen.is_empty(), "instrument: the pack digest sees G");
    let mut whole = live_digest(&source);
    whole.extend(frozen);
    let got = live_digest(&follower);
    // The cut carries the graphs it names. The source's own record of the
    // freeze lives in its graph-metadata graph, which no cut names; the
    // follower learns the freeze from the manifest's `frozen` field instead.
    // Pin that this is the ONLY difference outside the named graphs.
    let named = |line: &&String| [G, G2].iter().any(|g| line.starts_with(&format!("{g} ")));
    let (want, outside): (std::collections::BTreeSet<String>, Vec<String>) = {
        let (named_lines, rest): (Vec<_>, Vec<_>) = whole.iter().partition(named);
        (
            named_lines.into_iter().cloned().collect(),
            rest.into_iter().cloned().collect(),
        )
    };
    assert!(
        !outside.is_empty(),
        "control: the freeze wrote its metadata"
    );
    assert!(
        outside
            .iter()
            .all(|line| line.starts_with("urn:quipu:graph:meta ")),
        "only graph metadata lies outside the cut: {outside:#?}"
    );
    assert!(
        got.iter().all(|line| named(&line)),
        "the follower holds only named graphs"
    );
    let missing: Vec<_> = want.difference(&got).collect();
    let extra: Vec<_> = got.difference(&want).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "follower diverges from the whole source\n  missing: {missing:#?}\n  extra: {extra:#?}"
    );
    assert!(
        got.iter().any(|line| line.contains("after N")),
        "the tail arrived"
    );
}

/// What each of G's records says about where its fact came from, keyed by the
/// fact itself: `(tx, timestamp, actor, source)`.
fn provenance_of_g(cut: &Cut) -> std::collections::BTreeMap<String, (Json, Json, Json, Json)> {
    spooled_records(cut)
        .into_iter()
        .filter(|r| r["graph"] == G)
        .map(|r| {
            let key = format!("{} {} {}", r["entity"], r["attribute"], r["value"]);
            (
                key,
                (
                    r["tx"].clone(),
                    r["timestamp"].clone(),
                    r["actor"].clone(),
                    r["source"].clone(),
                ),
            )
        })
        .collect()
}

/// FALSIFIER (s24.1.1 review, ruled (B1)): a pack numbers its transactions
/// itself (`freeze_io::export_graph_history` re-inserts them), so a pack row's
/// `tx` is file-local and the original main id is gone. A frozen graph's
/// records keep their timestamp, actor and source (read from the PACK, never
/// borrowed from main's transaction with the same number), and all carry ONE
/// main transaction F: the freeze, later than every original, which no other
/// record of the cut uses (an applier buckets records by `tx`).
#[test]
fn a_frozen_graphs_records_keep_their_provenance_and_carry_the_freeze_tx() {
    let dir = tempfile::tempdir().unwrap();
    let (mut source, _path) = file_store(dir.path());
    // Unrelated transactions FIRST, so G's main transaction ids are not the
    // ids its pack will number them with (1, 2, ...). Without this the two
    // numberings coincide and the test passes whichever one the cut reads.
    for i in 0..3 {
        note(&mut source, &format!("unrelated {i}"), TS2);
    }
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let before = cut(&source, &both(&source), spool.path(), &Limits::default()).unwrap();
    let want = provenance_of_g(&before);
    assert!(!want.is_empty(), "instrument: the pre-freeze cut carries G");
    assert!(
        want.values().all(|(tx, ..)| tx.as_i64().unwrap() > 3),
        "control: G's main transaction ids are not the pack's 1, 2, ..."
    );
    source
        .freeze_graph(G, dir.path().to_str().unwrap(), TS3, None)
        .unwrap();
    let after = cut(&source, &both(&source), spool.path(), &Limits::default()).unwrap();
    let got = provenance_of_g(&after);
    assert_eq!(
        got.keys().collect::<Vec<_>>(),
        want.keys().collect::<Vec<_>>(),
        "control: the same live facts of G"
    );
    for (fact, was) in &want {
        let (_, timestamp, actor, source) = &got[fact];
        assert_eq!(
            (timestamp, actor, source),
            (&was.1, &was.2, &was.3),
            "timestamp/actor/source of {fact} changed across the freeze"
        );
    }
    let txs: std::collections::BTreeSet<i64> =
        got.values().map(|(tx, ..)| tx.as_i64().unwrap()).collect();
    assert_eq!(txs.len(), 1, "every frozen record carries one tx: {txs:?}");
    let f = *txs.iter().next().unwrap();
    let latest_original = want
        .values()
        .map(|(tx, ..)| tx.as_i64().unwrap())
        .max()
        .unwrap();
    assert!(f > latest_original, "F={f} is after every original tx");
    assert!(f <= after.manifest.watermark_tx, "F={f} is within the cut");
    let others: Vec<Json> = spooled_records(&after)
        .into_iter()
        .filter(|r| r["graph"] != G && r["tx"] == f)
        .collect();
    assert!(
        others.is_empty(),
        "no other graph's record shares F: {others:#?}"
    );
}

/// FALSIFIER (wu's s24.1.1 condition): the graph-metadata graph is
/// source-local, and a freeze writes it in transaction F, so a cut naming it
/// would mix its records into F's bucket with the frozen rows. It is refused
/// in the scope and as a context graph, and the same request without it is
/// served (control).
#[test]
fn the_graph_metadata_graph_is_never_cut() {
    let dir = tempfile::tempdir().unwrap();
    let (mut source, _path) = file_store(dir.path());
    fixture(&mut source);
    note(&mut source, "a note", TS2);
    source
        .freeze_graph(G, dir.path().to_str().unwrap(), TS3, None)
        .unwrap();
    let spool = tempfile::tempdir().unwrap();
    let meta = crate::namespace::META_GRAPH_IRI.to_string();
    let mut in_scope = both(&source);
    in_scope.graphs.push(meta.clone());
    let mut in_context = both(&source);
    in_context.context_graphs.push(meta);
    for (name, request) in [("scope", in_scope), ("context", in_context)] {
        let result = cut(&source, &request, spool.path(), &Limits::default());
        assert!(
            matches!(&result, Err(e) if format!("{e:?}").contains("graph-metadata")),
            "{name}: the meta graph was cut: {:?}",
            result.map(|c| c.manifest.watermark_tx)
        );
    }
    assert!(cut(&source, &both(&source), spool.path(), &Limits::default()).is_ok());
}

/// FALSIFIER (s24.1.1 review): a pack keeps no main transaction ids, so a cut
/// as of a transaction BEFORE a scoped graph was frozen cannot say which of
/// its rows existed then. It must refuse, as `as_of_tx` does over attachments,
/// rather than return the graph's whole frozen content.
#[test]
fn a_cut_from_before_a_scoped_graphs_freeze_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (mut source, _path) = file_store(dir.path());
    fixture(&mut source);
    note(&mut source, "at T", TS2);
    let spool = tempfile::tempdir().unwrap();
    let early = cut(&source, &both(&source), spool.path(), &Limits::default()).unwrap();
    let t = early.manifest.watermark_tx;
    note(&mut source, "between T and the freeze", TS2);
    source
        .freeze_graph(G, dir.path().to_str().unwrap(), TS3, None)
        .unwrap();
    let mut at_t = both(&source);
    at_t.tx = Some(t);
    let result = cut(&source, &at_t, spool.path(), &Limits::default());
    assert!(
        result.is_err(),
        "a cut at T={t}, before G was frozen, must be refused, not served from the pack"
    );
    // Control: the same request at the head is served.
    assert!(cut(&source, &both(&source), spool.path(), &Limits::default()).is_ok());
}

/// FALSIFIER for the per-scan lookup cache (s24.1.1): main and a pack number
/// their transactions independently, so the cut must not carry a metadata
/// lookup from one scan into the next. Arranged so they collide: G2's only row
/// is main tx 1, scanned last from main, and the pack's first row is its own
/// tx 1. A carried lookup would stamp G's rows with G2's note timestamp.
#[test]
fn a_frozen_scan_never_reuses_main_metadata_for_its_own_tx_numbers() {
    const NOTE_TS: &str = "2026-05-05T00:00:00Z";
    let dir = tempfile::tempdir().unwrap();
    let (mut source, _path) = file_store(dir.path());
    note(&mut source, "main tx 1", NOTE_TS);
    fixture(&mut source);
    let spool = tempfile::tempdir().unwrap();
    let before = cut(&source, &both(&source), spool.path(), &Limits::default()).unwrap();
    let notes: Vec<Json> = spooled_records(&before)
        .into_iter()
        .filter(|r| r["graph"] == G2)
        .collect();
    assert_eq!(
        (notes.len(), notes[0]["tx"].as_i64()),
        (1, Some(1)),
        "control: G2's only row is main tx 1"
    );
    let want = provenance_of_g(&before);
    source
        .freeze_graph(G, dir.path().to_str().unwrap(), TS3, None)
        .unwrap();
    let after = cut(&source, &both(&source), spool.path(), &Limits::default()).unwrap();
    for (fact, (_, timestamp, ..)) in provenance_of_g(&after) {
        assert_ne!(timestamp, NOTE_TS, "{fact} borrowed main tx 1's metadata");
        assert_eq!(timestamp, want[&fact].1, "{fact} timestamp");
    }
}

/// The cut's allowance covers every byte it writes: the spool's parts and
/// every sorted digest run, the residual run spilled at the merge included.
/// The smallest quota a cut succeeds under is exactly that sum. One byte less
/// is refused as `spool_quota` with nothing left behind; at it the cut is the
/// unbounded one.
#[test]
fn the_smallest_sufficient_quota_is_every_byte_the_cut_writes() {
    let mut source = Store::open_in_memory().unwrap();
    fixture(&mut source);
    for run_bytes in [64, 700] {
        let limits = |quota| Limits {
            digest_run_bytes: run_bytes,
            spool_quota_bytes: quota,
            ..Limits::default()
        };
        let try_cut = |quota| {
            let spool = tempfile::tempdir().unwrap();
            let result = cut(
                &source,
                &request(&source, None),
                spool.path(),
                &limits(quota),
            );
            (spool, result)
        };
        let (_keep, unbounded) = try_cut(u64::MAX);
        let unbounded = unbounded.unwrap();
        let records = spooled_records(&unbounded);
        let parts = std::fs::metadata(&unbounded.spool).unwrap().len();
        // Every record line reaches a run once a graph has spilled, and each
        // is written with its newline.
        let runs: u64 = records
            .iter()
            .map(|r| serde_json::to_string(r).unwrap().len() as u64 + 1)
            .sum();
        let need = parts + runs;
        let (mut low, mut high) = (1, need * 2);
        while low < high {
            let mid = low + (high - low) / 2;
            if try_cut(mid).1.is_ok() {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        assert_eq!(low, need, "run_bytes {run_bytes}: the smallest quota");

        let (spool, short) = try_cut(need - 1);
        assert_eq!(aborted(short), AbortReason::SpoolQuota);
        assert!(spool_is_empty(spool.path()), "run_bytes {run_bytes}");

        let (spool, exact) = try_cut(need);
        let exact = exact.unwrap();
        assert_eq!(
            exact.manifest.completeness.graphs[G].digest,
            unbounded.manifest.completeness.graphs[G].digest
        );
        assert_eq!(spooled_records(&exact), records);
        let left: Vec<_> = std::fs::read_dir(spool.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "only the spool remains: {left:?}");
    }
}
