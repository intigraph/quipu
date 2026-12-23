use super::*;
use crate::types::Value;

fn check(store: &Store, query: &str, expected: &[Value]) {
    let result = query_temporal(
        store,
        &format!("{PREFIX}{query}"),
        &TemporalContext::default(),
    )
    .unwrap();
    let values: Vec<_> = result
        .rows()
        .iter()
        .map(|r| {
            r.get("x")
                .unwrap_or_else(|| panic!("{query}: {r:?}"))
                .clone()
        })
        .collect();
    assert_eq!(values, expected, "{query}");
}

#[test]
fn bindings() {
    let mut s = Store::open_in_memory().unwrap();
    seed(&mut s, 0, "ex:a a ex:G .");
    for (expr, expected) in [
        ("EXISTS { ex:a a ex:G }", Value::Bool(true)),
        ("IF(EXISTS { ex:a a ex:G },1,0)", Value::Int(1)),
        ("IF(NOT EXISTS { ex:a a ex:G },1,0)", Value::Int(0)),
        ("COALESCE(EXISTS { ?s a ex:G },false)", Value::Bool(true)),
        ("true && EXISTS { ?s a ex:G }", Value::Bool(true)),
        ("false || NOT EXISTS { ?s a ex:H }", Value::Bool(true)),
    ] {
        check(
            &s,
            &format!("SELECT ?x {{ ex:a a ex:G BIND({expr} AS ?x) }}"),
            &[expected],
        );
    }
    let err = query_temporal(
        &s,
        &format!("{PREFIX}SELECT * {{ BIND(ex:unknown(EXISTS {{ ?s a ex:G }}) AS ?x) }}"),
        &Default::default(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("EXISTS"), "{err}");
}

#[test]
fn complete_sources() {
    let mut s = Store::open_in_memory().unwrap();
    seed(
        &mut s,
        0,
        "ex:a ex:complete true . ex:b ex:complete true,false .",
    );
    check(
        &s,
        r#"SELECT (IF(MIN(?complete) = 0, "partial", "measured") AS ?x) WHERE {
        { SELECT ?s (MIN(?flag) AS ?complete) WHERE {
            ?s ex:complete true .
            BIND(IF(EXISTS { ?s ex:complete true } && NOT EXISTS { ?s ex:complete false } && BOUND(?s), 1, 0) AS ?flag)
        } GROUP BY ?s }
    } GROUP BY ?s ORDER BY ?s"#,
        &[Value::Str("measured".into()), Value::Str("partial".into())],
    );
}

#[test]
fn dataset() {
    let f = fixture();
    let s = attached(&f);
    check(
        &s,
        "SELECT (EXISTS { ?s ex:id 'z' } AS ?x) FROM ex:frozen WHERE { ?s a ex:Issue }",
        &[Value::Bool(true)],
    );
    check(
        &s,
        "SELECT ?x FROM ex:board WHERE { BIND(EXISTS { ?s ex:id 'z' } AS ?x) }",
        &[Value::Bool(false)],
    );
    check(
        &s,
        "SELECT ?x WHERE { GRAPH ex:board { ?s ex:id 'a' BIND(EXISTS { ?s ex:id 'a' } AS ?x) } }",
        &[Value::Bool(true)],
    );
    check(
        &s,
        "SELECT ?x WHERE { BIND(EXISTS { GRAPH ex:frozen { ?s ex:id 'z' } } AS ?x) }",
        &[Value::Bool(true)],
    );
}

#[test]
fn nested() {
    let mut s = Store::open_in_memory().unwrap();
    seed(&mut s, 0, "ex:a a ex:G .");
    for body in [
        "OPTIONAL { ?s a ex:G BIND(EXISTS { ?s a ex:G } AS ?x) }",
        "{ BIND(EXISTS { ex:a a ex:G } AS ?x) } UNION { ?s a ex:Absent }",
        "{ SELECT (EXISTS { ?s a ex:G } AS ?x) WHERE { ?s a ex:G } }",
    ] {
        check(
            &s,
            &format!("SELECT ?x WHERE {{ {body} }}"),
            &[Value::Bool(true)],
        );
    }
}

#[test]
fn ordering() {
    let mut s = Store::open_in_memory().unwrap();
    seed(&mut s, 0, "ex:a ex:n 2 . ex:b ex:n 1 .");
    for limit in ["", "LIMIT 1"] {
        check(
            &s,
            &format!(
                "SELECT ?x WHERE {{ ?s ex:n ?x }} ORDER BY DESC(EXISTS {{ ?s ex:n 2 }}) ?x {limit}"
            ),
            &[Value::Int(2), Value::Int(1)][..if limit.is_empty() { 2 } else { 1 }],
        );
    }
}

