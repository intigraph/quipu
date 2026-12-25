//! Tests for the `VALUES` bind join (aegis-roth88).
//!
//! Two kinds: the bind join must ENGAGE where it is meant to (otherwise the
//! semantic tests below pass in both worlds), and every engaged shape must
//! answer exactly what the hash join answers.

use oxrdfio::RdfFormat;
use spargebra::algebra::GraphPattern;
use spargebra::{Query, SparqlParser};

use super::bind_join::{BIND_JOIN_MAX_ROWS, seed_safe, try_values_bind_join};
use super::pattern::eval_pattern_seeded;
use super::pattern_util::join_rows;
use super::{Bindings, TemporalContext, query};
use crate::rdf::{ingest_rdf, ingest_rdf_to_graph};
use crate::store::Store;

const G: &str = "http://example.org/g";

#[test]
fn seeded_literal_object_drives_small_metadata_relation() {
    let store = store();
    store.set_read_model_enabled(false);
    let graph = store.lookup(G).unwrap().unwrap();
    let ctx = TemporalContext {
        graph: super::GraphScope::Named(vec![graph]),
        ..TemporalContext::default()
    };
    let pattern = where_clause(
        "SELECT * WHERE { ?s <http://example.org/team> <http://example.org/red> . ?s <http://example.org/role> ?role }",
    );
    let GraphPattern::Bgp { patterns } = pattern else {
        panic!("BGP required")
    };
    let seed = Bindings::from_iter([("role".into(), crate::types::Value::Str("admin".into()))]);
    let optimized = super::sparse_bgp::try_eval(&store, &patterns, &ctx, &seed)
        .unwrap()
        .expect("a bound literal must engage the finite selective plan");
    assert_eq!(optimized.0.len(), 1);
    assert_eq!(optimized.0[0].get("role"), seed.get("role"));
    assert_eq!(
        optimized.0[0].get("s"),
        Some(&crate::types::Value::Ref(
            store.lookup("http://example.org/alice").unwrap().unwrap()
        ))
    );
    assert_eq!(optimized.1, vec!["s", "role"]);
    let absent = Bindings::from_iter([("role".into(), crate::types::Value::Str("absent".into()))]);
    assert!(
        super::sparse_bgp::try_eval(&store, &patterns, &ctx, &absent)
            .unwrap()
            .unwrap()
            .0
            .is_empty()
    );
    // aegis-prna R3: without the seeded literal, the fixed IRI object
    // (`team <red>`, one row) now drives the wide pass instead of falling
    // through to a whole-graph read model.
    let unseeded = super::sparse_bgp::try_eval(&store, &patterns, &ctx, &Bindings::default())
        .unwrap()
        .expect("a small fixed IRI relation must drive the wide pass");
    assert_eq!(unseeded.0.len(), 1);
    assert_eq!(
        unseeded.0[0].get("role"),
        Some(&crate::types::Value::Str("admin".into()))
    );
}

fn store() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    let root = r#"@prefix ex: <http://example.org/> .
ex:alice ex:name "Alice" ; ex:age 30 .
ex:bob ex:name "Bob" ; ex:age 25 .
ex:carol ex:name "Carol" .
"#;
    ingest_rdf(
        &mut store,
        root.as_bytes(),
        RdfFormat::Turtle,
        None,
        "2026-10-07T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    let g = store.graph_create(G).unwrap();
    let named = r#"@prefix ex: <http://example.org/> .
ex:alice ex:role "admin" ; ex:team ex:red .
ex:bob ex:role "user" .
ex:dave ex:role "user" .
"#;
    ingest_rdf_to_graph(
        &mut store,
        named.as_bytes(),
        RdfFormat::Turtle,
        None,
        "2026-10-07T00:00:00Z",
        None,
        None,
        g,
    )
    .unwrap();
    store
}

/// The pattern under the top-level projection of a SELECT.
fn where_clause(sparql: &str) -> GraphPattern {
    let Query::Select { pattern, .. } = SparqlParser::new().parse_query(sparql).unwrap() else {
        panic!("not a SELECT");
    };
    let mut p = pattern;
    loop {
        p = match p {
            GraphPattern::Project { inner, .. } | GraphPattern::Distinct { inner } => *inner,
            other => return other,
        };
    }
}

