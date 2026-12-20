//! Offline transaction-time pagination regression and opt-in scale fixture.
use quipu::{
    Datum, Op, Store, Value,
    sparql::{HistoricalPageIndex, QueryResult, TemporalContext, query_temporal},
};
use std::time::Instant;

#[path = "support/page.rs"]
mod page;
use page::{fixture, queries};

fn check(store: &Store, n: usize, result: &QueryResult) {
    let rows = result.rows();
    assert_eq!(rows.len(), 28);
    assert_eq!(rows[0]["total"], Value::Int((n / 10) as i64));
    for (block, i) in rows[1..].chunks(9).zip([15, 45, 75]) {
        let id = store.lookup(&format!("urn:r{i}")).unwrap().unwrap();
        for row in block {
            assert_eq!(row["s"], Value::Ref(id));
            assert_eq!(row["n"], Value::Int((n / 100) as i64));
        }
    }
}

#[test]
fn pinned_page() {
    let (store, ctx) = fixture(200);
    check(
        &store,
        200,
        &query_temporal(&store, &queries()[0], &ctx).unwrap(),
    );
}

#[test]
#[ignore = "release scale measurement"]
fn scale() {
    let queries = queries();
    let stores = [14000, 140000].map(|n| {
        let base = memory::reset();
        let start = Instant::now();
        let (store, ctx) = fixture(n);
        eprintln!(
            "setup {n} {:?} peak={}",
            start.elapsed(),
            memory::peak(base)
        );
        (n, store, ctx)
    });
    let prepared = stores.each_ref().map(|(n, store, ctx)| {
        let base = memory::reset();
        let start = Instant::now();
        let index = HistoricalPageIndex::prepare(store, &queries[0], ctx, 6)
            .unwrap()
            .unwrap();
        eprintln!(
            "prepare {n} {:?} peak={}",
            start.elapsed(),
            memory::peak(base)
        );
        index
    });
    for _ in 0..3 {
        for ((n, store, ctx), index) in stores.iter().zip(&prepared) {
            for (i, q) in queries.iter().enumerate() {
                let base = memory::reset();
                let start = Instant::now();
                let result = query_temporal(store, q, ctx).unwrap();
                eprintln!(
                    "{n} stage={i} held={:?} rows={} peak={}",
                    start.elapsed(),
                    result.rows().len(),
                    memory::peak(base)
                );
                if i == 0 {
                    check(store, *n, &result);
                    let base = memory::reset();
                    let start = Instant::now();
                    let indexed = index.page(0, 3).unwrap();
                    eprintln!(
                        "{n} indexed held={:?} peak={}",
                        start.elapsed(),
                        memory::peak(base)
                    );
                    assert!(
                        memory::peak(base) < 512 * 1024,
                        "page retained a wide relation"
                    );
                    assert_eq!(bytes(&indexed), bytes(&result));
                }
            }
        }
    }
}

// Count live Rust allocations only. Run the ignored measurement in isolation.
#[allow(unsafe_code)]
mod memory {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        sync::atomic::{AtomicUsize, Ordering::Relaxed},
    };
    static LIVE: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);
    struct Meter;
    #[global_allocator]
    static METER: Meter = Meter;
    // SAFETY: layout and pointer are passed unchanged to the system allocator.
    // The counters neither allocate nor change the returned storage.
    unsafe impl GlobalAlloc for Meter {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let ptr = unsafe { System.alloc(layout) };
            if !ptr.is_null() {
                PEAK.fetch_max(
                    LIVE.fetch_add(layout.size(), Relaxed) + layout.size(),
                    Relaxed,
                );
            }
            ptr
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            LIVE.fetch_sub(layout.size(), Relaxed);
            unsafe { System.dealloc(ptr, layout) }
        }
    }
    pub(super) fn reset() -> usize {
        let base = LIVE.load(Relaxed);
        PEAK.store(base, Relaxed);
        base
    }
    pub(super) fn peak(base: usize) -> usize {
        PEAK.load(Relaxed).saturating_sub(base)
    }
}

fn bytes(result: &QueryResult) -> Vec<u8> {
    let mut out = format!("{:?}", result.variables()).into_bytes();
    for row in result.rows() {
        for key in result.variables() {
            let value = row.get(key).map_or_else(Vec::new, Value::to_bytes);
            out.extend(value.len().to_le_bytes());
            out.extend(value);
        }
    }
    out
}