#[test]
fn having() {
    let mut s = Store::open_in_memory().unwrap();
    seed(&mut s, 0, "ex:a ex:n 2 . ex:b ex:n 1 .");
    check(
        &s,
        "SELECT ?x WHERE { ?s ex:n ?x } GROUP BY ?x HAVING (EXISTS { ex:a ex:n ?x } = true)",
        &[Value::Int(2)],
    );
}

#[test]
fn budget() {
    let mut s = Store::open_in_memory().unwrap();
    seed(&mut s, 0, "ex:a a ex:G . ex:b a ex:G .");
    use spargebra::algebra::{Expression, GraphPattern};
    let expired = TemporalContext {
        deadline: Some(crate::time::Deadline::after_millis(0)),
        ..Default::default()
    };
    let expr = Expression::Exists(Box::new(GraphPattern::Bgp { patterns: vec![] }));
    assert!(matches!(
        crate::sparql::filter::evaluate(&s, &expr, &Default::default(), &expired),
        Err(crate::error::Error::QueryTimeout { .. })
    ));
    let ctx = TemporalContext {
        materialization_cap: Some(1),
        ..Default::default()
    };
    for expr in [
        "FILTER EXISTS { ?s a ex:G }",
        "BIND(COALESCE(EXISTS { ?s a ex:G },false) AS ?x)",
    ] {
        assert!(
            query_temporal(&s, &format!("{PREFIX}SELECT * WHERE {{ {expr} }}"), &ctx).is_err(),
            "{expr}"
        );
    }
}

#[test]
fn correlated_cost() {
    let mut s = Store::open_in_memory().unwrap();
    use std::fmt::Write;
    let mut data = String::new();
    for i in 0..1000 {
        writeln!(data, "ex:s{i} a ex:G .").unwrap();
    }
    seed(&mut s, 0, &data);
    for clause in [
        "FILTER EXISTS { ?s a ex:G }",
        "BIND(EXISTS { ?s a ex:G } AS ?x)",
    ] {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let parsed = crate::sparql::sparql_parser()
            .parse_query(&format!("{PREFIX}SELECT * {{ ?s a ex:G {clause} }}"))
            .unwrap();
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        s.conn
            .progress_handler(
                100,
                Some(move || {
                    counter.fetch_add(100, Ordering::Relaxed);
                    false
                }),
            )
            .unwrap();
        let start = std::time::Instant::now();
        let result = crate::sparql::eval_parsed(&s, parsed, &Default::default()).unwrap();
        let elapsed = start.elapsed();
        s.conn.progress_handler(0, None::<fn() -> bool>).unwrap();
        let work = steps.load(Ordering::Relaxed);
        eprintln!("{clause}: {elapsed:?}, ~{work} VM steps");
        // A scan for every binding would visit a million facts.
        assert!((100..1_000_000).contains(&work), "{work}");
        assert_eq!(result.rows().len(), 1000);
        if clause.starts_with("BIND") {
            assert!(
                result
                    .rows()
                    .iter()
                    .all(|r| r.get("x") == Some(&Value::Bool(true)))
            );
        }
    }
}

#[test]
fn aggregates() {
    let mut s = Store::open_in_memory().unwrap();
    seed(&mut s, 0, "ex:a a ex:G . ex:b a ex:G .");
    check(
        &s,
        "SELECT (COUNT(EXISTS { ?s a ex:G }) AS ?x) WHERE { ?s a ex:G }",
        &[Value::Int(2)],
    );
    check(
        &s,
        "SELECT (COUNT(?bound) AS ?x) WHERE { ?s a ex:G BIND(EXISTS { ?s a ex:G } AS ?bound) }",
        &[Value::Int(2)],
    );
}

#[test]
fn read_failure() {
    let mut s = Store::open_in_memory().unwrap();
    seed(&mut s, 0, "ex:a a ex:G .");
    s.conn.execute_batch("DROP TABLE facts").unwrap();
    for expr in [
        "FILTER EXISTS { ?s a ex:G }",
        "BIND(COALESCE(EXISTS { ?s a ex:G },false) AS ?x)",
    ] {
        let err = query_temporal(
            &s,
            &format!("{PREFIX}SELECT * WHERE {{ {expr} }}"),
            &Default::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("facts"), "{err}");
    }
}
