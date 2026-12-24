#![cfg(feature = "reactive-reasoner")]
//! Per-observer cost of real writes, and the metrics they export. One test:
//! the registry is process-wide and these assertions are on exact counts.
use quipu::{
    ReactiveReasoner,
    reasoner::parse_rules,
    store::Store,
    write_observation::observers::{Costs, DATALOG, RuleTally, collect},
};
use std::sync::Arc;

const TS: &str = "2026-10-11T00:00:00Z";

const RULES: &str = r#"@prefix rule: <http://quipu.local/rule#> .
<https://example.org/r1> a rule:Rule ; rule:id "direct" ;
    rule:head "<https://example.org/h>(?s, ?o)" ;
    rule:body "<https://example.org/p>(?s, ?o)" .
<https://example.org/r2> a rule:Rule ; rule:id "unknown-head" ;
    rule:head "<https://example.org/k>(?s, <https://example.org/never-seen>)" ;
    rule:body "<https://example.org/p>(?s, ?o)" .
<https://example.org/r3> a rule:Rule ; rule:id "asleep" ;
    rule:head "<https://example.org/m>(?s, ?o)" ;
    rule:body "<https://example.org/q>(?s, ?o)" ."#;

fn write(store: &mut Store, ttl: &str) -> Costs {
    let (result, costs) = collect(|| {
        quipu::rdf::ingest_rdf(
            store,
            ttl.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            TS,
            None,
            None,
        )
    });
    result.unwrap();
    costs
}

fn tally(costs: &Costs, rule: &str) -> RuleTally {
    costs
        .get(DATALOG)
        .and_then(|cost| cost.rules.iter().find(|(id, _)| *id == rule))
        .map_or_else(Default::default, |(_, tally)| *tally)
}

fn scrape() -> String {
    quipu::metrics::metrics().render(0, 0, 0, None)
}

#[test]
fn a_write_reports_what_its_observers_did() {
    let mut store = Store::open_in_memory().unwrap();
    store.add_observer(Arc::new(ReactiveReasoner::new(
        parse_rules(RULES, None).unwrap(),
    )));

    // A loaded rule has a zero baseline before anything wakes it.
    let text = scrape();
    for event in ["wakes", "skips", "failures"] {
        assert!(text.contains(&format!(
            "quipu_reactive_rule_{event}_total{{rule=\"asleep\"}} 0"
        )));
    }
    assert!(text.contains("quipu_reactive_reasoner_seconds_count 0"));

    let costs = write(
        &mut store,
        "<https://example.org/a> <https://example.org/p> <https://example.org/b> .",
    );
    let datalog = costs.get(DATALOG).unwrap();
    assert!(!datalog.elapsed.is_zero());
    assert_eq!((datalog.asserted, datalog.retracted), (1, 0));
    let woken = |skips| RuleTally {
        wakes: 1,
        skips,
        failures: 0,
    };
    assert_eq!(tally(&costs, "direct"), woken(0));
    // The write commits and says nothing; the counter is the only signal.
    assert_eq!(tally(&costs, "unknown-head"), woken(1));
    assert_eq!(tally(&costs, "asleep"), RuleTally::default());

    // A write that wakes no rule is still one timed write.
    let costs = write(
        &mut store,
        "<https://example.org/a> <https://example.org/z> <https://example.org/b> .",
    );
    assert_eq!(costs.get(DATALOG).unwrap().rules.iter().count(), 0);

    let text = scrape();
    for line in [
        "quipu_reactive_reasoner_seconds_count 2",
        "quipu_reactive_rule_wakes_total{rule=\"direct\"} 1",
        "quipu_reactive_rule_skips_total{rule=\"direct\"} 0",
        "quipu_reactive_rule_skips_total{rule=\"unknown-head\"} 1",
        "quipu_reactive_rule_wakes_total{rule=\"asleep\"} 0",
    ] {
        assert!(text.contains(line), "missing {line}");
    }
    assert!(!text.contains("never-seen"));
}