#[test]
fn indexed_offsets_and_fallback() {
    let (store, ctx) = fixture(200);
    let full = &queries()[0];
    let index = HistoricalPageIndex::prepare(&store, full, &ctx, 6)
        .unwrap()
        .expect("grouped index");
    for (offset, limit) in [(0, 3), (1, 4), (5, 1), (6, 3), (28, 3), (0, 0)] {
        let plain = full.replace("LIMIT 3", &format!("LIMIT {limit} OFFSET {offset}"));
        let expected = query_temporal(&store, &plain, &ctx).unwrap();
        assert_eq!(bytes(&index.page(offset, limit).unwrap()), bytes(&expected));
    }
    store.intern("urn:invalidate").unwrap();
    check(&store, 200, &index.page(0, 3).unwrap());
    let order = &queries()[2];
    assert!(
        HistoricalPageIndex::prepare(&store, order, &TemporalContext::default(), 4)
            .unwrap()
            .is_none()
    );
    let volatile = order.replace("?priority ?created ?id LIMIT", "RAND() LIMIT");
    assert!(
        HistoricalPageIndex::prepare(&store, &volatile, &ctx, 4)
            .unwrap()
            .is_none()
    );
    let excluded = TemporalContext {
        named_dataset: Some(vec![]),
        ..ctx
    };
    let empty = HistoricalPageIndex::prepare(&store, order, &excluded, 4)
        .unwrap()
        .unwrap();
    assert!(empty.page(0, 3).unwrap().rows().is_empty());
}

#[test]
fn shadowed_members_and_sources() {
    let (mut store, mut ctx) = fixture(200);
    let b = store.lookup("urn:b").unwrap().unwrap();
    let date = "2025-02-01T00:00:00Z";
    let mut changes = Vec::new();
    // A hidden overlay row still shadows its visible counterpart. A second
    // overlay row suppresses one of the two incoming sources for key 45.
    for i in [145, 75] {
        let entity = store.intern(&format!("urn:shadow{i}")).unwrap();
        for (attr, value) in [
            (
                "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
                Value::Ref(store.lookup("urn:Record").unwrap().unwrap()),
            ),
            ("urn:code", Value::Str(format!("{i:08}"))),
            ("urn:state", Value::Str("archived".into())),
        ] {
            changes.push(Datum {
                entity,
                attribute: store.lookup(attr).unwrap().unwrap(),
                value,
                valid_from: date.into(),
                valid_to: None,
                op: Op::Assert,
            });
        }
    }
    ctx.as_of_tx = Some(
        store
            .transact_to_graph(&changes, date, None, None, b)
            .unwrap(),
    );
    let full = &queries()[0];
    let plain = query_temporal(&store, full, &ctx).unwrap();
    assert_eq!(plain.rows()[0]["total"], Value::Int(17));
    assert_eq!(plain.rows()[1]["n"], Value::Int(1));
    let index = HistoricalPageIndex::prepare(&store, full, &ctx, 4)
        .unwrap()
        .unwrap();
    assert_eq!(bytes(&index.page(0, 3).unwrap()), bytes(&plain));
    ctx.row_cap = None;
    assert!(store.install_historical_page(full).unwrap());
    assert_eq!(
        bytes(&query_temporal(&store, full, &ctx).unwrap()),
        bytes(&plain)
    );
    assert_eq!(store.historical_page_hits(), 1);
    let main = store.lookup("urn:a").unwrap().unwrap();
    let change = Datum {
        entity: store.lookup("urn:r145").unwrap().unwrap(),
        attribute: store.lookup("urn:state").unwrap().unwrap(),
        value: Value::Str("archived".into()),
        valid_from: date.into(),
        valid_to: None,
        op: Op::Assert,
    };
    ctx.as_of_tx = Some(
        store
            .transact_to_graph(&[change], date, None, None, main)
            .unwrap(),
    );
    let expected = query_temporal(&store, &format!("{full} # control"), &ctx).unwrap();
    assert_eq!(
        bytes(&query_temporal(&store, full, &ctx).unwrap()),
        bytes(&expected)
    );
    assert_eq!(store.historical_page_hits(), 2);
}

#[test]
fn ordinary_pins_follow_changes_in_both_directions() {
    let (store, ctx) = fixture(200);
    let query = &queries()[0];
    let head = TemporalContext {
        as_of_tx: Some(store.latest_tx_id().unwrap()),
        ..Default::default()
    };
    let old = TemporalContext {
        as_of_tx: ctx.as_of_tx,
        ..Default::default()
    };
    let before = query_temporal(&store, query, &old).unwrap();
    let after = query_temporal(&store, query, &head).unwrap();
    assert!(store.install_historical_page(query).unwrap());
    for (pin, expected) in [(&old, &before), (&head, &after), (&old, &before)] {
        let actual = query_temporal(&store, query, pin).unwrap();
        assert_eq!(bytes(&actual), bytes(expected));
    }
    assert_eq!(store.historical_page_hits(), 3);
    let excluded = TemporalContext {
        named_dataset: Some(vec![]),
        ..old
    };
    assert_eq!(
        query_temporal(&store, query, &excluded)
            .unwrap()
            .rows()
            .len(),
        1
    );
    assert_eq!(store.historical_page_hits(), 3);
}