fn join_operands(p: &GraphPattern) -> (&GraphPattern, &GraphPattern) {
    match p {
        GraphPattern::Join { left, right } => (left, right),
        GraphPattern::Graph { inner, .. } => join_operands(inner),
        other => panic!("expected a Join, got {other:?}"),
    }
}

/// Rows as sorted strings, so bag equality ignores row order but keeps counts.
fn bag(rows: &[Bindings]) -> Vec<String> {
    let mut v: Vec<String> = rows
        .iter()
        .map(|r| {
            let mut kv: Vec<String> = r.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
            kv.sort();
            kv.join(",")
        })
        .collect();
    v.sort();
    v
}

/// The bind join's rows next to the hash join's for the same Join node.
fn both_ways(store: &Store, sparql: &str, ctx: &TemporalContext) -> (Vec<String>, Vec<String>) {
    let p = where_clause(sparql);
    let (left, right) = join_operands(&p);
    let seed = Bindings::default();
    let (bind_rows, _) = try_values_bind_join(store, left, right, ctx, &seed)
        .unwrap()
        .expect("the bind join must engage for this shape");
    let (l, _) = eval_pattern_seeded(store, left, ctx, &seed).unwrap();
    let (r, _) = eval_pattern_seeded(store, right, ctx, &seed).unwrap();
    let hash_rows = join_rows(&l, &r, ctx).unwrap();
    (bag(&bind_rows), bag(&hash_rows))
}

#[test]
fn engages_for_values_then_bgp_and_matches_the_hash_join() {
    let store = store();
    let (bind, hash) = both_ways(
        &store,
        r#"PREFIX ex: <http://example.org/>
           SELECT * WHERE { VALUES ?s { ex:alice ex:carol ex:nobody } ?s ?p ?o }"#,
        &TemporalContext::default(),
    );
    assert_eq!(bind, hash);
    assert_eq!(bind.len(), 3, "alice has 2 facts, carol 1, nobody 0");
}

#[test]
fn engages_for_bgp_then_values() {
    let store = store();
    let (bind, hash) = both_ways(
        &store,
        r#"PREFIX ex: <http://example.org/>
           SELECT * WHERE { ?s ex:name ?n VALUES ?s { ex:bob } }"#,
        &TemporalContext::default(),
    );
    assert_eq!(bind, hash);
    assert_eq!(bind.len(), 1);
}

#[test]
fn the_seeds_shape_values_outside_graph_matches_end_to_end() {
    // The exact seeds read_subjects shape, against the UNION it must equal.
    let store = store();
    let values = query(
        &store,
        &format!(
            "PREFIX ex: <http://example.org/>
             SELECT ?s ?p ?o WHERE {{ VALUES ?s {{ ex:alice ex:dave ex:carol }} GRAPH <{G}> {{ ?s ?p ?o }} }}"
        ),
    )
    .unwrap();
    let union = query(
        &store,
        &format!(
            "PREFIX ex: <http://example.org/>
             SELECT ?s ?p ?o WHERE {{
               {{ BIND(ex:alice AS ?s) GRAPH <{G}> {{ ex:alice ?p ?o }} }} UNION
               {{ BIND(ex:dave AS ?s) GRAPH <{G}> {{ ex:dave ?p ?o }} }} UNION
               {{ BIND(ex:carol AS ?s) GRAPH <{G}> {{ ex:carol ?p ?o }} }} }}"
        ),
    )
    .unwrap();
    assert_eq!(bag(values.rows()), bag(union.rows()));
    assert_eq!(
        values.rows().len(),
        3,
        "alice 2 + dave 1; carol has none in G"
    );
}

