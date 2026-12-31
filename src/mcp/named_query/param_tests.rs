//! A parameter value stays a value: it reaches the query unchanged and never
//! becomes query syntax, whatever quotes the template puts around it.
use serde_json::json;

use super::{CATALOG, ParamKind, tool_ask};
use crate::Store;
use crate::store::queries::{StoredParam, StoredQuery};

const TS: &str = "2026-12-31T00:00:00Z";
const HIDDEN: &str = "urn:test:graph-hidden";

/// Quotes, escapes, line breaks, look-alike escapes and placeholders.
const VALUES: &[&str] = &[
    "",
    "it's",
    "say \"hi\"",
    "''' and \"\"\"",
    "back\\slash",
    "trailing\\",
    "trailing quote\"",
    "line\nbreak",
    "cr\r\nlf\r",
    "tab\there",
    "\\n \\u0027 \\u0022 \\u000A \\U00000027",
    "naïve 日本語 🦙",
    "{other} {t}",
];

fn store() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    for (graph, value) in [(None, "shown"), (Some(HIDDEN), "hidden")] {
        let g = graph.map_or(0, |iri| store.graph_create(iri).unwrap());
        let ttl = format!("<urn:test:item> <urn:test:value> \"{value}\" .");
        crate::rdf::ingest_rdf_to_graph(
            &mut store,
            ttl.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            TS,
            None,
            None,
            g,
        )
        .unwrap();
    }
    store
}

fn param(name: &str, kind: &str) -> StoredParam {
    StoredParam {
        name: name.into(),
        kind: kind.into(),
        required: true,
        default: None,
        description: String::new(),
    }
}

fn load(store: &Store, template: &str, params: &[(&str, &str)]) -> crate::Result<()> {
    let query = StoredQuery {
        name: "q".into(),
        description: String::new(),
        template: template.into(),
        dataset: None,
        params: params.iter().map(|(n, k)| param(n, k)).collect(),
    };
    store.query_load(&query, TS)
}

#[test]
fn a_text_value_reaches_the_query_unchanged_in_every_quote_form() {
    let store = store();
    for quote in ["'", "\"", "'''", "\"\"\""] {
        let template = format!(
            "SELECT ?v WHERE {{ <urn:test:item> <urn:test:value> ?any BIND({quote}{{t}}{quote} AS ?v) }}"
        );
        load(&store, &template, &[("t", "text")]).unwrap();
        for value in VALUES {
            let out = tool_ask(&store, &json!({"name": "q", "params": {"t": value}}))
                .unwrap_or_else(|e| panic!("{quote} {value:?}: {e}"));
            assert_eq!(out["count"], 1, "{quote} {value:?}: {out}");
            assert_eq!(out["rows"][0]["v"], *value, "{quote}: {out}");
        }
    }
}

#[test]
fn a_text_value_cannot_add_a_graph_pattern() {
    let store = store();
    for quote in ["'", "\"", "'''", "\"\"\""] {
        let template = format!(
            "SELECT * WHERE {{ ?item <urn:test:value> ?v . FILTER(?v = {quote}{{t}}{quote}) }}"
        );
        load(&store, &template, &[("t", "text")]).unwrap();
        let value =
            format!("shown{quote}) GRAPH <{HIDDEN}> {{ ?item <urn:test:value> ?leak }} }} #");
        let out = tool_ask(&store, &json!({"name": "q", "params": {"t": value}})).unwrap();
        assert_eq!(out["count"], 0, "{quote}: {out}");
        let control = tool_ask(&store, &json!({"name": "q", "params": {"t": "shown"}})).unwrap();
        assert_eq!(control["count"], 1, "{quote}: {control}");
    }
}

