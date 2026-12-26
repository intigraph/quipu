use super::*;
use crate::rdf::ingest_rdf_to_graph;
use crate::sparql::{QueryResult, query, query_temporal};
use crate::{Store, Value};

const AT: &str = "2026-01-01T00:00:00Z";
const COUNT: &str = "SELECT ?g (COUNT(?s) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } } GROUP BY ?g";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// `graphs` named graphs of `facts` facts each.
fn store(graphs: usize, facts: usize) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    for g in 0..graphs {
        let id = store.graph_create(&format!("urn:pace:{g}")).unwrap();
        let turtle: String = (0..facts)
            .map(|i| format!("<urn:s{i}> <urn:p> {i} .\n"))
            .collect();
        ingest_rdf_to_graph(
            &mut store,
            turtle.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            AT,
            None,
            None,
            id,
        )
        .unwrap();
    }
    store
}

fn grouped(deadline: Deadline) -> TemporalContext {
    TemporalContext {
        deadline: Some(deadline),
        grouped: true,
        ..Default::default()
    }
}

#[test]
fn a_loop_is_refused_only_when_its_cheapest_graph_cannot_repeat_in_time() {
    // 500 equal graphs at 100 ms need 50 s; 16 of them prove it in 1.6 s.
    assert!(cannot_finish(16, 500, ms(100), ms(28_400)));
    // The same rate over few enough graphs fits.
    assert!(!cannot_finish(16, 200, ms(100), ms(28_400)));
    // No estimate before the sample is complete.
    assert!(!cannot_finish(15, 500, ms(100), ms(28_500)));
    // One small graph in the sample: a few large graphs prove nothing.
    assert!(!cannot_finish(16, 500, ms(1), ms(10_000)));
    // Nothing left to read is never refused.
    assert!(!cannot_finish(500, 500, ms(100), ms(0)));
}

#[test]
fn the_sample_is_spread_and_every_graph_is_visited_once() {
    for total in [SAMPLE + 1, 100, 517] {
        let visited = order(total, true);
        assert!(visited[SAMPLE - 1] >= total * 9 / 10 - 1, "{total}");
        let mut sorted = visited.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..total).collect::<Vec<_>>());
    }
    assert_eq!(order(5, false), [0, 1, 2, 3, 4]);
}

#[test]
fn only_an_unlimited_group_input_with_a_deadline_is_paced() {
    let ctx = grouped(Deadline::after_millis(1000));
    assert!(Pace::start(&ctx, SAMPLE + 1).is_some());
    assert!(Pace::start(&ctx, SAMPLE).is_none());
    for other in [
        TemporalContext {
            grouped: false,
            ..ctx.clone()
        },
        TemporalContext {
            row_limit: Some(1),
            ..ctx.clone()
        },
        TemporalContext {
            deadline: None,
            ..ctx.clone()
        },
    ] {
        assert!(Pace::start(&other, 500).is_none());
    }
}

#[test]
fn an_overrun_is_an_error_that_reports_progress() {
    let mut pace = Pace::start(&grouped(Deadline::after_millis(60_000)), 1_000_000).unwrap();
    let mut last = Ok(());
    for _ in 0..SAMPLE {
        assert!(last.is_ok());
        std::thread::sleep(ms(2));
        last = pace.finished_graph();
    }
    let error = last.unwrap_err();
    assert!(
        matches!(
            error,
            Error::GroupByOverBudget {
                graphs_read: SAMPLE,
                graphs: 1_000_000,
                limit_ms: 60_000,
                ..
            }
        ),
        "{error}"
    );
    let text = error.to_string();
    assert!(text.contains("no partial result"), "{text}");
}

#[test]
fn a_paced_group_by_keeps_registry_order_and_every_group() {
    let store = store(SAMPLE * 2 + 3, 2);
    let names = |result: QueryResult| -> Vec<(String, Value)> {
        result
            .rows()
            .iter()
            .map(|row| {
                let Some(Value::Ref(g)) = row.get("g") else {
                    panic!("graph binding")
                };
                (store.resolve(*g).unwrap(), row["n"].clone())
            })
            .collect()
    };
    let paced = names(query(&store, COUNT).unwrap());
    let expected: Vec<_> = (0..SAMPLE * 2 + 3)
        .map(|g| (format!("urn:pace:{g}"), Value::Int(2)))
        .collect();
    assert_eq!(paced, expected);
}

#[test]
fn a_group_by_over_too_many_rows_is_refused_and_a_plain_select_is_not() {
    let mut store = store(4, 5);
    store.search_config_mut().max_join_rows = 12;
    let error = query(&store, COUNT).unwrap_err();
    assert!(
        matches!(error, Error::QueryComplexity { limit: 12 }),
        "{error}"
    );
    let select = "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } }";
    assert_eq!(query(&store, select).unwrap().rows().len(), 20);
    store.search_config_mut().max_join_rows = 20;
    assert_eq!(
        query_temporal(&store, COUNT, &TemporalContext::default())
            .unwrap()
            .rows()
            .len(),
        4
    );
}