#[test]
fn edge_retraction_promotion_and_overlay_fallback() {
    let (mut store, _) = fixture(200);
    let query = &queries()[0];
    let mut ctx = TemporalContext::default();
    let g = store.lookup("urn:a").unwrap().unwrap();
    let overlay = store.lookup("urn:b").unwrap().unwrap();
    let date = "2025-03-01T00:00:00Z";
    let source = store.lookup("urn:r145").unwrap().unwrap();
    let change = |attr: &str, value, op| Datum {
        entity: source,
        attribute: store.lookup(attr).unwrap().unwrap(),
        value,
        valid_from: date.into(),
        valid_to: None,
        op,
    };
    let target = store.lookup("urn:r45").unwrap().unwrap();
    let retract = change("urn:e0", Value::Ref(target), Op::Retract);
    let old_rank = change("urn:rank", Value::Int(1), Op::Retract);
    let new_rank = change("urn:rank", Value::Int(0), Op::Assert);
    let shadow = [
        change(
            "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
            Value::Ref(store.lookup("urn:Record").unwrap().unwrap()),
            Op::Assert,
        ),
        change("urn:code", Value::Str("00000045".into()), Op::Assert),
        change("urn:state", Value::Str("archived".into()), Op::Assert),
    ];
    assert!(store.install_historical_page(query).unwrap());
    for (i, (graph, changes)) in [
        (g, vec![retract]),
        (g, vec![old_rank, new_rank]),
        (overlay, shadow.to_vec()),
    ]
    .into_iter()
    .enumerate()
    {
        ctx.as_of_tx = Some(
            store
                .transact_to_graph(&changes, date, None, None, graph)
                .unwrap(),
        );
        let expected = query_temporal(&store, &format!("{query} # control"), &ctx).unwrap();
        let actual = query_temporal(&store, query, &ctx).unwrap();
        assert_eq!(bytes(&expected), bytes(&actual));
        assert_eq!(store.historical_page_hits(), [1, 2, 0][i]);
        if i == 0 {
            assert_eq!(actual.rows()[1]["n"], Value::Int(1));
        }
    }
}

#[test]
fn ambiguous_or_nonlocal_plans_stay_ordinary() {
    let (store, _) = fixture(200);
    let q = &queries()[0];
    for unsupported in [
        q.replace("?priority ?created ?id LIMIT", "?priority LIMIT"),
        q.replace("COALESCE(?source, ?target)", "COALESCE(?target, ?source)"),
        q.replace("LIMIT 3", "LIMIT 65"),
        q.replace("LIMIT 3", "LIMIT 3 OFFSET 1"),
        q.replace("ORDER BY ?priority", "ORDER BY RAND()"),
    ] {
        assert!(!store.install_historical_page(&unsupported).unwrap());
    }
}

#[test]
fn grouped_page_uses_requested_pin_without_registration() {
    let (store, old) = fixture(200);
    let query = &page::page_queries(true)[0];
    let mut head = old.clone();
    head.as_of_tx = Some(store.latest_tx_id().unwrap());
    let excluded = TemporalContext {
        named_dataset: Some(vec![]),
        ..old.clone()
    };
    assert_eq!(
        query_temporal(&store, query, &excluded)
            .unwrap()
            .rows()
            .len(),
        1
    );
    assert_eq!(store.historical_page_hits(), 0);
    let first = query_temporal(&store, query, &old).unwrap();
    check(&store, 200, &first);
    for (i, pin) in [&old, &head, &old].into_iter().enumerate() {
        let control = query_temporal(&store, &format!("{query} # control"), pin).unwrap();
        let result = query_temporal(&store, query, pin).unwrap();
        assert_eq!(bytes(&control), bytes(&result));
        assert_eq!(store.historical_page_hits(), i as u64 + 2);
    }
    assert_eq!(
        query_temporal(&store, query, &excluded)
            .unwrap()
            .rows()
            .len(),
        1
    );
    assert_eq!(store.historical_page_hits(), 4);
}

#[test]
fn automatic_selection_respects_fallback_and_join_budget() {
    let (store, ctx) = fixture(200);
    let query = &page::page_queries(true)[0];
    for unsupported in [
        query.replace("?priority ?created ?id LIMIT", "?priority LIMIT"),
        query.replace("?owner a <urn:Record>", "?owner ?predicate <urn:Record>"),
        query.replace("LIMIT 3", "LIMIT 3 OFFSET 1"),
    ] {
        query_temporal(&store, &unsupported, &ctx).unwrap();
        assert_eq!(store.historical_page_hits(), 0);
    }
    let result = query_temporal(&store, query, &ctx).unwrap();
    check(&store, 200, &result);
    assert_eq!(store.historical_page_hits(), 1);
    let tight = TemporalContext {
        row_cap: Some(2),
        ..ctx.clone()
    };
    assert!(query_temporal(&store, query, &tight).is_err());
    assert_eq!(store.historical_page_hits(), 1);
    assert_eq!(
        bytes(&result),
        bytes(&query_temporal(&store, query, &ctx).unwrap())
    );
    assert_eq!(store.historical_page_hits(), 2);
}
