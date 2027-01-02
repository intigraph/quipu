//! The check at every ask: the query that runs is the question that is meant,
//! with the values as data. The load rules are switched off here by storing
//! each definition with `query_carry`, so that the check stands alone.
use std::collections::BTreeMap;

use serde_json::{Value as JsonValue, json};

use super::{HIDDEN, TS, param, store};
use crate::Store;
use crate::mcp::named_query::{CATALOG, ParamKind, tool_ask};
use crate::sparql::template;
use crate::store::queries::{StoredParam, StoredQuery};

type Pairs = &'static [(&'static str, &'static str)];

/// Store `template` without the rules for the places of its params.
pub(super) fn carry(store: &Store, template: &str, params: &[(&str, &str)]) {
    let query = StoredQuery {
        name: "q".into(),
        description: String::new(),
        template: template.into(),
        dataset: None,
        params: params.iter().map(|(n, k)| param(n, k)).collect(),
    };
    store.query_carry(&query, TS).unwrap();
}

fn ask(store: &Store, values: &[(&str, &str)]) -> crate::Result<JsonValue> {
    let params: BTreeMap<_, _> = values.iter().copied().collect();
    tool_ask(store, &json!({"name": "q", "params": params}))
}

/// The text of `query` for `args`, filled as an ask fills it and NOT checked.
pub(super) fn unchecked(query: &StoredQuery, args: &BTreeMap<String, String>) -> String {
    let rendered = query.params.iter().map(|p| {
        let kind = ParamKind::from_label(&p.kind).unwrap();
        (
            p.name.as_str(),
            kind.render(&p.name, &args[&p.name]).unwrap(),
        )
    });
    template::fill(&query.template, &rendered.collect())
}

/// A template that a review found, and the same one written safely.
struct Found {
    template: &'static str,
    /// Keeps every value a value.
    twin: &'static str,
    params: Pairs,
    /// With these the template reads the other graph.
    attack: Pairs,
    harmless: Pairs,
}

const TEXTS: Pairs = &[("a", "text"), ("b", "text"), ("t", "text")];

