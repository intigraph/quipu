//! Opt-in disposable paired measurement. Never compiled into the library ABI.
use super::*;
use crate::store::attested_write::census_observer::tests::FIXED;
use crate::store::attested_write::tests::{proposal, ready, sign};
use crate::verdict_schemes::webauthn_tests::Authenticator;
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::io::Write;
use std::sync::Arc;
use std::time::Instant;

struct Armed;
impl Armed {
    fn new(observer: Arc<Observer>) -> Self {
        super::super::TEST_OBSERVER.with(|s| assert!(s.replace(Some(observer)).is_none()));
        Self
    }
}
impl Drop for Armed {
    fn drop(&mut self) {
        super::super::TEST_OBSERVER.with(|s| s.replace(None));
        FIXED.with(|s| s.set(false));
    }
}

#[derive(Default)]
struct Trace {
    digest: Sha256,
    statements: u64,
    start: Option<Instant>,
    reservation_ns: Option<u128>,
}
thread_local! {
    static TRACE: RefCell<Trace> = RefCell::new(Trace::default());
}

fn trace(event: TraceEvent<'_>) {
    TRACE.with(|cell| {
        let mut state = cell.borrow_mut();
        match event {
            TraceEvent::Stmt(statement, _) => {
                if statement.sql() == "UPDATE attest_switch SET enabled=enabled WHERE id=1" {
                    state.start = Some(Instant::now());
                }
                let sql = statement.expanded_sql().expect("expanded SQL");
                state.digest.update((sql.len() as u64).to_le_bytes());
                state.digest.update(sql.as_bytes());
                state.statements += 1;
            }
            TraceEvent::Profile(statement, _) => {
                let sql = statement.sql();
                if sql.trim().eq_ignore_ascii_case("RELEASE quipu_attest") {
                    state.reservation_ns = state.start.map(|start| start.elapsed().as_nanos());
                }
            }
            _ => {}
        }
    });
}

fn system_receipt() -> serde_json::Value {
    json!({
        "process_status": std::fs::read_to_string("/proc/self/status").unwrap(),
        "process_io": std::fs::read_to_string("/proc/self/io").unwrap(),
    })
}

