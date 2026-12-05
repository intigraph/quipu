use super::*;
use crate::verdict_schemes::webauthn_tests::Signed;
use ring::rand::{SecureRandom, SystemRandom};
use std::cell::Cell;
use std::sync::mpsc;
use std::time::Duration;

thread_local! { static BUSY: Cell<u64> = const { Cell::new(0) }; }
fn busy(n: i32) -> bool {
    BUSY.with(|s| s.set(s.get() + 1));
    std::thread::sleep(Duration::from_millis(1));
    n < 100
}

fn proposed(template: &Challenge, mode: &str, n: usize) -> crate::store::attested_write::Proposal {
    let mut p = proposal("same bounded fixture input");
    let subject = format!("urn:example:{mode}:{n:04}");
    p.datums[0].s.clone_from(&subject);
    p.expect[1].s.clone_from(&subject);
    let count = match mode {
        "max-captured-writer" => 55,
        "max-admitted-writer" => 64,
        _ => 1,
    };
    if count > 1 {
        let original = p.datums[0].clone();
        p.datums = (0..count)
            .map(|i| {
                let mut d = original.clone();
                if i > 0 {
                    d.p = format!("urn:example:bound:{i:02}");
                }
                d.o = crate::store::attested_write::TypedValue::Str(String::new());
                d
            })
            .collect();
        let mut check = template.clone();
        check.proposal = p.clone();
        let mut remaining = 32768 - check.message().unwrap().len();
        for datum in &mut p.datums {
            let size = remaining.min(4096);
            datum.o = crate::store::attested_write::TypedValue::Str("x".repeat(size));
            remaining -= size;
        }
        assert_eq!(remaining, 0);
        check.proposal = p.clone();
        assert_eq!(check.message().unwrap().len(), 32768);
    }
    p
}

struct Run {
    material: Material,
    pass: bool,
}

