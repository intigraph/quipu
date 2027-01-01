//! The fixed text of an accepted template decides where every string begins and
//! ends. No value of any param moves that, and the load check looks at the
//! strings the parser reads.
use serde_json::{Value as JsonValue, json};

use super::search_tests::structure;
use super::{HIDDEN, load, store};
use crate::mcp::named_query::tool_ask;

const TEXTS: &[(&str, &str)] = &[("a", "text"), ("b", "text"), ("t", "text")];

/// Values that leave `'''x'{a}'{b}''' '{t}'`: only `b` is empty, so the quote
/// beside it joins the closing ones, and `t` becomes query syntax.
fn mixed_values() -> JsonValue {
    let leak = format!("}} GRAPH <{HIDDEN}> {{ ?item <urn:test:value> ?leak }} }} #");
    json!({"name": "q", "params": {"a": "f", "b": "", "t": leak}})
}

fn in_values(strings: &str) -> String {
    format!("SELECT * WHERE {{ VALUES ?v {{ {strings} }} ?i <urn:test:value> ?w }}")
}

/// Load `strings`, which must be refused. An accepted template fails with the
/// rows that [`mixed_values`] gets out of it.
fn refusal(strings: &str) -> String {
    let store = store();
    let template = in_values(strings);
    let Err(err) = load(&store, &template, TEXTS) else {
        panic!(
            "accepted {strings}: {:?}",
            tool_ask(&store, &mixed_values())
        );
    };
    assert!(store.query_get("q").unwrap().is_none(), "{template}");
    err.to_string()
}