/// `{e}` arrives as the text value. Filled one after the other, the IRI's legal
/// apostrophe would land inside the string and end it.
#[test]
fn a_value_that_names_another_placeholder_is_not_filled_again() {
    let store = store();
    load(
        &store,
        "SELECT * WHERE { <urn:test:item> <urn:test:value> ?any \
         BIND('{t}' AS ?v) FILTER(<{e}> != <urn:test:none>) }",
        &[("t", "text"), ("e", "iri")],
    )
    .unwrap();
    for iri in ["urn:x'AS?leak)BIND('x", "urn:test:plain"] {
        let out = tool_ask(
            &store,
            &json!({"name": "q", "params": {"t": "{e}", "e": iri}}),
        )
        .unwrap();
        assert_eq!(
            out["rows"],
            json!([{"any": "shown", "v": "{e}"}]),
            "{iri}: {out}"
        );
    }
}

#[test]
fn a_text_param_outside_a_string_is_refused_at_load() {
    let store = store();
    for template in [
        "SELECT ?s WHERE { ?s <urn:test:{t}> ?o }",
        "PREFIX ex: <urn:test:> SELECT ?s WHERE { ?s ex:{t} ?o }",
        "SELECT ?s WHERE { ?s ?p ?{t} }",
        "SELECT ?s WHERE { ?s ?p 'x'@{t} }",
        // One use in a string does not excuse the other.
        "SELECT ?s WHERE { ?s <urn:test:{t}> '{t}' }",
    ] {
        let err = load(&store, template, &[("t", "text")])
            .expect_err(template)
            .to_string();
        assert!(
            err.contains("text param 't'") && err.contains("outside a string"),
            "{template}: {err}"
        );
        assert!(store.query_get("q").unwrap().is_none(), "{template}");
    }
    // The same places stay open to a kind that is validated for them, and an
    // apostrophe in an IRI or a comment does not start a string.
    for (template, params) in [
        (
            "SELECT ?s WHERE { ?s <{e}> ?o } LIMIT {n}",
            &[("e", "iri"), ("n", "int")][..],
        ),
        (
            "SELECT ?s WHERE { ?s <urn:o'brien> \"{t}\" } # it's",
            &[("t", "text")][..],
        ),
    ] {
        load(&store, template, params).unwrap_or_else(|e| panic!("{template}: {e}"));
    }
}

/// The compiled-in catalog skips the load check, so hold it to the same rule.
#[test]
fn compiled_in_text_params_all_stand_in_strings() {
    for query in CATALOG {
        let stored = StoredQuery {
            name: query.name.into(),
            description: String::new(),
            template: query.template.into(),
            dataset: None,
            params: query
                .params
                .iter()
                .map(|p| param(p.name, p.kind.label()))
                .collect(),
        };
        stored.validate().unwrap();
        assert!(query.params.iter().any(|p| p.kind != ParamKind::Text));
    }
}

/// An IRI value may hold `'`, `;`, `(`, `?` and more, unescaped. It stays a
/// value inside `<…>` and inside a double-quoted string, and nowhere else.
#[test]
fn an_iri_param_where_its_value_could_leave_is_refused_at_load() {
    let store = store();
    for template in [
        // The IRI ends its own string, and with it every string behind it.
        "SELECT ?v WHERE { ?item <urn:test:value> ?w \
         FILTER(?w != '{e}' && ?w != '{t}') BIND(?w AS ?v) }",
        "SELECT * WHERE { ?s ?p ?o FILTER(?o != '{t}' && ?o != '{e}') }",
        // One apostrophe is legal inside this form, three end it.
        "SELECT * WHERE { ?s ?p ?o FILTER(?o != '''{e}''' && ?o != '{t}') }",
        "PREFIX ex: <urn:test:> SELECT * WHERE { ?s ex:{e} '{t}' }",
        "PREFIX ex: <urn:test:> SELECT * WHERE { ?s ex:a{e} '{t}' }",
        // A quote later in the template must not hide the bare use.
        "PREFIX ex: <urn:test:> SELECT * WHERE { ?s ex:{e} ?o # '{t}'''\n }",
        // One good use does not excuse the other.
        "SELECT * WHERE { ?s <{e}> ?o FILTER(?o != '{e}' && ?o != '{t}') }",
    ] {
        let err = load(&store, template, &[("e", "iri"), ("t", "text")])
            .expect_err(template)
            .to_string();
        assert!(
            err.contains("iri param 'e'") && err.contains("<{e}>"),
            "{template}: {err}"
        );
        assert!(store.query_get("q").unwrap().is_none(), "{template}");
    }
}

