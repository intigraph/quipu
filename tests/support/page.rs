use quipu::{Datum, Op, Store, TemporalContext, Value};
pub fn queries() -> [String; 4] {
    page_queries(false)
}

pub fn page_queries(grouped: bool) -> [String; 4] {
    let (visible, group, join) = if grouped {
        (
            r#"{ ?s a <urn:Record> BIND(1 AS ?present) }
        UNION { ?s <urn:code> ?ident FILTER(isLiteral(?ident) && sameTerm(?ident,STR(?ident))) }
        UNION { ?s <urn:state> ?hidden FILTER(sameTerm(?hidden,"archived") || sameTerm(?hidden,"removed")) }
        UNION { ?s <urn:class> ?kind FILTER(sameTerm(?kind,"private")) }"#,
            "GROUP BY ?s HAVING(COUNT(?ident)>0 && COUNT(?present)>0 && COUNT(?hidden)=0 && COUNT(?kind)=0)",
            "UNION",
        )
    } else {
        (
            r#"?s a <urn:Record> .
        MINUS { ?s <urn:state> "archived" } MINUS { ?s <urn:state> "paused" }
        MINUS { ?s <urn:state> "removed" } MINUS { ?s <urn:class> "private" }
        MINUS { ?s <urn:class> "draft" }
        ?s <urn:code> ?ident FILTER(isLiteral(?ident) && sameTerm(?ident,STR(?ident)))"#,
            "GROUP BY ?s",
            "OPTIONAL",
        )
    };
    let effective = |body: String| {
        format!(
            "{{ GRAPH <urn:a> {{ {body} }} MINUS {{ GRAPH <urn:b> {{ ?shadow a <urn:Record> ; <urn:code> ?id }} }} }} UNION {{ GRAPH <urn:b> {{ {body} }} }}"
        )
    };
    let members = effective(format!(
        "SELECT ?s (SAMPLE(?ident) AS ?id) WHERE {{ {visible} }} {group}"
    ));
    let total = format!("SELECT (COUNT(DISTINCT ?id) AS ?total) WHERE {{ {members} }}");
    let ordered = effective(format!(
        r#"{{ SELECT ?s (SAMPLE(?ident) AS ?id) (MIN(?raw) AS ?rank) (MIN(?time) AS ?stamp)
        (COUNT(?raw) AS ?ranks) (COUNT(?time) AS ?stamps) WHERE {{
        {visible}
        {join} {{ ?s <urn:rank> ?raw FILTER(sameTerm(?raw - ?raw,0) && sameTerm(?raw,?raw + 0) && ?raw >= 0 && ?raw <= 9223372036854775807 && ?raw <= 255) }}
        {join} {{ ?s <urn:time> ?time FILTER(isLiteral(?time)) }}
        }} {group} }}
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

pub fn fixture(n: usize) -> (Store, TemporalContext) {
    build(n, str::to_owned)
}

pub fn build(n: usize, term: impl Fn(&str) -> String) -> (Store, TemporalContext) {
    let mut store = Store::open_in_memory().unwrap();
    let g = store.graph_create(&term("urn:a")).unwrap();
    store.graph_create(&term("urn:b")).unwrap();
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
    .map(|s| store.intern(&term(s)).unwrap());
    let class = store.intern(&term("urn:Record")).unwrap();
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
    let auxiliary = store.graph_create("urn:auxiliary").unwrap();
    let mut pin = 0;
    for start in (0..n).step_by(2000) {
        let range = start..(start + 2000).min(n);
        let mut stale: Vec<_> = range
            .clone()
            .map(|i| datum(i, 2, Value::Str(term("removed")), Op::Assert))
            .collect();
        store
            .transact_to_graph(&stale, date, None, None, auxiliary)
            .unwrap();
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
                Value::Str(term(if i % 10 == 5 { "live" } else { "archived" })),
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
                datum(15, 2, Value::Str(term("archived")), Op::Assert),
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