const FOUND: [Found; 5] = [
    // An IRI may hold an apostrophe and ends a single-quoted string.
    Found {
        template: "SELECT * WHERE { ?item <urn:test:value> ?w \
                   FILTER(?w != '{e}' && ?w != '{t}') BIND(?w AS ?v) }",
        twin: "SELECT * WHERE { ?item <urn:test:value> ?w \
               FILTER(?w != \"{e}\" && ?w != '{t}') BIND(?w AS ?v) }",
        params: &[("e", "iri"), ("t", "text")],
        attack: &[
            ("e", "urn:x'&&?w!="),
            (
                "t",
                ") GRAPH <urn:test:graph-hidden> { ?item <urn:test:value> ?v } } #",
            ),
        ],
        harmless: &[("e", "urn:x"), ("t", "x")],
    },
    // An empty value joins the quotes of two strings that touch.
    Found {
        template: "SELECT * WHERE { VALUES ?x { '{a}''y''{t}' <{e}> '{t}' 'c''' } \
                   ?item <urn:test:value> ?v }",
        twin: "SELECT * WHERE { VALUES ?x { '{a}' 'y' '{t}' <{e}> '{t}' 'c' '' } \
               ?item <urn:test:value> ?v }",
        params: &[("a", "text"), ("t", "text"), ("e", "iri")],
        attack: &[
            ("a", ""),
            ("e", "urn:z''''"),
            (
                "t",
                "} GRAPH <urn:test:graph-hidden> { ?i <urn:test:value> ?leak } } #",
            ),
        ],
        harmless: &[("a", "f"), ("e", "urn:z"), ("t", "x")],
    },
    // An empty value joins a bare quote with the closing ones of a long string.
    Found {
        template: "SELECT * WHERE { VALUES ?v { '''x'{a}'{b}''' '{t}' '''{b}'it''' } \
                   ?i <urn:test:value> ?w }",
        twin: "SELECT * WHERE { VALUES ?v { '''x\\'{a}\\'{b}''' '{t}' '''{b}\\'it''' } \
               ?i <urn:test:value> ?w }",
        params: TEXTS,
        attack: &[
            ("a", "f"),
            ("b", ""),
            (
                "t",
                "} GRAPH <urn:test:graph-hidden> { ?item <urn:test:value> ?leak } } #",
            ),
        ],
        harmless: &[("a", "f"), ("b", "g"), ("t", "x")],
    },
    // An empty value completes a long string that the fixed text only begins.
    Found {
        template: "SELECT * WHERE { VALUES ?v { '''x' \"'{b}'' '{b}'' '{t}'\" #''{a}'\n } \
                   ?i <urn:test:value> ?w }",
        twin: "SELECT * WHERE { VALUES ?v { '' 'x' \"'{b}'' '{b}'' '{t}'\" #''{a}'\n } \
               ?i <urn:test:value> ?w }",
        params: TEXTS,
        attack: &[
            ("a", "f"),
            ("b", ""),
            (
                "t",
                "} GRAPH <urn:test:graph-hidden> { ?item <urn:test:value> ?leak } \
                 VALUES ?z { <urn:z> #",
            ),
        ],
        harmless: &[("a", "f"), ("b", "g"), ("t", "x")],
    },
    // The step that spells dotted names anew reads the filled text before the
    // parser does, and a `<` in its own way. All load rules accept this one.
    Found {
        template: NORMALIZED,
        twin: "PREFIX p: <urn:p:> SELECT * WHERE { ?i <urn:test:value> ?w \
               FILTER(?w < 5 && ?w = '{a}' || true) VALUES ?v { '''a'\n p:x.y.z ''' '{b}' } }",
        params: &[("a", "text"), ("b", "text")],
        attack: &[
            ("a", ">"),
            (
                "b",
                "} GRAPH <urn:test:graph-hidden> { ?item <urn:test:value> ?leak } } #",
            ),
        ],
        harmless: &[("a", "x"), ("b", "y")],
    },
];

const NORMALIZED: &str = "PREFIX p: <urn:p:> SELECT * WHERE { ?i <urn:test:value> ?w \
                          FILTER(?w<5&&?w='{a}'||true) VALUES ?v { '''a'\n p:x.y.z ''' '{b}' } }";

fn refused(out: crate::Result<JsonValue>, values: &[(&str, &str)]) -> String {
    let err = out.expect_err("the ask must be refused").to_string();
    assert!(err.contains("named query 'q' is refused"), "{err}");
    for (_, value) in values.iter().filter(|(_, v)| v.len() > 2) {
        assert!(!err.contains(value), "{err}");
    }
    err
}

/// Each one reads the other graph when nothing checks the text, and the check
/// alone stops it.
#[test]
fn every_way_out_that_a_review_found_is_stopped_by_the_check_alone() {
    for (n, found) in FOUND.iter().enumerate() {
        let store = store();
        carry(&store, found.template, found.params);
        let query = store.query_get("q").unwrap().unwrap();
        let args = found
            .attack
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect();
        let leaked = crate::sparql::query(&store, &unchecked(&query, &args)).unwrap();
        assert!(format!("{leaked:?}").contains("hidden\""), "{n}");

        let err = refused(ask(&store, found.attack), found.attack);
        assert!(err.contains("would change the query itself"), "{n}: {err}");
    }
}

#[test]
fn the_same_templates_answer_harmless_values() {
    for (n, found) in FOUND.iter().enumerate() {
        let store = store();
        carry(&store, found.template, found.params);
        let out = ask(&store, found.harmless).unwrap();
        assert_ne!(out["count"], 0, "{n}: {out}");
        assert!(out["rows"].to_string().contains("shown"), "{n}: {out}");
        assert!(!out["rows"].to_string().contains("hidden"), "{n}: {out}");
    }
}

