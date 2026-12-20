use super::*;
use crate::episode::{Episode, Node, ingest_episode};
use crate::namespace::DEFAULT_BASE_NS;

fn store_with_sub() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.subscription_create(
        "c1",
        None,
        None,
        "realtime",
        "http://x/hook",
        50,
        30,
        "2026-07-23T00:00:00Z",
    )
    .unwrap();
    ingest(&mut s, "e1");
    s
}

fn ingest(store: &mut Store, name: &str) {
    let ep = Episode {
        name: name.into(),
        episode_body: Some("b".into()),
        source: Some("t".into()),
        group_id: Some("g".into()),
        nodes: vec![Node {
            name: format!("{name}-node"),
            iri: None,
            node_type: Some("Thing".into()),
            description: None,
            properties: None,
            distinct_from: Vec::new(),
        }],
        edges: vec![],
        graph: None,
        shapes: None,
        replace_snapshot: false,
    };
    ingest_episode(store, &ep, "2026-07-23T00:00:00Z", DEFAULT_BASE_NS).unwrap();
}

fn one(store: &Store, now: i64) -> OutboundDelivery {
    let mut v = prepare_deliveries(store, now).unwrap();
    assert_eq!(v.len(), 1, "{v:?}");
    v.remove(0)
}

#[test]
fn body_carries_the_delivery_id_and_events() {
    let s = store_with_sub();
    let d = one(&s, 0);
    let body: serde_json::Value = serde_json::from_str(&d.body).unwrap();
    assert_eq!(body["delivery_id"], d.delivery_id.as_str());
    assert_eq!(body["events"].as_array().unwrap().len(), d.events);
    assert_eq!(d.attempt, 1);
    assert_eq!(d.from_offset, 0);
}

/// The subscription was deleted and recreated while the POST was in flight:
/// the acknowledgement belongs to the old generation and must not move the
/// new subscription's cursor.
#[test]
fn a_recreated_subscription_makes_the_result_stale() {
    let s = store_with_sub();
    let d = one(&s, 0);
    assert!(s.subscription_delete("c1").unwrap());
    s.subscription_create("c1", None, None, "realtime", "http://y", 50, 30, "t")
        .unwrap();
    let r = finish_delivery(&s, &d, Ok(()), 0, &RetryPolicy::default(), 0.0).unwrap();
    assert_eq!(r, Delivery::Stale);
    assert_eq!(s.consumer_committed("sub:c1").unwrap(), 0);
    // The new generation gets its own batch and id.
    let fresh = one(&s, 0);
    assert_ne!(fresh.delivery_id, d.delivery_id);
}

/// An operator replay (cursor moved) during the POST also invalidates it.
#[test]
fn a_moved_cursor_makes_the_result_stale() {
    let s = store_with_sub();
    let d = one(&s, 0);
    s.commit_consumer("sub:c1", d.to_offset, "t").unwrap();
    let r = finish_delivery(&s, &d, Ok(()), 0, &RetryPolicy::default(), 0.0).unwrap();
    assert_eq!(r, Delivery::Stale);
    assert_eq!(s.consumer_committed("sub:c1").unwrap(), d.to_offset);
}

/// A result applied twice (a duplicate finish) is refused the second time.
#[test]
fn a_finished_attempt_cannot_be_applied_twice() {
    let s = store_with_sub();
    let d = one(&s, 0);
    let policy = RetryPolicy::default();
    let r = finish_delivery(&s, &d, Err("503".into()), 0, &policy, 0.0).unwrap();
    assert!(matches!(r, Delivery::Failed { .. }));
    let again = finish_delivery(&s, &d, Ok(()), 0, &policy, 0.0).unwrap();
    assert_eq!(again, Delivery::Stale);
    assert_eq!(s.consumer_committed("sub:c1").unwrap(), 0);
}

#[test]
fn exhausted_attempts_become_undelivered_and_can_be_replayed() {
    let s = store_with_sub();
    let policy = RetryPolicy {
        max_attempts: 3,
        base_delay_s: 1,
        max_delay_s: 4,
    };
    let mut now = 0;
    let mut ids = Vec::new();
    let last = loop {
        let d = one(&s, now);
        ids.push(d.delivery_id.clone());
        let r = finish_delivery(&s, &d, Err("timeout".into()), now, &policy, 0.99).unwrap();
        match r {
            Delivery::Failed { retry_in_s } => now += retry_in_s,
            other => break (d, other),
        }
    };
    assert_eq!(ids.len(), 3, "bounded attempts");
    assert!(ids.iter().all(|i| *i == ids[0]), "one stable id: {ids:?}");
    let (d, outcome) = last;
    assert_eq!(
        outcome,
        Delivery::Undelivered {
            from: 0,
            to: d.to_offset
        }
    );
    assert_eq!(s.consumer_committed("sub:c1").unwrap(), d.to_offset);
    let dead = s.push_undelivered().unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].delivery_id, d.delivery_id);
    assert_eq!(dead[0].attempts, 3);
    assert_eq!(dead[0].last_error.as_deref(), Some("timeout"));
    assert!(prepare_deliveries(&s, now + 1000).unwrap().is_empty());

    // Replay: move the cursor back; the same id is retried from attempt one.
    s.commit_consumer("sub:c1", 0, "t").unwrap();
    let again = one(&s, now + 1000);
    assert_eq!(again.delivery_id, d.delivery_id);
    assert_eq!(again.attempt, 1);
    assert_eq!(again.body, d.body, "identical body on replay");
    let r = finish_delivery(&s, &again, Ok(()), now + 1000, &policy, 0.0).unwrap();
    assert!(matches!(r, Delivery::Delivered { .. }));
    assert!(s.push_undelivered().unwrap().is_empty());
}

#[test]
fn backoff_doubles_is_capped_and_jittered_within_the_upper_half() {
    let p = RetryPolicy {
        max_attempts: 10,
        base_delay_s: 2,
        max_delay_s: 60,
    };
    assert_eq!(p.backoff_s(1, 0.0), 1);
    assert_eq!(p.backoff_s(1, 0.999), 1);
    assert_eq!(p.backoff_s(3, 0.0), 4);
    assert_eq!(p.backoff_s(3, 0.999), 7);
    assert_eq!(p.backoff_s(30, 0.0), 30);
    assert!(p.backoff_s(30, 0.999) <= 60);
    assert!(p.backoff_s(u32::MAX, 0.5) <= 60);
}

/// Batch membership is fixed at cut time: events written while a batch is
/// failing do not join it, so its signature and id stay valid on retry.
#[test]
fn a_retry_resends_the_original_range_only() {
    let mut s = store_with_sub();
    let d = one(&s, 0);
    let policy = RetryPolicy::default();
    let Delivery::Failed { retry_in_s } =
        finish_delivery(&s, &d, Err("x".into()), 0, &policy, 0.0).unwrap()
    else {
        panic!("expected failure");
    };
    ingest(&mut s, "e2");
    let retry = one(&s, retry_in_s);
    assert_eq!(retry.to_offset, d.to_offset);
    assert_eq!(retry.body, d.body);
    assert_eq!(retry.attempt, 2);
}