#[test]
fn values_inside_graph_matches_values_outside() {
    let store = store();
    let inside = query(
        &store,
        &format!(
            "PREFIX ex: <http://example.org/>
             SELECT ?s ?p ?o WHERE {{ GRAPH <{G}> {{ VALUES ?s {{ ex:alice ex:bob }} ?s ?p ?o }} }}"
        ),
    )
    .unwrap();
    let outside = query(
        &store,
        &format!(
            "PREFIX ex: <http://example.org/>
             SELECT ?s ?p ?o WHERE {{ VALUES ?s {{ ex:alice ex:bob }} GRAPH <{G}> {{ ?s ?p ?o }} }}"
        ),
    )
    .unwrap();
    assert_eq!(bag(inside.rows()), bag(outside.rows()));
    assert_eq!(inside.rows().len(), 3);
}

#[test]
fn undef_rows_and_duplicate_rows_keep_join_multiplicity() {
    // UNDEF leaves ?s unbound for that row (an unconstrained match), and a
    // duplicated row must duplicate its solutions, exactly as the hash join.
    let store = store();
    let (bind, hash) = both_ways(
        &store,
        r#"PREFIX ex: <http://example.org/>
           SELECT * WHERE { VALUES (?s ?n) { (ex:bob UNDEF) (ex:bob UNDEF) (UNDEF "Carol") } ?s ex:name ?n }"#,
        &TemporalContext::default(),
    );
    assert_eq!(bind, hash);
    assert_eq!(bind.len(), 3, "bob twice, carol once");
}

#[test]
fn a_seed_that_conflicts_with_a_values_row_drops_it() {
    let store = store();
    let p = where_clause(
        r#"PREFIX ex: <http://example.org/>
           SELECT * WHERE { VALUES ?s { ex:alice ex:bob } ?s ex:name ?n }"#,
    );
    let (left, right) = join_operands(&p);
    let mut seed = Bindings::default();
    let bob = store.lookup("http://example.org/bob").unwrap().unwrap();
    seed.insert("s".into(), crate::types::Value::Ref(bob));
    let (rows, _) = try_values_bind_join(&store, left, right, &TemporalContext::default(), &seed)
        .unwrap()
        .unwrap();
    assert_eq!(rows.len(), 1, "only the bob row agrees with the seed");
}

#[test]
fn empty_values_yields_no_rows_and_the_same_header() {
    let store = store();
    let p = where_clause(
        r#"PREFIX ex: <http://example.org/>
           SELECT * WHERE { VALUES ?s { } ?s ex:name ?n }"#,
    );
    let (left, right) = join_operands(&p);
    let (rows, vars) = try_values_bind_join(
        &store,
        left,
        right,
        &TemporalContext::default(),
        &Bindings::default(),
    )
    .unwrap()
    .unwrap();
    assert!(rows.is_empty());
    assert_eq!(vars, vec!["s".to_string(), "n".to_string()]);
}

#[test]
fn declines_when_the_other_side_could_observe_substitution() {
    // An OPTIONAL whose FILTER reads the VALUES variable answers differently
    // under substitution (?x bound) than bottom-up (?x unbound inside the
    // group), so the bind join must NOT engage. The inner group makes the
    // algebra Join(Values, LeftJoin), the shape the guard has to refuse.
    let p = where_clause(
        r#"PREFIX ex: <http://example.org/>
           SELECT * WHERE { VALUES ?x { 26 } { ?s ex:age ?a OPTIONAL { ?s ex:name ?n FILTER(?a > ?x) } } }"#,
    );
    let (left, right) = join_operands(&p);
    assert!(matches!(left, GraphPattern::Values { .. }), "{left:?}");
    assert!(matches!(right, GraphPattern::LeftJoin { .. }), "{right:?}");
    let store = store();
    assert!(
        try_values_bind_join(
            &store,
            left,
            right,
            &TemporalContext::default(),
            &Bindings::default()
        )
        .unwrap()
        .is_none()
    );
    // And end to end the answer stays the bottom-up one: inside the group ?x
    // is unbound, so the FILTER errors and no ?n is ever attached.
    let result = query(
        &store,
        r#"PREFIX ex: <http://example.org/>
           SELECT * WHERE { VALUES ?x { 26 } { ?s ex:age ?a OPTIONAL { ?s ex:name ?n FILTER(?a > ?x) } } }"#,
    )
    .unwrap();
    assert_eq!(result.rows().len(), 2, "alice and bob have an age");
    assert!(
        result.rows().iter().all(|r| !r.contains_key("n")),
        "{:?}",
        result.rows()
    );
}

