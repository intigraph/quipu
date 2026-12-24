use super::*;
use crate::reasoner::RULE_NS;

const EX: &str = "http://ex/";

fn rules(rules: &[(&str, &str, &str)]) -> String {
    let mut ttl = format!("@prefix rule: <{RULE_NS}> .\n");
    for (id, head, body) in rules {
        ttl += &format!(
            "<{EX}rules/{id}> a rule:Rule ; rule:id \"{id}\" ; rule:head '{head}' ; rule:body '{body}' .\n"
        );
    }
    ttl
}

fn split(ttl: &str) -> (Vec<String>, Vec<String>) {
    let checked = check_rules(ttl, Some(EX)).unwrap();
    (
        checked.ruleset.rules.into_iter().map(|r| r.id).collect(),
        checked.rejected.into_iter().map(|r| r.id).collect(),
    )
}

#[test]
fn a_negation_cycle_rejects_the_cycle_and_what_negates_it() {
    let (live, rejected) = split(&rules(&[
        ("A", "a(?x, ?y)", "p(?x, ?y), not b(?x, ?y)"),
        ("B", "b(?x, ?y)", "p(?x, ?y), not a(?x, ?y)"),
        // Derives less than it should, which is sound.
        ("READS", "r(?x, ?y)", "a(?x, ?y)"),
        // Would derive more than it should: a and r are incomplete.
        ("NEGATES", "n(?x, ?y)", "p(?x, ?y), not r(?x, ?y)"),
        ("APART", "z(?x, ?y)", "p(?x, ?y), not q(?x, ?y)"),
    ]));
    assert_eq!(live, ["APART", "READS"]);
    assert_eq!(rejected, ["A", "B", "NEGATES"]);
}

#[test]
fn positive_recursion_is_usable() {
    let (live, rejected) = split(&rules(&[("T", "p(?x, ?z)", "p(?x, ?y), p(?y, ?z)")]));
    assert_eq!((live.len(), rejected.len()), (1, 0));
}

#[test]
fn only_a_document_that_is_not_turtle_fails_as_a_whole() {
    assert!(matches!(
        check_rules("<unclosed", None),
        Err(ReasonerError::Turtle(_))
    ));
    let (live, rejected) = split(&format!(
        "@prefix rule: <{RULE_NS}> . <{EX}r> a rule:Rule ; rule:id \"NOBODY\" ; rule:head \"h(?x, ?y)\" ."
    ));
    assert!(live.is_empty());
    assert_eq!(rejected, ["NOBODY"]);
}

/// Every message names what the author wrote, never a term built out of it.
#[test]
fn misplaced_punctuation_is_reported_where_it_is() {
    for (body, quoted) in [
        ("p(?x ?y)", r#""?x ?y""#),
        ("p(?x, ?y) q(?x, ?y)", r#""?y) q(?x""#),
        ("p q(?x, ?y)", r#""p q""#),
        ("p(?x, <http://ex/a)", r#""<http://ex/a""#),
        ("p(?x, sum(?y))", r#""sum(?y)""#),
    ] {
        let checked = check_rules(&rules(&[("R", "h(?x, ?x)", body)]), Some(EX)).unwrap();
        let message = checked.rejected[0].error.to_string();
        assert!(
            message.contains(&format!("{:?}", quoted.trim_matches('"'))),
            "{message}"
        );
        assert!(message.contains("rule:body"), "{message}");
    }
}

#[test]
fn every_shipped_rule_file_is_usable() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/shapes");
    let mut rules = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "ttl") {
            continue;
        }
        let checked = check_rules(&std::fs::read_to_string(&path).unwrap(), None).unwrap();
        let rejected = &checked.rejected;
        assert!(rejected.is_empty(), "{}: {rejected:?}", path.display());
        rules += checked.ruleset.len();
    }
    assert!(rules > 0);
}

#[test]
fn a_set_answers_for_its_own_faults_and_those_it_causes() {
    let mut store = Store::open_in_memory().unwrap();
    store.set_base_ns(EX);
    let ts = "2026-01-01T00:00:00Z";
    store
        .load_shapes("old", &rules(&[("OLD", "h(?x)", "p(?x, ?y)")]), ts)
        .unwrap();
    let ok = rules(&[("OK", "k(?x, ?y)", "p(?x, ?y), not m(?x, ?y)")]);
    store.refuse_unusable_rules("ok", &ok).unwrap();
    store.load_shapes("ok", &ok, ts).unwrap();

    // Closing a cycle breaks OK too, and both are named.
    let cycle = rules(&[("NEW", "m(?x, ?y)", "k(?x, ?y)")]);
    let error = store.refuse_unusable_rules("new", &cycle).unwrap_err();
    assert!(error.to_string().contains("negation cycle"), "{error}");
    // Storing the old set again is a new decision, so it is judged again.
    let again = rules(&[("OLD", "h(?x)", "p(?x, ?y)")]);
    let error = store.refuse_unusable_rules("old", &again).unwrap_err();
    assert!(error.to_string().contains("\"OLD\""), "{error}");
    // SHACL alone has no rule to judge.
    store
        .refuse_unusable_rules(
            "shape",
            "<http://ex/S> a <http://www.w3.org/ns/shacl#NodeShape> .",
        )
        .unwrap();
}
