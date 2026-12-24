use super::super::{Observation, Path};
use super::*;

/// Spin rather than sleep, so the lower bounds below are real.
fn spin(ms: u64) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(ms) {
        std::hint::spin_loop();
    }
}

#[test]
fn a_nested_observer_is_charged_for_its_own_time_only() {
    let ((), costs) = collect(|| {
        let _write = write();
        run(DATALOG, || {
            spin(2);
            tuples(3, 1);
            // A derived write notifies every observer again.
            let _nested = write();
            run(DATALOG, || ());
            run(OWL, || {
                spin(20);
                tuples(5, 0);
            });
        });
        run(OWL, || spin(2));
    });
    let (datalog, owl) = (costs.get(DATALOG).unwrap(), costs.get(OWL).unwrap());
    assert!(datalog.elapsed >= Duration::from_millis(2));
    assert!(owl.elapsed >= Duration::from_millis(22));
    assert!(
        datalog.elapsed < owl.elapsed,
        "datalog must not be charged for the owl pass it triggered"
    );
    assert_eq!((datalog.asserted, datalog.retracted), (3, 1));
    assert_eq!((owl.asserted, owl.retracted), (5, 0));
}

#[test]
fn an_unwinding_observer_leaves_no_state_for_the_next_write() {
    let _ = std::panic::catch_unwind(|| {
        let _write = write();
        run(DATALOG, || panic!("fixture"));
    });
    assert_eq!(WRITES.with(Cell::get), 0);
    assert!(FRAMES.with(|frames| frames.borrow().is_empty()));
    assert_eq!(COSTS.with(RefCell::take), Costs::default());
    tuples(9, 9);
    rule("R1", RuleEvent::Woken);
    assert_eq!(COSTS.with(RefCell::take), Costs::default());
}

#[test]
fn the_closing_record_sums_the_writes_of_one_observation() {
    let o = Observation::new(Path::Knot, Some(1));
    o.run(|| -> Result<(), ()> {
        for _ in 0..2 {
            let _write = write();
            run(DATALOG, || {
                rule("R1", RuleEvent::Woken);
                rule("https://example.org/secret", RuleEvent::Woken);
                rule("https://example.org/secret", RuleEvent::Failed);
                tuples(2, 0);
            });
        }
        Ok(())
    })
    .unwrap();
    let record = o.end_record("ok");
    let datalog = &record["observers"]["datalog"];
    assert_eq!(datalog["asserted"], 4);
    assert_eq!(datalog["rules_woken"], serde_json::json!(["R1", "other"]));
    assert_eq!(datalog["rules_failed"], serde_json::json!(["other"]));
    assert!(datalog["elapsed_ms"].as_f64().unwrap() >= 0.0);
    assert!(!record.to_string().contains("secret"));
}

/// Accounting cost of one write with two observers and one woken rule, which
/// is what production registers. Run it on a release build:
/// `cargo test --release --lib observer_accounting_overhead -- --ignored --nocapture`
#[test]
#[ignore = "measurement, not a check"]
fn observer_accounting_overhead() {
    const WRITES: u32 = 200_000;
    let o = Observation::new(Path::Knot, None);
    let started = Instant::now();
    o.scope(|| {
        for _ in 0..WRITES {
            let _write = write();
            run(DATALOG, || {
                rule("R1", RuleEvent::Woken);
                tuples(1, 0);
            });
            run(OWL, || ());
        }
    });
    println!("{:?} per write", started.elapsed() / WRITES);
}
