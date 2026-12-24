//! A FILTER constant names the same term `VALUES` does, wherever its IRI is
//! interned: only in the main file, only in one layer, in both, in two layers,
//! or nowhere.
use super::*;

/// Ids of the matching subjects, one per solution, so a duplicate shows.
fn ids(store: &Store, query: &str) -> Vec<String> {
    let result = query_temporal(
        store,
        &format!("{PREFIX}{query}"),
        &TemporalContext::default(),
    )
    .unwrap();
    let mut ids: Vec<String> = result
        .rows()
        .iter()
        .map(|row| match row.get("id") {
            Some(crate::types::Value::Str(id)) => id.clone(),
            other => panic!("{query}: {other:?}"),
        })
        .collect();
    ids.sort();
    ids
}

/// Run every query and report all the wrong answers together.
fn check<'a>(store: &Store, cases: impl IntoIterator<Item = (String, &'a [&'a str])>) {
    let wrong: Vec<String> = cases
        .into_iter()
        .filter_map(|(query, expected)| {
            let actual = ids(store, &query);
            (actual != expected).then(|| format!("{query}\n  want {expected:?}\n  got  {actual:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// `ex:Base` is interned only in main, `ex:Layer` only in the first layer,
/// `ex:Both` in main and the first layer, `ex:Twin` in both layers but not in
/// main, and `ex:Absent` nowhere.
fn layered() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
    let write = |name: &str, graph: &str, triples: &str| {
        let mut store = Store::open(&path(name)).unwrap();
        let graph = store
            .graph_create(&format!("http://example.org/{graph}"))
            .unwrap();
        seed(&mut store, graph, triples);
    };
    write(
        "main.db",
        "live",
        r#"ex:m1 a ex:Base ; ex:id "m1" . ex:m2 a ex:Both ; ex:id "m2" ."#,
    );
    write(
        "raw1.db",
        "cold",
        r#"ex:l1 a ex:Layer ; ex:id "l1" . ex:l2 a ex:Both ; ex:id "l2" .
           ex:l3 a ex:Twin ; ex:id "l3" . ex:l4 a ex:Layer, ex:Both ; ex:id "l4" ."#,
    );
    write("raw2.db", "ice", r#"ex:t1 a ex:Twin ; ex:id "t1" ."#);
    for (raw, layer, space) in [("raw1.db", "one.db", 4), ("raw2.db", "two.db", 5)] {
        crate::store::respace::respace_file(&dir.path().join(raw), &dir.path().join(layer), space)
            .unwrap();
    }
    let store = Store::open_with_attachments(
        &path("main.db"),
        &[
            Attachment::read_only("one", &path("one.db")),
            Attachment::read_only("two", &path("two.db")),
        ],
    )
    .unwrap();
    for local in ["Layer", "Twin", "Absent"] {
        let iri = format!("http://example.org/{local}");
        assert_eq!(store.lookup(&iri).unwrap(), None, "{local} is not local");
    }
    (dir, store)
}

/// Every form of one question over a graph pattern, with the expected ids.
fn check_type(store: &Store, class: &str, expected: &[&str]) {
    let body = "GRAPH ?g { ?s a ?t . ?s ex:id ?id }";
    let values = format!("SELECT ?id {{ VALUES ?t {{ {class} }} {body} }}");
    check(store, [(values, expected)]);
    check_filters(store, class, expected);
}

fn check_filters(store: &Store, class: &str, expected: &[&str]) {
    let body = "GRAPH ?g { ?s a ?t . ?s ex:id ?id }";
    let forms = [
        format!("SELECT ?id {{ {body} FILTER(?t = {class}) }}"),
        format!("SELECT ?id {{ {body} FILTER({class} = ?t) }}"),
        format!("SELECT ?id {{ {body} FILTER(sameTerm(?t, {class})) }}"),
        format!("SELECT ?id {{ {body} FILTER(?t IN ({class})) }}"),
        format!("SELECT ?id {{ {body} FILTER(?t IN ({class}, {class}, ex:Absent)) }}"),
        format!("SELECT ?id {{ {body} FILTER(!(?t != {class})) }}"),
        format!("SELECT ?id {{ GRAPH ?g {{ ?s a ?t . ?s ex:id ?id FILTER(?t = {class}) }} }}"),
        format!(
            "SELECT ?id {{ GRAPH ?g {{ ?s a ?t FILTER(?t IN ({class})) }} GRAPH ?g {{ ?s ex:id ?id }} }}"
        ),
        format!("SELECT ?id {{ {body} BIND({class} AS ?want) FILTER(?t = ?want) }}"),
    ];
    check(store, forms.map(|query| (query, expected)));
    // A variable graph name keeps this COUNT on the ordinary evaluator;
    // `streaming_counts_agree_with_the_selected_rows` covers the streaming one.
    for test in [
        format!("?t = {class}"),
        format!("?t IN ({class}, ex:Absent)"),
    ] {
        let query = format!("SELECT (COUNT(?s) AS ?n) {{ GRAPH ?g {{ ?s a ?t FILTER({test}) }} }}");
        let n = i64::try_from(expected.len()).unwrap();
        assert_eq!(rows(store, &query), [format!("n=Int({n})")], "{query}");
    }
}

#[test]
fn a_constant_matches_wherever_its_iri_is_interned() {
    let (_dir, store) = layered();
    check_type(&store, "ex:Base", &["m1"]);
    check_type(&store, "ex:Layer", &["l1", "l4"]);
    check_type(&store, "ex:Both", &["l2", "l4", "m2"]);
    check_type(&store, "ex:Absent", &[]);
}

/// No single id names `ex:Twin`, so the filter compares the IRI itself.
#[test]
fn a_constant_matches_each_layer_that_interns_it() {
    let (_dir, store) = layered();
    check_filters(&store, "ex:Twin", &["l3", "t1"]);
}

#[test]
fn negation_drops_what_the_constant_matches() {
    let (_dir, store) = layered();
    let body = "GRAPH ?g { ?s a ?t . ?s ex:id ?id }";
    let cases = [
        ("?t != ex:Layer", &["l2", "l3", "l4", "m1", "m2", "t1"][..]),
        (
            "?t NOT IN (ex:Layer, ex:Absent)",
            &["l2", "l3", "l4", "m1", "m2", "t1"],
        ),
        ("?t NOT IN (ex:Layer, ex:Both)", &["l3", "m1", "t1"]),
        (
            "!sameTerm(?t, ex:Twin)",
            &["l1", "l2", "l4", "l4", "m1", "m2"],
        ),
    ];
    check(
        &store,
        cases.map(|(filter, expected)| {
            (
                format!("SELECT ?id {{ {body} FILTER({filter}) }}"),
                expected,
            )
        }),
    );
}

/// The whole filter still judges every row, and a mixed list keeps the rows of
/// each member once.
#[test]
fn the_residual_filter_still_applies() {
    let (_dir, store) = layered();
    let body = "GRAPH ?g { ?s a ?t . ?s ex:id ?id }";
    let cases = [
        ("?t IN (ex:Layer, ex:Base)", &["l1", "l4", "m1"][..]),
        ("?t IN (ex:Layer, ex:Both)", &["l1", "l2", "l4", "l4", "m2"]),
        ("?t IN (ex:Layer, ex:Base) && ?id != \"l1\"", &["l4", "m1"]),
        ("?t = ex:Layer && ?s = ex:l4", &["l4"]),
        ("?t = ex:Layer && ?s = ex:m1", &[]),
        ("?t = ex:Layer || ?id = \"m1\"", &["l1", "l4", "m1"]),
        ("?t = ex:Layer && ?g = ex:live", &[]),
    ];
    check(
        &store,
        cases.map(|(filter, expected)| {
            (
                format!("SELECT ?id {{ {body} FILTER({filter}) }}"),
                expected,
            )
        }),
    );
}

/// A layer's rows answer only in its own graph, however the graph is chosen.
#[test]
fn a_layer_constant_does_not_cross_graphs() {
    let (_dir, store) = layered();
    let inner = "?s a ?t . ?s ex:id ?id";
    let mut cases = Vec::new();
    for test in ["?t = ex:Layer", "?t IN (ex:Layer, ex:Absent)"] {
        for (graph, expected) in [
            ("ex:cold", &["l1", "l4"][..]),
            ("ex:live", &[]),
            ("ex:ice", &[]),
        ] {
            cases.extend([
                (
                    format!("SELECT ?id {{ GRAPH {graph} {{ {inner} FILTER({test}) }} }}"),
                    expected,
                ),
                (
                    format!("SELECT ?id {{ GRAPH {graph} {{ {inner} }} FILTER({test}) }}"),
                    expected,
                ),
                (
                    format!("SELECT ?id FROM {graph} {{ {inner} FILTER({test}) }}"),
                    expected,
                ),
            ]);
        }
        // ROOT holds none of these facts.
        cases.push((format!("SELECT ?id {{ {inner} FILTER({test}) }}"), &[]));
    }
    check(&store, cases);
}

/// Resolving a constant reads the dictionaries and never adds to them, and an
/// IRI main interns later still equals the layer's copy.
#[test]
fn resolving_a_constant_leaves_the_dictionary_alone() {
    let (_dir, store) = layered();
    let count = |store: &Store| -> i64 {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM main.terms", [], |r| r.get(0))
            .unwrap()
    };
    let before = count(&store);
    check_type(&store, "ex:Layer", &["l1", "l4"]);
    check_type(&store, "ex:Absent", &[]);
    assert_eq!(count(&store), before);
    // The scan still reports the layer's id: its aliases date from the open.
    store.intern("http://example.org/Layer").unwrap();
    let late = "SELECT ?id { GRAPH ?g { ?s a ?t . ?s ex:id ?id } FILTER(?t = ex:Layer) }";
    check(&store, [(late.to_string(), &["l1", "l4"][..])]);
}

/// COUNT over a constant graph or a `FROM` dataset evaluates its filters on the
/// streaming path, which must admit exactly the rows SELECT returns.
fn check_streaming(store: &Store, class: &str, expected: &[&str]) {
    let bodies = [
        format!("?s a ?t . ?s ex:id ?id FILTER(?t = {class})"),
        format!("?s a ?t . ?s ex:id ?id FILTER(?t IN ({class}, ex:Absent))"),
        format!("?s a ?t . ?s ex:id ?id BIND({class} AS ?want) FILTER(?t = ?want)"),
        format!("?s a ?t . ?s ex:id ?id BIND({class} AS ?want) FILTER(!(?t != ?want))"),
        format!("?s a ?t . ?s ex:id ?id BIND({class} AS ?want) FILTER(sameTerm(?t, ?want))"),
        // The comparison inside a BIND compiles separately from a FILTER.
        format!(
            "?s a ?t . ?s ex:id ?id BIND({class} AS ?want) BIND(IF(?t = ?want, 1, 0) AS ?hit) FILTER(?hit = 1)"
        ),
    ];
    let from = "FROM ex:live FROM ex:cold FROM ex:ice";
    let n = i64::try_from(expected.len()).unwrap();
    for body in bodies {
        let graphs = ["ex:live", "ex:cold", "ex:ice"]
            .map(|graph| format!("{{ GRAPH {graph} {{ {body} }} }}"))
            .join(" UNION ");
        for (dataset, pattern) in [(from, body), ("", graphs)] {
            check(
                store,
                [(format!("SELECT ?id {dataset} {{ {pattern} }}"), expected)],
            );
            let query = format!("SELECT (COUNT(?s) AS ?n) {dataset} {{ {pattern} }}");
            assert_eq!(rows(store, &query), [format!("n=Int({n})")], "{query}");
        }
    }
}

#[test]
fn streaming_counts_agree_with_the_selected_rows() {
    let (_dir, store) = layered();
    check_streaming(&store, "ex:Base", &["m1"]);
    check_streaming(&store, "ex:Layer", &["l1", "l4"]);
    check_streaming(&store, "ex:Both", &["l2", "l4", "m2"]);
    check_streaming(&store, "ex:Twin", &["l3", "t1"]);
    check_streaming(&store, "ex:Absent", &[]);
    // Interned after the open: the scan reports the layer's id, the constant
    // carries the local one.
    store.intern("http://example.org/Layer").unwrap();
    check_streaming(&store, "ex:Layer", &["l1", "l4"]);
}