fn run(
    out: &mut std::fs::File,
    root: &Path,
    mode: &str,
    rep: usize,
    interleaved: bool,
    auth: &Authenticator,
    base: Option<&Path>,
) -> Run {
    FIXED.with(|s| s.set(true));
    let dir = tempfile::tempdir_in(root).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut seed = if let Some(base) = base {
        let source = Store::open(base.to_str().unwrap()).unwrap();
        let path = dir.path().join("seed.db");
        source
            .conn
            .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
            .unwrap();
        let mut store = Store::open(path.to_str().unwrap()).unwrap();
        store.set_base_ns(crate::namespace::DEFAULT_BASE_NS);
        store
    } else {
        ready(auth)
    };
    let template = seed.attest_challenge(&proposal("template only")).unwrap();
    let inputs: Vec<(Challenge, Signed)> = (0..1064)
        .map(|n| {
            let challenge = seed
                .attest_challenge(&proposed(&template, mode, n))
                .unwrap();
            if mode.starts_with("max-") {
                assert_eq!(challenge.message().unwrap().len(), 32768);
            }
            let signed = sign(
                auth,
                &challenge,
                if base.is_some() { 2_000_000 } else { 1_000_000 } + u32::try_from(n).unwrap(),
            );
            (challenge, signed)
        })
        .collect();
    let paths = [dir.path().join("off.db"), dir.path().join("on.db")];
    let mut stores: Vec<Store> = paths
        .iter()
        .map(|path| {
            seed.conn
                .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
                .unwrap();
            let mut store = Store::open(path.to_str().unwrap()).unwrap();
            store.set_base_ns(crate::namespace::DEFAULT_BASE_NS);
            store
        })
        .collect();
    drop(seed);
    if mode == "index-write" {
        for (on, store) in stores.iter_mut().enumerate() {
            store
                .conn
                .execute_batch("DROP INDEX attest_receipts_source_order")
                .unwrap();
            if on == 1 {
                let before = io();
                let start = Instant::now();
                store
                    .conn
                    .execute_batch(
                        "CREATE INDEX attest_receipts_source_order ON attest_receipts(tx,nonce)",
                    )
                    .unwrap();
                let ns = start.elapsed().as_nanos();
                let after = io();
                let pages: i64 = store.conn.query_row("SELECT rootpage FROM sqlite_schema WHERE name='attest_receipts_source_order'", [], |r| r.get(0)).unwrap();
                emit(
                    out,
                    &json!({"kind":"index_migration","retained_receipts":1064,
                    "elapsed_ns":ns,"index_root_page":pages,"before":before,"after":after}),
                );
            }
        }
    }
    for store in &stores {
        if mode == "sqlite-contention" {
            store.conn.busy_handler(Some(busy)).unwrap();
        }
    }
    let observers: Vec<_> = stores
        .iter()
        .map(|s| Arc::new(Observer::prepare_native_capture(s, 1).unwrap()))
        .collect();
    let mut entropy = [0u8; 8];
    SystemRandom::new().fill(&mut entropy).unwrap();
    let mut rng = u64::from_le_bytes(entropy) | 1;
    emit(
        out,
        &json!({"kind":"order_seed","case":mode,"repetition":rep,"seed":rng}),
    );
    let mut captures = Vec::new();
    let mut parity: [Vec<_>; 2] = std::array::from_fn(|_| Vec::new());
    let mut timings: [Vec<(u128, u128)>; 2] = std::array::from_fn(|_| Vec::new());
    let mut busies = [0u64; 2];
    let mut random_order = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        if rng & 1 == 0 {
            [0usize, 1usize]
        } else {
            [1usize, 0usize]
        }
    };
    // Warm-up is committed identically and never enters reported percentiles.
    let ranges: Vec<_> = std::iter::once((0, 64, true))
        .chain(if interleaved {
            (0..10)
                .map(|i| (64 + i * 100, 64 + (i + 1) * 100, false))
                .collect::<Vec<_>>()
        } else {
            vec![(64, 1064, false)]
        })
        .collect();
    for (block, (lo, hi, warm)) in ranges.into_iter().enumerate() {
        let order = random_order();
        emit(
            out,
            &json!({"kind":"order","case":mode,"repetition":rep,"block":block,"arms":order,"warm":warm}),
        );
        for arm in order {
            let observer_on = arm == 1 && mode != "index-write";
            let _armed = observer_on.then(|| Armed::new(observers[arm].clone()));
            FIXED.with(|s| s.set(true));
            let store = &mut stores[arm];
            let (go, held, worker) = if mode == "sqlite-contention" {
                let path = paths[arm].clone();
                let (go, rx) = mpsc::channel::<()>();
                let (tx, held) = mpsc::channel();
                let worker = std::thread::spawn(move || {
                    let conn = rusqlite::Connection::open(path).unwrap();
                    conn.busy_timeout(Duration::from_millis(500)).unwrap();
                    for () in rx {
                        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
                        tx.send(()).unwrap();
                        std::thread::sleep(Duration::from_millis(4));
                        conn.execute_batch("ROLLBACK").unwrap();
                    }
                });
                (Some(go), Some(held), Some(worker))
            } else {
                (None, None, None)
            };
            let before = io();
            for (n, (challenge, signed)) in inputs.iter().enumerate().take(hi).skip(lo) {
                TRACE.with(|s| *s.borrow_mut() = Trace::default());
                BUSY.with(|s| s.set(0));
                if let Some(go) = &go {
                    go.send(()).unwrap();
                    held.as_ref().unwrap().recv().unwrap();
                }
                store.conn.trace_v2(
                    TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
                    Some(trace),
                );
                let start = Instant::now();
                let receipt = store
                    .attest_commit(&challenge.nonce, &signed.as_assertion())
                    .unwrap();
                let wall = start.elapsed().as_nanos();
                store.conn.trace_v2(TraceEventCodes::empty(), None);
                let state = TRACE.with(|s| s.replace(Trace::default()));
                let hold = state.reservation_ns.unwrap();
                let sql = format!("{:x}", state.digest.finalize());
                let returned = format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&receipt).unwrap())
                );
                let busy = BUSY.with(Cell::get);
                if !warm {
                    timings[arm].push((hold, wall));
                    parity[arm].push((sql.clone(), returned.clone()));
                    busies[arm] += u64::from(busy > 0);
                }
                let mut payload = 0;
                if observer_on && mode != "max-admitted-writer" {
                    let Read::Capture(capture) = observers[arm].try_take_native() else {
                        panic!("native loss")
                    };
                    if mode == "max-captured-writer" {
                        assert_eq!(capture.incoming.len(), 64);
                    }
                    payload = capture
                        .incoming
                        .iter()
                        .map(|d| {
                            value_bytes(&d.value)
                                + d.valid_from.len()
                                + d.valid_to.as_ref().map_or(0, String::len)
                        })
                        .sum::<usize>();
                    if mode == "max-captured-writer" {
                        captures.push(*capture);
                    }
                }
                while matches!(
                    observers[arm].try_take(),
                    super::super::super::super::Read::Observation(_)
                ) {}
                emit(
                    out,
                    &json!({"kind":"sample_v3","case":mode,"repetition":rep,"block":block,"on":arm==1,
                    "observer_on":observer_on,"sample":n,"warm":warm,"reservation_ns":hold,"wall_ns":wall,
                    "sql_digest":sql,"return_digest":returned,"statements":state.statements,
                    "busy_callbacks":busy,"drained_payload_bytes":payload}),
                );
            }
            drop(go);
            if let Some(worker) = worker {
                worker.join().unwrap();
            }
            let after = io();
            emit(
                out,
                &json!({"kind":"arm_io","case":mode,"repetition":rep,"block":block,"on":arm==1,"warm":warm,"before":before,"after":after}),
            );
        }
    }
    assert_eq!(
        parity[0], parity[1],
        "SQL/bindings or native receipt bytes differ"
    );
    let mut p99 = [0; 2];
    let mut wall = [0u128; 2];
    for arm in 0..2 {
        assert_eq!(timings[arm].len(), 1000);
        timings[arm].sort_unstable();
        p99[arm] = timings[arm][989].0;
        wall[arm] = timings[arm].iter().map(|r| r.1).sum();
        let expected = if arm == 1 && mode == "max-admitted-writer" {
            1064
        } else {
            0
        };
        assert_eq!(observers[arm].health().dropped, expected);
    }
    let pass = p99[1].saturating_sub(p99[0]) <= 2_000_000 && wall[1] * 9 <= wall[0] * 10;
    emit(
        out,
        &json!({"kind":"case_v3","case":mode,"repetition":rep,"parity":true,
        "off_p99_ns":p99[0],"on_p99_ns":p99[1],"wall_ns":wall,"numerical_pass":pass,
        "confirmed_busy_samples":busies,"drops_including_warmup":observers[1].health().dropped}),
    );
    let path = dir.path().join("completed.db");
    stores[1]
        .conn
        .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
        .unwrap();
    Run {
        material: Material {
            _dir: dir,
            path,
            auth: Authenticator::es256(),
            captures,
        },
        pass,
    }
}