/// Written safely, a template takes the attack as the text it is. These go
/// through the load rules as well.
#[test]
fn the_safe_twins_take_every_value_as_a_value() {
    for (n, found) in FOUND.iter().enumerate() {
        let store = store();
        super::load(&store, found.twin, found.params).unwrap();
        for values in [found.attack, found.harmless] {
            let out = ask(&store, values).unwrap();
            assert_ne!(out["count"], 0, "{n}: {out}");
            for row in out["rows"].as_array().unwrap() {
                assert!(row.get("leak").is_none(), "{n}: {out}");
                assert!(!row.to_string().contains("\"hidden\""), "{n}: {out}");
            }
        }
    }
}

/// The load rules accept the fifth one: only the check at the ask stops it.
#[test]
fn the_load_rules_do_not_see_the_step_before_the_parser() {
    let store = store();
    super::load(&store, NORMALIZED, FOUND[4].params).unwrap();
    refused(ask(&store, FOUND[4].attack), FOUND[4].attack);
}

/// The same step spells a name inside a string anew when it takes `<…>` around
/// a comparison for an IRI. The ask is refused, with no message of the parser.
#[test]
fn a_value_that_would_reach_the_query_changed_is_refused() {
    let store = store();
    let template = "SELECT * WHERE { ?i <urn:test:value> ?w FILTER(?w<5&&?w='{a}'||true) }";
    super::load(&store, template, &[("a", "text")]).unwrap();
    for value in [":v.1.2", "v.1.2", ">", ">:v.1", "> :v.1"] {
        let out = ask(&store, &[("a", value)]).unwrap();
        assert_eq!(out["count"], 1, "{value}: {out}");
    }
    let value = &[("a", ">:v.1.2")];
    let err = refused(ask(&store, value), value);
    assert!(err.contains("not a valid SPARQL query"), "{err}");
    assert!(!err.contains("expected"), "{err}");
}