/// Deliberately ignored: resource admission and an explicit private output path
/// are required. The normal test suite must not launch a benchmark.
#[test]
#[ignore = "explicit resource-admitted disposable benchmark only"]
fn paired_writer_measurement() {
    super::durable::qualification::require_release_build(cfg!(debug_assertions));
    let output = std::env::var("QUIPU_PAIRED_OUTPUT").expect("private output file");
    let source = std::env::var("QUIPU_PAIRED_SOURCE").expect("exact source revision");
    assert_eq!(source.len(), 40);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut out = options.open(output).unwrap();
    let begin = Instant::now();
    writeln!(out, "{}", json!({"kind":"method", "source":source,
        "samples_per_arm_case":1000, "blocks":2, "samples_per_block":500,
        "order":[[false,true],[true,false]], "clock":"fixed disposable clock",
        "reservation":"UPDATE start through outer RELEASE profile; includes acquisition and trace overhead",
        "storage":"VACUUM copies of identical signed-challenge seed; local disposable files",
        "coverage":"capture-observed only; no complete enrollment or classification",
        "before":system_receipt()})).unwrap();
    for case in ["success", "refusal", "no-data", "queue-contention"] {
        let mut timings: [Vec<(u128, u128)>; 2] = std::array::from_fn(|_| Vec::new());
        for block in 0..2 {
            assert!(begin.elapsed().as_secs() < 300, "five-minute run ceiling");
            let dir = tempfile::tempdir().unwrap();
            let auth = Authenticator::es256();
            FIXED.with(|s| s.set(true));
            let mut seed = ready(&auth);
            let mut inputs = Vec::new();
            for n in 0..500 {
                let mut proposed = proposal("same bounded fixture input");
                proposed.datums[0].s = format!("urn:example:paired:{n}");
                proposed.expect[1].s = proposed.datums[0].s.clone();
                let challenge = seed.attest_challenge(&proposed).unwrap();
                let signed = sign(&auth, &challenge, n + 1);
                inputs.push((challenge, signed));
            }
            let mut paired = Vec::new();
            for armed in if block == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                let path = dir.path().join(if armed { "on.db" } else { "off.db" });
                seed.conn
                    .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
                    .unwrap();
                let mut store = Store::open(path.to_str().unwrap()).unwrap();
                store.set_base_ns(crate::namespace::DEFAULT_BASE_NS);
                if case == "refusal" {
                    store.governance_config_mut().enforce_authority = true;
                    store.set_principal_chain(vec!["nobody".into()]);
                }
                let observer = Arc::new(Observer::prepare_native_capture(&store, 1).unwrap());
                let _guard = armed.then(|| Armed::new(observer.clone()));
                FIXED.with(|s| s.set(true));
                // Deterministic queue-lock contention, not a competing SQLite writer.
                let lock = (armed && case == "queue-contention")
                    .then(|| observer.native.rows.lock().unwrap());
                let mut outcomes = Vec::new();
                let mut wall_ns = 0u128;
                let before = system_receipt();
                for (n, (challenge, signed)) in inputs.iter().enumerate() {
                    assert!(begin.elapsed().as_secs() < 300, "five-minute run ceiling");
                    TRACE.with(|s| *s.borrow_mut() = Trace::default());
                    store.conn.trace_v2(
                        TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
                        Some(trace),
                    );
                    let start = Instant::now();
                    let result = if case == "no-data" {
                        store
                            .attest_atomic(|_, _| Ok(((), None, None)))
                            .map(|()| Vec::new())
                    } else {
                        store
                            .attest_commit(&challenge.nonce, &signed.as_assertion())
                            .map(|receipt| serde_json::to_vec(&receipt).unwrap())
                    };
                    let elapsed = start.elapsed().as_nanos();
                    wall_ns += elapsed;
                    store.conn.trace_v2(TraceEventCodes::empty(), None);
                    assert_eq!(result.is_err(), case == "refusal");
                    let result_bytes = result.unwrap_or_else(|e| e.to_string().into_bytes());
                    let (digest, statements, reservation) = TRACE.with(|s| {
                        let state = s.replace(Trace::default());
                        (
                            format!("{:x}", state.digest.finalize()),
                            state.statements,
                            state.reservation_ns.expect("reservation end observed"),
                        )
                    });
                    timings[usize::from(armed)].push((reservation, elapsed));
                    outcomes.push((
                        digest.clone(),
                        format!("{:x}", Sha256::digest(&result_bytes)),
                    ));
                    let mut copied_datums = 0;
                    let mut copied_bytes = 0;
                    if armed && case != "queue-contention" && case != "no-data" {
                        let Read::Capture(capture) = observer.try_take_native() else {
                            panic!("capture lost")
                        };
                        copied_datums = capture.incoming.len();
                        copied_bytes = capture
                            .incoming
                            .iter()
                            .map(|d| {
                                value_bytes(&d.value)
                                    + d.valid_from.len()
                                    + d.valid_to.as_ref().map_or(0, String::len)
                            })
                            .sum::<usize>();
                    }
                    while matches!(observer.try_take(), super::super::Read::Observation(_)) {}
                    writeln!(
                        out,
                        "{}",
                        json!({"kind":"sample", "case":case,"block":block,
                        "on":armed,"sample":n,"wall_ns":elapsed,"reservation_ns":reservation,
                        "sql_digest":digest,"statements":statements,"copied_datums":copied_datums,
                        "copied_value_time_bytes":copied_bytes})
                    )
                    .unwrap();
                }
                drop(lock);
                assert_eq!(
                    observer.health().dropped,
                    if armed && case == "queue-contention" {
                        500
                    } else {
                        0
                    }
                );
                writeln!(
                    out,
                    "{}",
                    json!({"kind":"arm", "case":case,"block":block,"on":armed,
                    "wall_ns":wall_ns,"completed":500,"drops":observer.health().dropped,
                    "database_bytes":std::fs::metadata(&path).unwrap().len(),
                    "before":before,"after":system_receipt()})
                )
                .unwrap();
                paired.push(outcomes);
            }
            assert_eq!(paired[0], paired[1], "SQL/bindings or return bytes changed");
            writeln!(
                out,
                "{}",
                json!({"kind":"parity", "case":case,"block":block,"equal":true})
            )
            .unwrap();
        }
        let mut tails = [0u128; 2];
        let mut walls = [0u128; 2];
        for (arm, times) in timings.iter_mut().enumerate() {
            assert_eq!(times.len(), 1000);
            times.sort_unstable();
            tails[arm] = times[989].0;
            walls[arm] = times.iter().map(|(_, wall)| wall).sum();
        }
        let pass = tails[1].saturating_sub(tails[0]) <= 2_000_000 && walls[1] * 9 <= walls[0] * 10;
        writeln!(
            out,
            "{}",
            json!({"kind":"case_disposition", "case":case,
            "off_p99_ns":tails[0], "on_p99_ns":tails[1], "numerical_pass":pass})
        )
        .unwrap();
        out.sync_all().unwrap();
        assert!(
            pass,
            "admitted numerical ceiling exceeded; no wider threshold"
        );
    }
    FIXED.with(|s| s.set(false));
    writeln!(out, "{}", json!({"kind":"complete", "elapsed_seconds":begin.elapsed().as_secs_f64(),
        "after":system_receipt(),"incomplete":["cold OS cache", "maximum-size writer", "concurrent SQLite writer", "allocated bytes and isolated copy duration", "separate source-read and durable-sink IO", "pre-index versus indexed migration cost"]})).unwrap();
    out.sync_all().unwrap();
}

#[test]
fn refusal_timer_observes_the_outer_rollback_release() {
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let challenge = store
        .attest_challenge(&proposal("refused fixture"))
        .unwrap();
    store.governance_config_mut().enforce_authority = true;
    store.set_principal_chain(vec!["nobody".into()]);
    TRACE.with(|s| *s.borrow_mut() = Trace::default());
    store.conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(trace),
    );
    assert!(
        store
            .attest_commit(&challenge.nonce, &sign(&auth, &challenge, 1).as_assertion())
            .is_err()
    );
    store.conn.trace_v2(TraceEventCodes::empty(), None);
    assert!(TRACE.with(|s| s.borrow().reservation_ns.is_some()));
}

mod expanded;