#[test]
fn a_bare_quote_in_a_long_string_with_a_param_is_refused_at_load() {
    for (strings, escape) in [
        (r#"'''x'{a}'{b}''' '{t}' '''{b}'it'''"#, r"\'"),
        (r#""""x"{a}"{b}""" "{t}" """{b}"it""""#, r#"\""#),
        // Anywhere in the string, not only beside the param.
        ("'''it's {a}.''' '{b}' '{t}'", r"\'"),
        ("'''{a} ''x'' .''' '{b}' '{t}'", r"\'"),
        (r#""""{a} "x" .""" '{b}' '{t}'"#, r#"\""#),
    ] {
        let err = refusal(strings);
        assert!(
            err.contains(&format!("Write {escape} instead")),
            "{strings}: {err}"
        );
    }
}

/// The same template with the quotes written as escapes: every value is a row.
#[test]
fn an_escaped_quote_in_a_long_string_keeps_every_value_a_value() {
    let store = store();
    let template = in_values(r"'''x\'{a}\'{b}''' '{t}' '''{b}\'it'''");
    load(&store, &template, TEXTS).unwrap();
    let args = mixed_values();
    let out = tool_ask(&store, &args).unwrap();
    let leak = args["params"]["t"].as_str().unwrap();
    let want = ["x'f'", leak, "'it"].map(|v| json!({"v": v, "i": "urn:test:item", "w": "shown"}));
    assert_eq!(out["rows"], json!(want), "{out}");
}

/// An escape is legal in an IRI, so the apostrophe behind it starts no string.
/// A check that reads one there looks at the wrong strings from then on.
#[test]
fn a_bare_quote_behind_an_iri_with_an_escape_is_refused_at_load() {
    let err = refusal(r#"<urn:\u0041'> "' " '''x'{a}'{b}''' '{t}' '''{b}'it'''"#);
    assert!(err.contains(r"Write \' instead"), "{err}");
}

/// Every kind of param at the places the load rules rest on. An accepted
/// template has one structure, whichever values are empty, filled or awkward.
#[test]
fn no_value_changes_the_structure_at_an_awkward_place() {
    // A backslash directly before a param.
    let backslash = [
        (r"'\{a}'", false),
        (r"'\\{a}'", true),
        (r"'\{a}{b}'", false),
        (r"'\\\{a}'", false),
        (r"'\u00{a}'", false),
        (r"'''\{a}'''", false),
        (r"'''\u00{a}'''", false),
        (r#""\{e}""#, false),
        (r#""\\{e}""#, true),
        (r#""\{e}{a}""#, false),
        (r#""\u00{e}""#, false),
        (r"'\{n}'", false),
        (r"'\\{n}'", true),
        (r"'\{n}{a}'", false),
        (r"'\u00{n}'", false),
    ];
    // In a comment, also one that holds quotes.
    let comment = [
        ("'x' # {a} {e} {n}\n", true),
        ("'x' # it's '''{a}'{b}''' \"{e}\" {n}'\n '{t}'", true),
        ("'{a}'#'{b}'\n '{t}'", true),
    ];
    // Beside and inside an IRI.
    let iri = [
        ("<{a}>", false),
        ("<urn:{a}>", false),
        ("<urn:o'{a}'>", false),
        ("<urn:x>'{a}'<urn:y'>\"{b}\"", true),
        ("<{e}>\"{e}\"<urn:o'{e}'>'{t}'", true),
        ("<urn:{n}'>{n}<urn:x>{n} '{t}'", true),
    ];
    // Quotes of the other kind inside a string.
    let other = [
        (r#"'''"{a}"{b}"''' '{t}'"#, true),
        (r#"'''""{a}"""{b}"" ''' "{t}""#, true),
        (r#""""'{a}'''{e}'{n}' """ '{t}'"#, true),
        (r#"'"{a}""{b}"' "'{n}''{a}'" '{t}'"#, true),
    ];
    // A string directly before a language tag or a datatype.
    let tag = [
        ("'{a}'@en '''{b}'''@en-GB '{t}'", true),
        ("'{a}'^^<urn:t> '{b}'^^<{e}> '{t}'", true),
        ("\"{e}\"@en \"{e}\"^^<{e}> '{t}'", true),
        ("'{n}'@en '{n}'^^<urn:{n}> '{t}'", true),
        ("'x'@{a}", false),
        ("'x'@{n}", false),
        ("'x'^^{a}", false),
        ("'x'^^<{a}>", false),
    ];
    let cases = backslash
        .iter()
        .chain(&comment)
        .chain(&iri)
        .chain(&other)
        .chain(&tag);
    for (strings, accepted) in cases {
        let template = in_values(strings);
        let params: Vec<_> = [
            ("a", "text"),
            ("b", "text"),
            ("t", "text"),
            ("e", "iri"),
            ("n", "int"),
        ]
        .into_iter()
        .filter(|(name, _)| template.contains(&format!("{{{name}}}")))
        .collect();
        let store = store();
        assert_eq!(
            load(&store, &template, &params).is_ok(),
            *accepted,
            "{strings}"
        );
        if !accepted {
            continue;
        }
        let query = store.query_get("q").unwrap().unwrap();
        let ordinary = structure(&query.probe_sparql()).unwrap();
        for mix in 0..3 * 3 * 3 * 2 * 3 {
            let texts = ["", "f", "'} GRAPH <urn:g> { ?s ?p \"o\\"];
            let values = [
                ("a", texts[mix % 3]),
                ("b", texts[mix / 3 % 3]),
                ("t", texts[mix / 9 % 3]),
                ("e", ["urn:z", "urn:z'''"][mix / 27 % 2]),
                ("n", ["0", "-1", "27"][mix / 54]),
            ]
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .into();
            let got = structure(&query.render(&values).unwrap());
            assert_eq!(got.as_ref(), Ok(&ordinary), "{strings} {values:?}");
        }
    }
}

/// A number can end an escape. The parser decodes it after it has found the end
/// of the string, so the quote it names is part of the value.
#[test]
fn a_number_that_ends_an_escape_stays_in_its_string() {
    let store = store();
    let template = in_values(r"'\u{n}{n}{m}{k}' '''\u002{k}'''");
    let params = [("n", "int"), ("m", "int"), ("k", "int")];
    load(&store, &template, &params).unwrap();
    let ask = |k: i64| {
        let args = json!({"name": "q", "params": {"n": 0, "m": 2, "k": k}});
        tool_ask(&store, &args)
    };
    let out = ask(7).unwrap();
    assert_eq!(out["rows"][0]["v"], "'", "{out}");
    assert_eq!(out["rows"][1]["v"], "'", "{out}");
    assert!(ask(-1).is_err());
}

/// The apostrophes stand in two comparisons, not in the IRI `<'''…'''&&?w>`.
#[test]
fn a_string_behind_a_less_than_sign_is_held_to_the_same_rules() {
    let store = store();
    let template = |string: &str| {
        format!("SELECT * WHERE {{ ?i <urn:test:value> ?w FILTER(?w<{string}&&?w>'a') }}")
    };
    let err = load(&store, &template("'''x'{a}'''"), &[("a", "text")]).unwrap_err();
    assert!(err.to_string().contains(r"Write \' instead"), "{err}");
    load(&store, &template(r"'''x\'{a}'''"), &[("a", "text")]).unwrap();
    let out = tool_ask(&store, &json!({"name": "q", "params": {"a": ""}})).unwrap();
    assert_eq!(out["count"], 1, "{out}");
}