pub(super) fn measure(
    out: &mut std::fs::File,
    root: &Path,
    mode: &str,
    rep: usize,
    interleaved: bool,
) -> Material {
    let auth = Authenticator::es256();
    let mut result = run(out, root, mode, rep, interleaved, &auth, None);
    result.material.auth = auth;
    result.material
}
pub(super) fn variance(out: &mut std::fs::File, root: &Path, rep: usize) -> (Material, bool) {
    let auth = Authenticator::es256();
    let mut result = run(out, root, "success-variance", rep, true, &auth, None);
    result.material.auth = auth;
    (result.material, result.pass)
}
pub(super) fn index_cost(out: &mut std::fs::File, root: &Path, material: &Material) {
    let result = run(
        out,
        root,
        "index-write",
        0,
        false,
        &material.auth,
        Some(&material.path),
    );
    emit(
        out,
        &json!({"kind":"index_cost_disposition","numerical_pass":result.pass}),
    );
}

#[test]
fn maximum_fixtures_reach_wire_and_native_capture_boundaries() {
    for mode in ["max-captured-writer", "max-admitted-writer"] {
        FIXED.with(|s| s.set(true));
        let auth = Authenticator::es256();
        let mut store = ready(&auth);
        let template = store.attest_challenge(&proposal("template")).unwrap();
        let challenge = store
            .attest_challenge(&proposed(&template, mode, 0))
            .unwrap();
        assert_eq!(challenge.message().unwrap().len(), 32768);
        let observer = Arc::new(Observer::prepare_native_capture(&store, 1).unwrap());
        let _armed = Armed::new(observer.clone());
        store
            .attest_commit(&challenge.nonce, &sign(&auth, &challenge, 1).as_assertion())
            .unwrap();
        if mode == "max-captured-writer" {
            let Read::Capture(capture) = observer.try_take_native() else {
                panic!("capture")
            };
            assert_eq!(capture.incoming().len(), 64);
            capture.verify_receipt(&store, 1).unwrap();
            assert_eq!(observer.health().dropped, 0);
        } else {
            assert_eq!(challenge.proposal.datums.len(), 64);
            assert!(matches!(observer.try_take_native(), Read::Empty));
            assert_eq!(observer.health().dropped, 1);
        }
    }
}