/// What the parser writes differently for the same question is not a change.
/// Every case is a good question with good values.
#[test]
fn a_good_question_is_never_refused() {
    let p = "PREFIX x: <http://www.w3.org/2001/XMLSchema#> SELECT";
    let cases: &[(String, Pairs, &[Pairs])] = &[
        // A minus is an operator in an expression and a part of the number in a
        // row of data.
        (
            "SELECT ?w { ?i ?p ?w FILTER(?w != {n} && {n} + 1 < 2 * {n} - {n} || -{n} = 3 \
             || ?w = {n}.5 || ?w < {n}e3 || ?w -{n} > 1 || ?w IN ({n}, {n})) }"
                .into(),
            &[("n", "int")],
            &[
                &[("n", "-5")],
                &[("n", "0")],
                &[("n", "5")],
                &[("n", "-9223372036854775808")],
                &[("n", " 7 ")],
            ],
        ),
        (
            "SELECT * { VALUES (?a ?b) { ({n} '{n}') } FILTER EXISTS { ?s ?p {n} } }".into(),
            &[("n", "int")],
            &[&[("n", "-5")], &[("n", "05")], &[("n", "5")]],
        ),
        (
            "SELECT * { ?s ?p ?o } ORDER BY DESC(?o = '{t}') LIMIT {n} OFFSET {m}".into(),
            &[("t", "text"), ("n", "int"), ("m", "int")],
            &[
                &[("t", ""), ("n", "0"), ("m", "0")],
                &[("t", "a'\"\\\n"), ("n", "10"), ("m", "3")],
            ],
        ),
        // Two aggregates that are one as soon as their values are equal, and
        // random names for both and for the GROUP BY term.
        (
            "SELECT (SUM(IF(?w = '{a}', 1, 0)) AS ?x) (SUM(IF(?w = '{b}', 1, 0)) AS ?y) \
             (COUNT(*) AS ?n) (GROUP_CONCAT(?w; SEPARATOR='{a}') AS ?l) { ?i ?p ?w } \
             GROUP BY (STRLEN(CONCAT(?w, '{b}'))) HAVING(COUNT(*) > 0) ORDER BY COUNT(*)"
                .into(),
            &[("a", "text"), ("b", "text")],
            &[
                &[("a", "k"), ("b", "k")],
                &[("a", ""), ("b", "")],
                &[("a", "k"), ("b", "l")],
            ],
        ),
        // Blank nodes, lists and paths.
        (
            "SELECT * { [ ?p '{t}' ] ?q _:b . _:b <urn:a>/<urn:b> ( '{t}' [] ) . \
             ?x ^<{e}>/!(<{e}>|^<urn:c>)* ?y OPTIONAL { ?x <{e}>+ ?z FILTER(?z = '{t}') } \
             MINUS { ?x <{e}>? '{t}' } FILTER NOT EXISTS { [] <{e}> '{t}' } }"
                .into(),
            &[("t", "text"), ("e", "iri")],
            &[
                &[("t", ""), ("e", "urn:z'")],
                &[("t", "x"), ("e", "http://h/a/../b/./c")],
            ],
        ),
        // A whole IRI, a part of one, a datatype, a function and a language tag.
        (
            "SELECT * FROM <{e}> FROM NAMED <urn:g:{e}> { GRAPH <{e}> { ?s <http://h/{e}/x> \
             \"see {e}\", 'a'^^<{e}>, 'b{n}'@en, '{n}'^^<urn:{n}> } \
             FILTER(<{e}>(?s) || ?s = <http://h:{n}/>) }"
                .into(),
            &[("e", "iri"), ("n", "int")],
            &[
                &[("e", "urn:z''"), ("n", "1")],
                &[("e", "http://h/a/../b"), ("n", "80")],
                &[
                    ("e", "http://www.w3.org/2001/XMLSchema#string"),
                    ("n", "80"),
                ],
            ],
        ),
        // Parts that are not a whole IRI, resolved only after they are in it.
        (
            "SELECT * { <http://h/{e}> ?p <{e}x> }".into(),
            &[("e", "iri")],
            &[
                &[("e", "a/../../b")],
                &[("e", "..")],
                &[("e", "#f")],
                &[("e", "?q=1'")],
            ],
        ),
        // One param twice, in strings of all four kinds, beside another one and
        // in a comment.
        (
            "SELECT * { VALUES ?v { '{a}{b}' \"-{a}-{a}-\" '''{b} {a}''' \"\"\"{a}\"\"\" } \
             # {a} {b}\n }"
                .into(),
            &[("a", "text"), ("b", "text")],
            &[
                &[("a", ""), ("b", "")],
                &[("a", "{b}"), ("b", "{a}")],
                &[("a", "'''"), ("b", "\"\"\"")],
            ],
        ),
        // A number that is a part of a name.
        (
            "PREFIX t: <urn:t:> SELECT ?v{n} { VALUES ?v{n} { t:a.b{n}.c } \
             _:b{n} t:{n} ?v{n}, ?v3 . ?v3 ?p _:b{n} }"
                .into(),
            &[("n", "int")],
            &[&[("n", "3")], &[("n", "0")]],
        ),
        // The forms of a query, a subquery, and a name of the template's own
        // that looks like a random one.
        (
            "CONSTRUCT { _:n ?p '{t}' . [] <urn:x> _:n } { ?s ?p '{t}' }".into(),
            &[("t", "text")],
            &[&[("t", "")], &[("t", "x")]],
        ),
        (
            "ASK { ?s ?p '{t}' { SELECT ?s (COUNT(?o) AS ?0123456789abcdef0123) \
             { ?s ?p ?o FILTER(?o != '{t}') } GROUP BY ?s LIMIT 3 } }"
                .into(),
            &[("t", "text")],
            &[&[("t", "")], &[("t", "x")]],
        ),
        (
            "DESCRIBE <{e}> ?s { ?s ?p '{t}' }".into(),
            &[("e", "iri"), ("t", "text")],
            &[&[("e", "urn:z"), ("t", "")]],
        ),
        (
            format!(
                "{p} * {{ ?s ?p ?o FILTER(x:integer(?o) = {{n}} || ?o = '{{t}}'^^x:date \
                     || REGEX(?o, '{{t}}', 'i') || LANG(?o) = '{{t}}') }}"
            ),
            &[("n", "int"), ("t", "text")],
            &[&[("n", "-1"), ("t", "")], &[("n", "3"), ("t", "a.b*")]],
        ),
    ];
    for (template, params, asks) in cases {
        let store = store();
        carry(&store, template, params);
        let query = store.query_get("q").unwrap().unwrap();
        for values in *asks {
            let args = values
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect();
            let text = query.render(&args);
            assert_eq!(
                text.unwrap_or_else(|e| panic!("{template} {values:?}: {e}")),
                unchecked(&query, &args)
            );
        }
    }
}

