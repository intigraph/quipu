//! The planned shard count reaches the request's call on every terminal path.
use super::*;
use crate::search_outcome::Operation;
use crate::search_outcome::observation::{Call, Surface};

fn planned(
    store: &Store,
    input: &Value,
    search: fn(&Store, &Value) -> Result<Value>,
) -> (Option<usize>, Result<Option<Value>>) {
    let call = Call::new(Surface::Http, Operation::Search);
    let out = call.scope(|| run(store, input, search));
    (call.planned_shards(), out)
}

fn keyword() -> Value {
    json!({"mode":"keyword","query":"dinosaur names"})
}

#[test]
fn complete_requests_record_one_two_and_three_plus_shards() {
    let (_dir, mut store) = fixture();
    let (one, out) = planned(
        &store,
        &json!({"mode":"keyword","query":"dinosaur names","graph":ROOT}),
        crate::tool_search,
    );
    assert_eq!(one, Some(1), "{out:?}");
    let (two, out) = planned(&store, &keyword(), crate::tool_search);
    assert_eq!(two, Some(2));
    assert_eq!(out.unwrap().unwrap()["search_scope"]["partial"], false);
    add(
        &mut store,
        Some("urn:memory:extra"),
        "urn:extra",
        "dinosaur names extra",
    );
    store.backfill_lexical_batch(100).unwrap();
    let graphs = json!([ROOT, "urn:memory:directives", "urn:memory:extra"]);
    let (three, out) = planned(
        &store,
        &json!({"mode":"keyword","query":"dinosaur names","graphs":graphs}),
        crate::tool_search,
    );
    assert_eq!(three, Some(3), "{out:?}");
    let shards = out.unwrap().unwrap()["search_scope"]["shards"].clone();
    assert_eq!(shards.as_array().unwrap().len(), 3);
}

#[test]
fn partial_and_timed_out_requests_keep_their_planned_count() {
    let (_dir, mut store) = fixture();
    let (partial, out) = planned(&store, &keyword(), |reader, input| {
        if input["graph"] == ROOT {
            return Err(Error::Store("synthetic unavailable reader".into()));
        }
        crate::tool_search(reader, input)
    });
    assert_eq!(out.unwrap().unwrap()["search_scope"]["partial"], true);
    assert_eq!(partial, Some(2));
    store.search_config_mut().shard_timeout_ms = 5;
    let (timeout, out) = planned(&store, &keyword(), |reader, input| {
        std::thread::sleep(Duration::from_millis(40));
        crate::tool_search(reader, input)
    });
    assert!(matches!(out, Err(Error::RequestTimeout { .. })), "{out:?}");
    assert_eq!(timeout, Some(2));
}

#[test]
fn refusals_before_planning_and_unplanned_paths_stay_unknown() {
    let (_dir, store) = fixture();
    let (refused, out) = planned(
        &store,
        &json!({"mode":"bogus","query":"dinosaur names"}),
        crate::tool_search,
    );
    assert!(matches!(out, Err(Error::InvalidValue(_))), "{out:?}");
    assert_eq!(refused, None);
    let (filtered, out) = planned(
        &store,
        &json!({"mode":"keyword","query":"dinosaur names","filters":{}}),
        crate::tool_search,
    );
    assert!(matches!(out, Ok(None)), "{out:?}");
    assert_eq!(filtered, None);
}

#[test]
fn first_plan_wins_and_no_active_call_records_nothing() {
    let (_dir, store) = fixture();
    crate::search_outcome::observation::record_planned_shards(5);
    let call = Call::new(Surface::Http, Operation::Search);
    call.scope(|| {
        crate::search_outcome::observation::record_planned_shards(0);
        crate::search_outcome::observation::record_planned_shards(1);
        run(&store, &keyword(), crate::tool_search).unwrap();
    });
    assert_eq!(call.planned_shards(), Some(1));
}