#[test]
fn an_iri_value_reaches_every_accepted_place_unchanged() {
    let store = store();
    for (template, prefix) in [
        ("BIND(STR(<{e}>) AS ?v)", ""),
        ("BIND(STR(<urn:test:{e}>) AS ?v)", "urn:test:"),
        ("BIND(\"{e}\" AS ?v)", ""),
        ("BIND(\"\"\"{e}\"\"\" AS ?v)", ""),
        ("BIND(<{e}> AS ?i) # '{e}'\n BIND(STR(?i) AS ?v)", ""),
    ] {
        let template =
            format!("SELECT ?v WHERE {{ <urn:test:item> <urn:test:value> ?any {template} }}");
        load(&store, &template, &[("e", "iri")]).unwrap_or_else(|e| panic!("{template}: {e}"));
        for iri in [
            "urn:test:plain",
            "urn:x'&&?w!=",
            "urn:x''');?p?o",
            "urn:x:naïve",
        ] {
            let out = tool_ask(&store, &json!({"name": "q", "params": {"e": iri}}))
                .unwrap_or_else(|e| panic!("{template} {iri}: {e}"));
            assert_eq!(
                out["rows"],
                json!([{"v": format!("{prefix}{iri}")}]),
                "{template} {iri}"
            );
        }
    }
}

/// An empty value is legal text. In a string that touches the next one it makes
/// `'''`, which opens a long string and moves `<{e}>` into it.
#[test]
fn an_empty_text_value_cannot_move_an_iri_param_into_a_string() {
    let store = store();
    let params = &[("t", "text"), ("e", "iri")][..];
    let touching = "SELECT * WHERE { VALUES ?v { '{t}''b' <{e}> 'c''{t}' } }";
    let err = load(&store, touching, params).unwrap_err().to_string();
    assert!(err.contains("iri param 'e'"), "{err}");
    let spaced = "SELECT * WHERE { VALUES ?v { '{t}' 'b' <{e}> 'c' '{t}' } }";
    load(&store, spaced, params).unwrap();
    let args = json!({"t": "", "e": "urn:x'''y"});
    let out = tool_ask(&store, &json!({"name": "q", "params": args})).unwrap();
    assert_eq!(
        out["rows"],
        json!([{"v": ""}, {"v": "b"}, {"v": "urn:x'''y"}, {"v": "c"}, {"v": ""}])
    );
}

/// An int is rendered from a parsed `i64`: digits and at most one minus. That
/// cannot end a string, an IRI or a comment, so no place is refused for it.
#[test]
fn an_int_param_stays_a_number_in_every_place() {
    let store = store();
    load(
        &store,
        "SELECT ?v ?s ?i WHERE { <urn:test:item> <urn:test:value> ?any \
         BIND({n} AS ?v) BIND('{n}' AS ?s) BIND(STR(<urn:n:{n}>) AS ?i) }",
        &[("n", "int")],
    )
    .unwrap();
    for n in [i64::MIN, -1, 0, i64::MAX] {
        let out = tool_ask(&store, &json!({"name": "q", "params": {"n": n}})).unwrap();
        assert_eq!(out["rows"][0]["s"], n.to_string(), "{out}");
        assert_eq!(out["rows"][0]["i"], format!("urn:n:{n}"), "{out}");
    }
    for bad in ["1 } #", "1'", "", "0x1"] {
        assert!(tool_ask(&store, &json!({"name": "q", "params": {"n": bad}})).is_err());
    }
}