/// Markers are looked for in the template, never in a value.
#[test]
fn a_value_that_equals_a_marker_is_a_value() {
    let store = store();
    let template = "SELECT * { VALUES ?v { '{a}' '{b}' \"{e}\" {n} } }";
    let params = &[("a", "text"), ("b", "text"), ("e", "iri"), ("n", "int")];
    super::load(&store, template, params).unwrap();
    let markers = ["qxxxxxxx", "qzxxxxxx", "qjxxxxxx", "qvxxxxxx"];
    for a in markers {
        let e = format!("urn:{a}");
        let out = ask(
            &store,
            &[("a", a), ("b", markers[0]), ("e", &e), ("n", "73000")],
        );
        let out = out.unwrap();
        let got: Vec<_> = out["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["v"].clone())
            .collect();
        assert_eq!(got, [json!(a), json!(markers[0]), json!(e), json!(73000)]);
    }
    // And one that stands in the template is not used.
    let template = "SELECT * { VALUES ?v { '{a}' 'qxxxxxxx' 'qzxxxxxx' 70000 {n} } }";
    super::load(&store, template, &[("a", "text"), ("n", "int")]).unwrap();
    let out = ask(&store, &[("a", "x"), ("n", "1")]).unwrap();
    assert_eq!(out["rows"][1]["v"], "qxxxxxxx", "{out}");
    assert_eq!(out["rows"][3]["v"], 70000, "{out}");
}

/// A value that does not fit its place: refused with a text that names the
/// question, before anything runs.
#[test]
fn a_value_that_does_not_fit_its_place_is_refused() {
    let store = store();
    for (template, params, values) in [
        (
            "SELECT * { ?s ?p ?o } LIMIT {n}",
            &[("n", "int")],
            &[("n", "-512")],
        ),
        (
            "SELECT * { <http://h/{e}> ?p ?o }",
            &[("e", "iri")],
            &[("e", "a%zz")],
        ),
    ] {
        carry(&store, template, params);
        let err = refused(ask(&store, values), values);
        assert!(err.contains("not a valid SPARQL query"), "{err}");
    }
}

/// A definition of an earlier version may hold a param where only some values
/// parse. It answers the values that are only a name there and refuses others.
#[test]
fn an_older_definition_runs_only_for_values_that_stay_values() {
    let store = store();
    let name = "PREFIX t: <urn:test:> SELECT * { ?i t:{p} ?w }";
    carry(&store, name, &[("p", "text")]);
    assert_eq!(ask(&store, &[("p", "value")]).unwrap()["count"], 1);
    let attack = &[("p", "value ?w . GRAPH ?g { ?a ?b ?c }  ?i t:value")];
    refused(ask(&store, attack), attack);

    let tag = "SELECT * { VALUES ?v { 'x'@{l} } }";
    carry(&store, tag, &[("l", "text")]);
    assert_eq!(ask(&store, &[("l", "en-GB")]).unwrap()["count"], 1);
    refused(ask(&store, &[("l", "en 'hidden'")]), &[]);

    // A keyword is never a value. The registry has always refused this one.
    let order = template::Value {
        rendered: "DESC".into(),
        data: "DESC".into(),
        kind: ParamKind::Text,
    };
    let values = BTreeMap::from([("o", order)]);
    let bound = template::bind("q", "SELECT * { ?i ?p ?w } ORDER BY {o}(?w)", &values);
    let err = bound.err().unwrap().to_string();
    assert!(err.contains("named query 'q' is refused"), "{err}");
    assert!(err.contains("template does not parse"), "{err}");
}

/// The default of an optional param takes the same way as a value.
#[test]
fn a_default_is_checked_like_a_value() {
    let found = &FOUND[4];
    for (values, refused) in [(found.attack, true), (found.harmless, false)] {
        let store = store();
        let optional = |(name, value): &(&str, &str)| StoredParam {
            required: false,
            default: Some((*value).into()),
            ..param(name, "text")
        };
        let query = StoredQuery {
            name: "q".into(),
            description: String::new(),
            template: NORMALIZED.into(),
            dataset: None,
            params: values.iter().map(optional).collect(),
        };
        store.query_load(&query, TS).unwrap();
        assert_eq!(ask(&store, &[]).is_err(), refused, "{values:?}");
    }
}

/// Every built-in question with ordinary, empty and awkward values.
#[test]
fn no_built_in_question_is_refused() {
    let store = Store::open_in_memory().unwrap();
    for query in CATALOG {
        for (text, iri, int) in [
            ("ordinary", "urn:test:item", "3"),
            ("", "urn:a'b", "0"),
            ("it's \"a\\\n>:v.1.2 } #", "http://h/a/../b?c=(1)'''#d", "1"),
        ] {
            let value = |kind| match kind {
                ParamKind::Iri => iri,
                ParamKind::Text => text,
                ParamKind::Int => int,
            };
            let params: BTreeMap<_, _> = query
                .params
                .iter()
                .map(|p| (p.name, value(p.kind)))
                .collect();
            for params in [
                params.clone(),
                params
                    .into_iter()
                    .filter(|(n, _)| query.params.iter().any(|p| p.name == *n && p.required))
                    .collect(),
            ] {
                let out = tool_ask(&store, &json!({"name": query.name, "params": params}));
                assert!(out.is_ok(), "{} {params:?}: {out:?}", query.name);
            }
        }
    }
}

/// A query written anew from its parsed form is compared as well.
#[test]
fn a_rewritten_query_is_checked_again() {
    let store = store();
    let template = "SELECT (COUNT(*) AS ?n) FROM <urn:test:set> { ?i ?p ?w \
                    FILTER(?w != '{t}' && ?w != {n}) } GROUP BY (STR(?w)) LIMIT {n}";
    super::load(&store, template, &[("t", "text"), ("n", "int")]).unwrap();
    let query = store.query_get("q").unwrap().unwrap();
    for (t, n) in [("", "0"), ("it's \"a\\\n>:v.1.2 } #", "7")] {
        let args = BTreeMap::from([("t".to_string(), t.to_string()), ("n".into(), n.into())]);
        let bound = query.bind(&args).unwrap();
        let parser = crate::sparql::sparql_parser();
        let mut parsed = crate::sparql_structure::parse_query(parser, &bound.text)
            .unwrap()
            .unwrap();
        let dataset = template::dataset_mut(&mut parsed);
        let members = dataset.as_mut().unwrap();
        members.default = vec![oxrdf::NamedNode::new_unchecked(HIDDEN)];
        let dataset = dataset.clone();
        let text = parsed.to_string();
        let check = |text: &str| bound.intended.check_rewritten(text, dataset.as_ref());
        check(&text).unwrap();
        assert!(check(&text.replace("&&", "||")).is_err());
        assert!(check(&text.replace(HIDDEN, "urn:test:other")).is_err());
        assert!(check(&text.replace("LIMIT ", "LIMIT 1")).is_err());
    }
}

/// The columns of a `*` are sorted by name, so a name with a param in it stands
/// at another place than its marker. That is not a change of the question.
#[test]
fn the_columns_of_a_star_may_be_ordered_by_the_value() {
    let star = "SELECT * { ?i <urn:p> ?v1 . ?i <urn:q> ?v{n} }";
    let cases: &[(&str, &[&str])] = &[
        (star, &["0", "1", "2", "10", "70000", "70001", "9"]),
        ("DESCRIBE * { ?i ?p ?v1 . ?i ?q ?v{n} }", &["0", "1", "2"]),
        // Any spelling that the parser takes.
        (
            "select#*\n Distinct # all\n\t*{ ?i ?p ?v1, ?v{n}, 'SELECT * {' }",
            &["0", "1", "2"],
        ),
        ("SELECT reduced*WHERE{ ?i ?p ?v1, ?v{n} }", &["0", "1", "2"]),
        // Within each other, beside written columns, and below an expression.
        (
            "SELECT * { { SELECT * { ?i ?p ?v1, ?v{n} } } { SELECT ?v5 ?v{n} ?i \
             { ?i ?p ?v5, ?v{n} } } FILTER EXISTS { SELECT * { ?i ?q ?v7, ?v{n} } } }",
            &["0", "1", "2", "6", "8"],
        ),
        (
            "SELECT ?v5 ?v{n} (COUNT(DISTINCT *) AS ?c) { { SELECT * { ?i ?p ?v5, ?v{n} } } \
             FILTER(?distinct * 2 > 1 || true) } GROUP BY ?v5 ?v{n} LIMIT {n}",
            &["0", "6"],
        ),
        // The parser gives these a `*` that nobody wrote.
        ("ASK { ?i ?p ?v1, ?v{n} }", &["0", "1", "2"]),
        ("CONSTRUCT WHERE { ?i ?p ?v1, ?v{n} }", &["0", "1", "2"]),
        (
            "CONSTRUCT { ?i ?p ?v{n} } { ?i ?p ?v1, ?v{n} } LIMIT {n}",
            &["0", "1", "2"],
        ),
        ("ASK { { SELECT * { ?i ?p ?v1, ?v{n} } } }", &["0", "2"]),
        (
            "ASK { { SELECT ?v5 ?v{n} { ?i ?p ?v5, ?v{n} } } }",
            &["0", "9"],
        ),
        (
            "CONSTRUCT { ?i ?p ?v{n} } { SELECT * { ?i ?p ?v1, ?v{n} } }",
            &["0", "2"],
        ),
    ];
    for (template, values) in cases {
        let store = store();
        super::load(&store, template, &[("n", "int")]).unwrap();
        let query = store.query_get("q").unwrap().unwrap();
        for n in *values {
            let args = BTreeMap::from([("n".to_string(), (*n).to_string())]);
            let bound = query.bind(&args);
            let bound = bound.unwrap_or_else(|e| panic!("{template} {n}: {e}"));
            assert_eq!(bound.text, unchecked(&query, &args));
            // And written anew, as on the routed path.
            let parser = crate::sparql::sparql_parser();
            let parsed = crate::sparql_structure::parse_query(parser, &bound.text);
            let mut parsed = parsed.unwrap().unwrap();
            let text = parsed.to_string();
            let dataset = template::dataset_mut(&mut parsed);
            let again = bound.intended.check_rewritten(&text, dataset.as_ref());
            again.unwrap_or_else(|e| panic!("{template} {n}, written anew: {e}"));
        }
    }
    // The answer has the order that the query has by itself.
    let store = store();
    super::load(
        &store,
        "SELECT * { ?i <urn:test:value> ?v1, ?v{n} }",
        &[("n", "int")],
    )
    .unwrap();
    for n in ["0", "1", "2"] {
        assert_eq!(ask(&store, &[("n", n)]).unwrap()["count"], 1, "{n}");
    }
}

/// Columns that the author wrote have the order in which they are written. A
/// text with another order is another question, also if it is the order that a
/// `*` would give, and also in a query that has a `*` somewhere else.
#[test]
fn another_order_of_written_columns_is_refused() {
    let store = store();
    let body = "{ ?i <urn:p> ?v5 . ?i <urn:q> ?v0 }";
    for (template, same, others) in [
        (
            "ASK { { SELECT ?i ?v5 ?v{n} { ?i <urn:p> ?v5 . ?i <urn:q> ?v{n} } } }",
            format!("ASK {{ SELECT * {{ SELECT ?i ?v5 ?v0 {body} }} }}"),
            vec![format!("ASK {{ SELECT * {{ SELECT ?i ?v0 ?v5 {body} }} }}")],
        ),
        (
            "SELECT ?i ?v5 ?v{n} { ?i <urn:p> ?v5 . ?i <urn:q> ?v{n} }",
            format!("SELECT ?i ?v5 ?v0 {body}"),
            vec![
                format!("SELECT ?i ?v0 ?v5 {body}"),
                format!("SELECT ?v5 ?i ?v0 {body}"),
                format!("SELECT ?i ?v5 {body}"),
                format!("SELECT * {body}"),
            ],
        ),
        (
            "SELECT ?i ?v5 ?v{n} { SELECT * { ?i <urn:p> ?v5 . ?i <urn:q> ?v{n} } }",
            format!("SELECT ?i ?v5 ?v0 {{ SELECT * {body} }}"),
            vec![
                format!("SELECT ?i ?v0 ?v5 {{ SELECT * {body} }}"),
                format!("SELECT * {{ SELECT * {body} }}"),
                format!("SELECT ?i ?v5 ?v0 {{ SELECT ?i ?v5 ?v0 {body} }}"),
            ],
        ),
        (
            "SELECT * { ?i <urn:p> ?v5 . ?i <urn:q> ?v{n} }",
            format!("SELECT * {body}"),
            vec![
                format!("SELECT ?i ?v5 ?v0 {body}"),
                format!("SELECT ?i ?v0 {body}"),
                "SELECT * { ?i <urn:p> ?v5 . ?i <urn:q> ?v2 }".into(),
            ],
        ),
    ] {
        super::load(&store, template, &[("n", "int")]).unwrap();
        let query = store.query_get("q").unwrap().unwrap();
        let bound = query
            .bind(&BTreeMap::from([("n".into(), "0".into())]))
            .unwrap();
        bound.intended.check_rewritten(&same, None).unwrap();
        for other in others {
            let err = bound.intended.check_rewritten(&other, None);
            let err = err.expect_err(&other).to_string();
            assert!(err.contains("would change the query itself"), "{err}");
        }
    }
}

/// Numbers that hold or outgrow a marker, in every built-in question that takes
/// one. All of them count or group, so the parser makes names up.
#[test]
fn a_built_in_question_takes_every_number_that_fits() {
    let store = Store::open_in_memory().unwrap();
    let mut asked = 0;
    for query in CATALOG {
        let numbers = query.params.iter().filter(|p| p.kind == ParamKind::Int);
        if numbers.count() == 0 {
            continue;
        }
        for n in ["100000", "70000", "70001", "9223372036854775807", "-5"] {
            let value = |kind| match kind {
                ParamKind::Int => n,
                _ => "urn:test:item",
            };
            let params = query.params.iter().map(|p| (p.name, value(p.kind)));
            let params: BTreeMap<_, _> = params.collect();
            let out = tool_ask(&store, &json!({"name": query.name, "params": params}));
            asked += 1;
            if n == "-5" {
                // Every one is a LIMIT, which takes no negative number.
                let err = out.unwrap_err().to_string();
                assert!(err.contains("no negative number"), "{}: {err}", query.name);
            } else {
                assert!(out.is_ok(), "{} {n}: {out:?}", query.name);
            }
        }
    }
    assert!(asked >= 50, "{asked}");
}
