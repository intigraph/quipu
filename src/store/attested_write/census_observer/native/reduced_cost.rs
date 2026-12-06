//! Single admitted disposable max-capture variance run. Never runtime enrollment.
use super::*;
use crate::store::attested_write::census_observer::tests::FIXED;
use crate::store::attested_write::tests::{proposal, ready, sign};
use crate::verdict_schemes::webauthn_tests::Authenticator;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

#[derive(Default)]
struct Trace {
    hash: Sha256,
    start: Option<Instant>,
    hold: Option<u128>,
}
thread_local! { static TRACE: RefCell<Trace> = RefCell::new(Trace::default()); }
fn trace(event: TraceEvent<'_>) {
    TRACE.with(|cell| {
        let mut state = cell.borrow_mut();
        match event {
            TraceEvent::Stmt(statement, _) => {
                if statement.sql() == "UPDATE attest_switch SET enabled=enabled WHERE id=1" {
                    state.start = Some(Instant::now());
                }
                let sql = statement.expanded_sql().unwrap();
                state.hash.update((sql.len() as u64).to_le_bytes());
                state.hash.update(sql.as_bytes());
            }
            TraceEvent::Profile(statement, _)
                if statement
                    .sql()
                    .trim()
                    .eq_ignore_ascii_case("RELEASE quipu_attest") =>
            {
                state.hold = state.start.map(|start| start.elapsed().as_nanos());
            }
            _ => {}
        }
    });
}
fn emit(out: &mut std::fs::File, value: &serde_json::Value) {
    writeln!(out, "{value}").unwrap();
}
fn proposed(
    template: &crate::store::attested_write::Challenge,
    n: usize,
) -> crate::store::attested_write::Proposal {
    let mut p = proposal("");
    let subject = format!("urn:example:max-capture:{n:04}");
    p.datums[0].s.clone_from(&subject);
    p.expect[1].s = subject;
    let original = p.datums[0].clone();
    p.datums = (0..55)
        .map(|i| {
            let mut datum = original.clone();
            if i > 0 {
                datum.p = format!("urn:example:bound:{i:02}");
            }
            datum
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
    p
}
struct Armed;
impl Drop for Armed {
    fn drop(&mut self) {
        super::super::TEST_OBSERVER.with(|s| s.replace(None));
        FIXED.with(|s| s.set(false));
    }
}
fn repetition(root: &Path, out: &mut std::fs::File, rep: usize) -> bool {
    let _cleanup = Armed;
    FIXED.with(|s| s.set(true));
    let auth = Authenticator::es256();
    let mut seed = ready(&auth);
    let template = seed.attest_challenge(&proposal("template")).unwrap();
    let inputs: Vec<_> = (0..1064)
        .map(|n| {
            let challenge = seed.attest_challenge(&proposed(&template, n)).unwrap();
            assert_eq!(challenge.message().unwrap().len(), 32768);
            let signed = sign(&auth, &challenge, u32::try_from(n + 1).unwrap());
            (challenge, signed)
        })
        .collect();
    let dir = root.join(format!("repetition-{rep}"));
    std::fs::create_dir(&dir).unwrap();
    let mut stores: Vec<_> = ["off.db", "on.db"]
        .iter()
        .map(|name| {
            let path = dir.join(name);
            seed.conn
                .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
                .unwrap();
            let mut store = Store::open(path.to_str().unwrap()).unwrap();
            store.set_base_ns(crate::namespace::DEFAULT_BASE_NS);
            store
        })
        .collect();
    drop(seed);
    let observer = Arc::new(Observer::prepare_native_capture(&stores[1], 1).unwrap());
    let mut entropy = [0; 8];
    SystemRandom::new().fill(&mut entropy).unwrap();
    let mut rng = u64::from_le_bytes(entropy) | 1;
    emit(out, &json!({"kind":"seed","repetition":rep,"seed":rng}));
    let mut parity: [Vec<_>; 2] = std::array::from_fn(|_| Vec::new());
    let mut times: [Vec<(u128, u128)>; 2] = std::array::from_fn(|_| Vec::new());
    for block in 0..11 {
        let (lo, hi, warm) = if block == 0 {
            (0, 64, true)
        } else {
            (64 + (block - 1) * 100, 64 + block * 100, false)
        };
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        let order = if rng & 1 == 0 { [0, 1] } else { [1, 0] };
        emit(
            out,
            &json!({"kind":"order","repetition":rep,"block":block,"warm":warm,"arms":order}),
        );
        for arm in order {
            super::super::TEST_OBSERVER.with(|s| s.replace((arm == 1).then(|| observer.clone())));
            FIXED.with(|s| s.set(true));
            let store = &mut stores[arm];
            for (n, (challenge, signed)) in inputs.iter().enumerate().take(hi).skip(lo) {
                TRACE.with(|s| *s.borrow_mut() = Trace::default());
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
                let hold = state.hold.unwrap();
                let sql = format!("{:x}", state.hash.finalize());
                let returned = format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&receipt).unwrap())
                );
                parity[arm].push((sql.clone(), returned.clone()));
                if !warm {
                    times[arm].push((hold, wall));
                }
                let mut captured = 0;
                if arm == 1 {
                    let Read::Capture(capture) = observer.try_take_native() else {
                        panic!("capture missing");
                    };
                    captured = capture.incoming().len();
                    assert_eq!(captured, 64);
                    assert!(
                        matches!(capture.completion(), Completion::NativeRelease(tx) if tx > 0)
                    );
                    while matches!(observer.try_take(), super::super::Read::Observation(_)) {}
                }
                emit(
                    out,
                    &json!({"kind":"sample","repetition":rep,"block":block,"on":arm==1,"sample":n,"warm":warm,"reservation_ns":hold,"wall_ns":wall,"sql_digest":sql,"return_digest":returned,"captured_datums":captured}),
                );
            }
            out.sync_data().unwrap();
        }
    }
    assert_eq!(parity[0], parity[1], "SQL/binding/return parity");
    assert_eq!(observer.health().dropped, 0);
    assert_eq!(observer.health().abandoned, 0);
    let mut p99 = [0; 2];
    let mut wall_p99 = [0; 2];
    let mut totals = [0u128; 2];
    for arm in 0..2 {
        assert_eq!(times[arm].len(), 1000);
        totals[arm] = times[arm].iter().map(|r| r.1).sum();
        times[arm].sort_unstable();
        p99[arm] = times[arm][989].0;
        times[arm].sort_unstable_by_key(|r| r.1);
        wall_p99[arm] = times[arm][989].1;
    }
    let pass = p99[1].saturating_sub(p99[0]) <= 2_000_000 && totals[1] * 9 <= totals[0] * 10;
    emit(
        out,
        &json!({"kind":"repetition","repetition":rep,"parity":true,"off_p99_ns":p99[0],"on_p99_ns":p99[1],"wall_p99_ns":wall_p99,"wall_totals_ns":totals,"numerical_pass":pass,"drops":0}),
    );
    out.sync_all().unwrap();
    // Exact parity/raw receipts are retained; release this run's disposable
    // databases before the next pair. A panic before parity retains its pair.
    drop(stores);
    std::fs::remove_dir_all(dir).unwrap();
    pass
}
#[test]
#[ignore = "one pre-admitted max-capture run only after green source"]
fn reduced_max_capture_variance() {
    let root = std::path::PathBuf::from(std::env::var("QUIPU_REDUCED_ROOT").unwrap());
    let source = std::env::var("QUIPU_PAIRED_SOURCE").unwrap();
    assert_eq!(source.len(), 40);
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut out = options.open(root.join("samples.jsonl")).unwrap();
    emit(
        &mut out,
        &json!({"kind":"method","source":source,"repetitions":3,"samples_per_arm_per_repetition":1000,"warmup_discarded_per_arm":64,"block":100,"native_datums":64,"challenge_bytes":32768,"p99":"nearest rank 990/1000, acquisition UPDATE to RELEASE profile; wall includes preparation and full synchronous call","throughput":"1000 / sum measured full call seconds; setup and interleave gaps excluded","resources":"300s,2GiB RSS and own namespace allocated-byte delta; launch12GiB disk/8GiB memory","cleanup":"after exact parity/raw receipts synced, disposable pair released before next rep; panic/abort retains current pair","activation":"NO GO; missing receipts remain separate"}),
    );
    let verdicts: Vec<_> = (0..3).map(|rep| repetition(&root, &mut out, rep)).collect();
    emit(
        &mut out,
        &json!({"kind":"complete","numerical_pass":verdicts.iter().all(|v| *v),"repetitions":verdicts}),
    );
    out.sync_all().unwrap();
    assert!(
        verdicts.iter().all(|v| *v),
        "worst repetition failed admitted ceiling"
    );
}

#[test]
fn max_fixture_has_exact_wire_bound_and_native_capture_bound() {
    let _cleanup = Armed;
    FIXED.with(|s| s.set(true));
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let template = store.attest_challenge(&proposal("template")).unwrap();
    let challenge = store.attest_challenge(&proposed(&template, 0)).unwrap();
    assert_eq!(challenge.message().unwrap().len(), 32768);
    let observer = Arc::new(Observer::prepare_native_capture(&store, 1).unwrap());
    super::super::TEST_OBSERVER.with(|s| assert!(s.replace(Some(observer.clone())).is_none()));
    store
        .attest_commit(&challenge.nonce, &sign(&auth, &challenge, 1).as_assertion())
        .unwrap();
    let Read::Capture(capture) = observer.try_take_native() else {
        panic!("missing capture");
    };
    assert_eq!(capture.incoming().len(), 64);
    capture.verify_receipt(&store, 1).unwrap();
    assert_eq!(observer.health().dropped, 0);
}
