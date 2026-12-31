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
    for iri in ["urn:test:plain", "urn:x'AS?leak)BIND('x"] {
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