#[test]
fn seed_safe_admits_only_bgp_graph_and_join() {
    for (q, want) in [
        ("SELECT * WHERE { ?s ?p ?o }", true),
        ("SELECT * WHERE { GRAPH ?g { ?s ?p ?o } }", true),
        ("SELECT * WHERE { ?s ?p ?o FILTER(?o = 1) }", false),
        ("SELECT * WHERE { ?s ?p ?o OPTIONAL { ?o ?q ?r } }", false),
        ("SELECT * WHERE { ?s ?p ?o MINUS { ?s ?q ?r } }", false),
        ("SELECT * WHERE { { ?s ?p ?o } UNION { ?o ?p ?s } }", false),
    ] {
        assert_eq!(seed_safe(&where_clause(q)), want, "{q}");
    }
}

#[test]
fn declines_above_the_row_ceiling() {
    let store = store();
    let rows: String = (0..=BIND_JOIN_MAX_ROWS)
        .map(|i| format!("<http://example.org/n{i}> "))
        .collect();
    let p = where_clause(&format!(
        "SELECT * WHERE {{ VALUES ?s {{ {rows} }} ?s ?p ?o }}"
    ));
    let (left, right) = join_operands(&p);
    assert!(
        try_values_bind_join(
            &store,
            left,
            right,
            &TemporalContext::default(),
            &Bindings::default()
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn a_values_graph_iri_the_store_lacks_matches_no_graph() {
    // wu's quipu#429 review: an unknown graph IRI binds ?g as a Str, and the
    // GRAPH ?g arm used to treat that as unbound, scanning every graph and
    // relabelling ?g. Under the bind join that doubled the rows.
    let store = store();
    let both = query(
        &store,
        &format!(
            "SELECT * WHERE {{ VALUES ?g {{ <{G}> <http://example.org/nog> }} GRAPH ?g {{ ?s ?p ?o }} }}"
        ),
    )
    .unwrap();
    assert_eq!(
        both.rows().len(),
        4,
        "only the 4 facts of G: {:?}",
        both.rows()
    );
    let absent = query(
        &store,
        "SELECT * WHERE { VALUES ?g { <http://example.org/nog> } GRAPH ?g { ?s ?p ?o } }",
    )
    .unwrap();
    assert_eq!(absent.rows().len(), 0, "{:?}", absent.rows());
    // The same answer through the hash join (VALUES above the row ceiling is
    // not needed: compare against the bind join's own operands directly).
    let (bind, hash) = both_ways(
        &store,
        &format!(
            "SELECT * WHERE {{ VALUES ?g {{ <{G}> <http://example.org/nog> }} GRAPH ?g {{ ?s ?p ?o }} }}"
        ),
        &TemporalContext::default(),
    );
    assert_eq!(bind, hash);
}

#[test]
fn projected_subject_lookup_bounds_metadata_join() {
    let mut store = store();
    store.set_read_model_enabled(false);
    let mut triples = String::new();
    for n in 0..64 {
        triples.push_str(&format!(r#"<http://example.org/unrelated{n}> <http://example.org/name> "Unrelated{n}" ; <http://example.org/age> 100 ."#));
        triples.push('\n');
    }
    ingest_rdf(
        &mut store,
        triples.as_bytes(),
        RdfFormat::Turtle,
        None,
        "2026-10-15T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    let result = super::query_temporal(
        &store,
        r#"PREFIX ex: <http://example.org/>
        SELECT ?s ?name WHERE {
          { SELECT ?s WHERE { VALUES ?s { ex:alice } } }
          ?s ex:name ?name ; ex:age ?age
        }"#,
        &TemporalContext {
            row_cap: Some(8),
            ..TemporalContext::default()
        },
    );
    assert!(
        result.is_ok(),
        "a one-subject lookup scanned unrelated rows: {result:?}"
    );
    assert_eq!(result.unwrap().rows().len(), 1);
}

#[test]
fn subject_bind_join_preserves_projected_duplicate_bags_and_headers() {
    let store = store();
    let pattern = where_clause(
        r#"PREFIX ex: <http://example.org/>
      SELECT * WHERE {
        { SELECT ?s WHERE { VALUES ?s { ex:alice ex:alice ex:bob } } }
        ?s ex:name ?name ; ex:age ?age
      }"#,
    );
    let (left, right) = join_operands(&pattern);
    let ctx = TemporalContext::default();
    let seed = Bindings::default();
    let (left_rows, left_vars) = eval_pattern_seeded(&store, left, &ctx, &seed).unwrap();
    let (right_rows, right_vars) = eval_pattern_seeded(&store, right, &ctx, &seed).unwrap();
    let (bound, header) =
        super::bind_join::try_subject_bind_join(&store, right, &ctx, &seed, &left_rows, &left_vars)
            .unwrap()
            .expect("projected subject relation should engage");
    assert_eq!(
        bag(&bound),
        bag(&join_rows(&left_rows, &right_rows, &ctx).unwrap())
    );
    assert_eq!(bound.len(), 3);
    assert_eq!(header, right_vars);
}

#[test]
fn subject_bind_join_declines_undef_and_preserves_its_bag() {
    let store = store();
    let sparql = r#"PREFIX ex: <http://example.org/>
      SELECT * WHERE {
        { SELECT ?s WHERE { VALUES ?s { UNDEF ex:alice } } }
        ?s ex:name ?name
      }"#;
    let pattern = where_clause(sparql);
    let (left, right) = join_operands(&pattern);
    let ctx = TemporalContext::default();
    let seed = Bindings::default();
    let (rows, vars) = eval_pattern_seeded(&store, left, &ctx, &seed).unwrap();
    assert!(
        super::bind_join::try_subject_bind_join(&store, right, &ctx, &seed, &rows, &vars,)
            .unwrap()
            .is_none()
    );
    assert_eq!(query(&store, sparql).unwrap().rows().len(), 4);
}

#[test]
fn subject_bind_join_never_correlates_a_right_filter() {
    let store = store();
    let sparql = r#"PREFIX ex: <http://example.org/>
      SELECT * WHERE {
        { SELECT ?s ?x WHERE { VALUES (?s ?x) { (ex:alice "yes") } } }
        { ?s ex:name ?name FILTER(?x = "yes") }
      }"#;
    let pattern = where_clause(sparql);
    let (left, right) = join_operands(&pattern);
    assert!(matches!(right, GraphPattern::Filter { .. }));
    let ctx = TemporalContext::default();
    let seed = Bindings::default();
    let (rows, vars) = eval_pattern_seeded(&store, left, &ctx, &seed).unwrap();
    assert!(
        super::bind_join::try_subject_bind_join(&store, right, &ctx, &seed, &rows, &vars,)
            .unwrap()
            .is_none()
    );
    assert!(query(&store, sparql).unwrap().rows().is_empty());
}

#[test]
fn subject_bind_join_retains_output_fanout_cap() {
    let mut store = store();
    let triples = (0..20)
        .map(|n| format!("<http://example.org/alice> <http://example.org/tag> {n} .\n"))
        .collect::<String>();
    ingest_rdf(
        &mut store,
        triples.as_bytes(),
        RdfFormat::Turtle,
        None,
        "2026-10-15T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    let result = super::query_temporal(
        &store,
        r#"PREFIX ex: <http://example.org/>
      SELECT * WHERE {
        { SELECT ?s WHERE { VALUES ?s { ex:alice } } }
        ?s ex:tag ?tag
      }"#,
        &TemporalContext {
            row_cap: Some(8),
            ..TemporalContext::default()
        },
    );
    assert!(matches!(
        result,
        Err(crate::Error::QueryComplexity { limit: 8 })
    ));
}

#[test]
fn subject_bind_join_refuses_a_wide_driver_and_answers_a_non_subject_with_nothing() {
    let store = store();
    let pattern = where_clause(
        r#"PREFIX ex: <http://example.org/>
      SELECT * WHERE {
        { SELECT ?s WHERE { VALUES ?s { ex:alice } } }
        ?s ex:name ?name
      }"#,
    );
    let (left, right) = join_operands(&pattern);
    let ctx = TemporalContext::default();
    let seed = Bindings::default();
    let (rows, vars) = eval_pattern_seeded(&store, left, &ctx, &seed).unwrap();
    let wide = vec![rows[0].clone(); super::bind_join::SUBJECT_BIND_MAX_ROWS + 1];
    assert!(
        super::bind_join::try_subject_bind_join(&store, right, &ctx, &seed, &wide, &vars,)
            .unwrap()
            .is_none()
    );
    let mut literal = rows[0].clone();
    literal.insert("s".into(), crate::types::Value::Str("not a subject".into()));
    // A literal is no subject. Declining for it scanned the graph for the same
    // empty answer; the other rows keep theirs.
    let mixed = [literal, rows[0].clone()];
    let (bound, _) =
        super::bind_join::try_subject_bind_join(&store, right, &ctx, &seed, &mixed, &vars)
            .unwrap()
            .expect("a non-subject row must not turn the lookups into a scan");
    let (all, _) = eval_pattern_seeded(&store, right, &ctx, &seed).unwrap();
    assert_eq!(bag(&bound), bag(&join_rows(&mixed, &all, &ctx).unwrap()));
    assert_eq!(bound.len(), 1);
}

#[test]
fn subject_bind_join_checks_deadline_before_lookup() {
    let store = store();
    let pattern = where_clause(
        r#"PREFIX ex: <http://example.org/>
      SELECT * WHERE {
        { SELECT ?s WHERE { VALUES ?s { ex:alice } } }
        ?s ex:name ?name
      }"#,
    );
    let (left, right) = join_operands(&pattern);
    let seed = Bindings::default();
    let (rows, vars) =
        eval_pattern_seeded(&store, left, &TemporalContext::default(), &seed).unwrap();
    let ctx = TemporalContext {
        deadline: Some(crate::time::Deadline::after_millis(0)),
        ..TemporalContext::default()
    };
    assert!(matches!(
        super::bind_join::try_subject_bind_join(&store, right, &ctx, &seed, &rows, &vars,),
        Err(crate::Error::QueryTimeout { .. })
    ));
}

#[test]
fn subject_bind_constant_graph_union_matches_bottom_up_bags_and_headers() {
    let store = store();
    let seed = Bindings::default();
    let ctx = TemporalContext::default();
    let left = where_clause(
        "SELECT * WHERE { VALUES ?s { <http://example.org/alice> <http://example.org/alice> <http://example.org/bob> } }",
    );
    let right = where_clause(
        "SELECT * WHERE { { GRAPH <http://example.org/g> { ?s <http://example.org/role> ?value } } UNION { GRAPH <http://example.org/g> { ?s <http://example.org/team> ?team } } }",
    );
    let (rows, vars) = eval_pattern_seeded(&store, &left, &ctx, &seed).unwrap();
    let (rhs, rhs_vars) = eval_pattern_seeded(&store, &right, &ctx, &seed).unwrap();
    let expected = join_rows(&rows, &rhs, &ctx).unwrap();
    let (actual, actual_vars) =
        super::bind_join::try_subject_bind_join(&store, &right, &ctx, &seed, &rows, &vars)
            .unwrap()
            .expect("constant GRAPH/UNION of subject lookups must engage");
    assert_eq!(actual_vars, rhs_vars);
    assert_eq!(actual.len(), 5);
    assert_eq!(bag(&actual), bag(&expected));
    for query in [
        "SELECT * WHERE { GRAPH ?g { GRAPH ?h { ?s <http://example.org/role> ?value } } }",
        "SELECT * WHERE { { GRAPH <http://example.org/g> { ?s <http://example.org/role> ?value } } UNION { FILTER(BOUND(?s)) } }",
    ] {
        let unsafe_right = where_clause(query);
        assert!(
            super::bind_join::try_subject_bind_join(
                &store,
                &unsafe_right,
                &ctx,
                &seed,
                &rows,
                &vars
            )
            .unwrap()
            .is_none(),
            "{query}"
        );
    }
}

#[test]
fn subject_bind_declines_an_actual_project_boundary() {
    let store = store();
    let seed = Bindings::default();
    let ctx = TemporalContext::default();
    let left = where_clause("SELECT * WHERE { VALUES ?s { <http://example.org/alice> } }");
    let (rows, vars) = eval_pattern_seeded(&store, &left, &ctx, &seed).unwrap();
    let Query::Select { pattern, .. } = SparqlParser::new().parse_query("SELECT ?s ?value WHERE { GRAPH <http://example.org/g> { ?s <http://example.org/role> ?value } }").unwrap() else { panic!("SELECT"); };
    assert!(matches!(pattern, GraphPattern::Project { .. }));
    assert!(
        super::bind_join::try_subject_bind_join(&store, &pattern, &ctx, &seed, &rows, &vars)
            .unwrap()
            .is_none()
    );
}

#[test]
fn historical_reverse_optional_matches_scan_and_refuses_partial_keys() {
    let store = store();
    let seed = Bindings::default();
    let ctx = TemporalContext {
        as_of_tx: Some(store.latest_tx_id().unwrap()),
        ..Default::default()
    };
    let left = where_clause(
        "SELECT * WHERE { VALUES ?target { <http://example.org/red> <http://example.org/red> <http://example.org/bob> } }",
    );
    let right = where_clause(
        "SELECT * WHERE { { GRAPH <http://example.org/g> { ?source <http://example.org/team> ?target } BIND(0 AS ?edge) } UNION { GRAPH <http://example.org/g> { ?source <http://example.org/other> ?target } BIND(1 AS ?edge) } }",
    );
    let (mut rows, vars) = eval_pattern_seeded(&store, &left, &ctx, &seed).unwrap();
    let (all, _) = eval_pattern_seeded(&store, &right, &ctx, &seed).unwrap();
    let expected = super::left_join::left_join(&store, &ctx, &rows, &all, None).unwrap();
    let probe = |input: &[Bindings]| {
        super::bind_join::try_subject_bind_left_join(
            &store, &right, None, &ctx, &seed, input, &vars,
        )
        .unwrap()
    };
    let (actual, _) = probe(&rows).expect("bound object should probe");
    assert_eq!(actual, expected);
    assert_eq!(actual.len(), 3);
    assert!(probe(&vec![rows[0].clone(); 65]).is_none());
    rows.push(Bindings::default());
    assert!(probe(&rows).is_none());
}

#[test]
fn reverse_page_seeks_with_unrelated_edges_and_falls_back_without_index() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let store = store();
    let tx = store.latest_tx_id().unwrap();
    let graph = store.lookup(G).unwrap().unwrap();
    let team = store.lookup("http://example.org/team").unwrap().unwrap();
    let other =
        crate::Value::Ref(store.lookup("http://example.org/bob").unwrap().unwrap()).to_bytes();
    store.conn.execute_batch("SAVEPOINT many_edges").unwrap();
    for i in 0..3000 {
        let subject = store.intern(&format!("urn:other:{i}")).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO facts(e,a,v,g,tx,valid_from) VALUES(?1,?2,?3,?4,?5,'2025-01-01')",
                rusqlite::params![subject, team, other, graph, tx],
            )
            .unwrap();
    }
    store.conn.execute_batch("RELEASE many_edges").unwrap();
    let ctx = TemporalContext {
        as_of_tx: Some(tx),
        ..Default::default()
    };
    let p = where_clause(
        "SELECT * WHERE { VALUES ?target { <http://example.org/red> } OPTIONAL { GRAPH <http://example.org/g> { ?source <http://example.org/team> ?target } } }",
    );
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&steps);
    store
        .conn
        .progress_handler(
            1,
            Some(move || {
                counter.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )
        .unwrap();
    let (rows, vars) = eval_pattern_seeded(&store, &p, &ctx, &Bindings::default()).unwrap();
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].contains_key("source"));
    assert!(
        steps.load(Ordering::Relaxed) < 3000,
        "must not walk unrelated edges"
    );
    store.conn.execute_batch("DROP INDEX idx_vaet").unwrap();
    assert_eq!(
        eval_pattern_seeded(&store, &p, &ctx, &Bindings::default()).unwrap(),
        (rows, vars)
    );
}
