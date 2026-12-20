//! Offline transaction-time pagination regression and opt-in scale fixture.
use quipu::{
    Datum, Op, Store, Value,
    sparql::{HistoricalPageIndex, QueryResult, TemporalContext, query_temporal},
};
use std::time::Instant;

fn queries() -> [String; 4] {
    let visible = r#"?s a <urn:Record> .
        MINUS { ?s <urn:state> "archived" } MINUS { ?s <urn:state> "paused" }
        MINUS { ?s <urn:state> "removed" } MINUS { ?s <urn:class> "private" }
        MINUS { ?s <urn:class> "draft" }
        ?s <urn:code> ?ident FILTER(isLiteral(?ident) && sameTerm(?ident,STR(?ident)))"#;
    let effective = |body: String| {
        format!(
            "{{ GRAPH <urn:a> {{ {body} }} MINUS {{ GRAPH <urn:b> {{ ?shadow a <urn:Record> ; <urn:code> ?id }} }} }} UNION {{ GRAPH <urn:b> {{ {body} }} }}"
        )
    };
    let members = effective(format!(
        "SELECT ?s (SAMPLE(?ident) AS ?id) WHERE {{ {visible} }} GROUP BY ?s"
    ));
    let total = format!("SELECT (COUNT(DISTINCT ?id) AS ?total) WHERE {{ {members} }}");
    let ordered = effective(format!(
        r#"{{ SELECT ?s (SAMPLE(?ident) AS ?id) (MIN(?raw) AS ?rank) (MIN(?time) AS ?stamp)
        (COUNT(?raw) AS ?ranks) (COUNT(?time) AS ?stamps) WHERE {{
        {visible}
        OPTIONAL {{ ?s <urn:rank> ?raw FILTER(sameTerm(?raw - ?raw,0) && sameTerm(?raw,?raw + 0) && ?raw >= 0 && ?raw <= 9223372036854775807 && ?raw <= 255) }}
        OPTIONAL {{ ?s <urn:time> ?time FILTER(isLiteral(?time)) }}
        }} GROUP BY ?s }}
        BIND(IF(?ranks > 0, ?rank, 2) AS ?priority)
        BIND(IF(?stamps > 0, STR(?stamp), "") AS ?created)"#
    ));
    let order = format!(
        "SELECT (?s AS ?target) WHERE {{ {ordered} }} ORDER BY ?priority ?created ?id LIMIT 3"
    );
    let edges = (0..8).map(|i|format!("{{ GRAPH <urn:{}> {{ ?source <urn:e{}> ?target }} BIND({} AS ?edge) BIND({} AS ?origin) }}",if i<4{"a"}else{"b"},i%4,i%4,i/4)).collect::<Vec<_>>().join(" UNION ");
    let group = |page: &str| {
        format!(
            r#"SELECT ?target (COUNT(DISTINCT ?key) AS ?n) WHERE {{
        {{ {page} }} OPTIONAL {{ {edges} }}
        BIND(COALESCE(?source, ?target) AS ?owner)
        {{ {{ GRAPH <urn:a> {{ ?owner a <urn:Record> ; <urn:code> ?id }} BIND(0 AS ?fromGraph) }}
        UNION {{ GRAPH <urn:b> {{ ?owner a <urn:Record> ; <urn:code> ?id }} BIND(1 AS ?fromGraph) }}
        UNION {{ BIND(2 AS ?fromGraph) }} }}
        BIND(COALESCE(?id, ?target) AS ?check)
        OPTIONAL {{ GRAPH <urn:b> {{ ?shadow a <urn:Record> ; <urn:code> ?check }} }}
        BIND(IF(?origin = ?fromGraph && isLiteral(?id) && sameTerm(?id, STR(?id))
            && (?origin = 1 || !BOUND(?shadow)), CONCAT(STR(?id), "/", STR(?edge)), 1/0) AS ?key)
        }} GROUP BY ?target"#
        )
    };
    let full = format!(
        r#"SELECT ?total ?s ?g ?p ?o ?n WHERE {{
        {{ {total} }} UNION {{ {{ {} }}
        {{ {{ GRAPH <urn:a> {{ ?target ?p ?o }} BIND("0" AS ?g) }}
        UNION {{ GRAPH <urn:b> {{ ?target ?p ?o }} BIND("1" AS ?g) }} }}
        BIND(?target AS ?s) }} }} LIMIT 10000"#,
        group(&order)
    );
    [
        full,
        total,
        order,
        group("VALUES ?target { <urn:r15> <urn:r45> <urn:r75> }"),
    ]
}

fn fixture(n: usize) -> (Store, TemporalContext) {
    let mut store = Store::open_in_memory().unwrap();
    let g = store.graph_create("urn:a").unwrap();
    store.graph_create("urn:b").unwrap();
    let attrs = [
        "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
        "urn:code",
        "urn:state",
        "urn:rank",
        "urn:time",
        "urn:e0",
        "urn:e1",
        "urn:title",
        "urn:flag",
    ]
    .map(|s| store.intern(s).unwrap());
    let class = store.intern("urn:Record").unwrap();
    let ids: Vec<_> = (0..n)
        .map(|i| store.intern(&format!("urn:r{i}")).unwrap())
        .collect();
    let date = "2025-01-01T00:00:00Z";
    let datum = |i: usize, a: usize, value: Value, op| Datum {
        entity: ids[i],
        attribute: attrs[a],
        value,
        valid_from: date.into(),
        valid_to: None,
        op,
    };
    let mut pin = 0;
    for start in (0..n).step_by(2000) {
        let range = start..(start + 2000).min(n);
        let mut stale: Vec<_> = range
            .clone()
            .map(|i| datum(i, 2, Value::Str("removed".into()), Op::Assert))
            .collect();
        store
            .transact_to_graph(&stale, date, None, None, g)
            .unwrap();
        for d in &mut stale {
            d.op = Op::Retract;
        }
        for i in range {
            let vals = [
                Value::Ref(class),
                Value::Str(format!("{i:08}")),
                Value::Str(if i % 10 == 5 { "live" } else { "archived" }.into()),
                Value::Int((i % 3) as i64),
                Value::Str("same".into()),
                Value::Ref(ids[i % 100]),
                Value::Ref(ids[(i % 100 + 100) % n]),
                Value::Str("record".into()),
                Value::Int(1),
            ];
            stale.extend(
                vals.into_iter()
                    .enumerate()
                    .map(|(a, v)| datum(i, a, v, Op::Assert)),
            );
        }
        pin = store
            .transact_to_graph(&stale, date, None, None, g)
            .unwrap();
    }
    store
        .transact_to_graph(
            &[
                datum(15, 0, Value::Ref(class), Op::Retract),
                datum(15, 2, Value::Str("archived".into()), Op::Assert),
            ],
            date,
            None,
            None,
            g,
        )
        .unwrap();
    (
        store,
        TemporalContext {
            as_of_tx: Some(pin),
            row_cap: Some(5_000_000),
            ..Default::default()
        },
    )
}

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
