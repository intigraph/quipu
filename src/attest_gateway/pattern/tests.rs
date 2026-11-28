use super::*;
use crate::store::attested_write::{Expect, TypedValue};
use proptest::prelude::*;
use serde_json::json;

const ANSWER: &str = "urn:graph:answers";
const REQUEST: &str = "urn:graph:requests";
const ITEM: &str = "urn:graph:items";
const REQUEST_ID: &str = "urn:request:one";
const PREFIX: &str = "urn:example:operation:";

fn make(id: &str, action: Action, choice: Option<&str>, note: &str) -> Proposal {
    let op = format!("{PREFIX}{id}");
    let rev = format!("{REQUEST_ID}#r-1");
    let mut datums = vec![
        json!({"s":op,"p":"urn:p:type","o":{"kind":"iri","value":if action==Action::Comment {"urn:type:Comment"} else {"urn:type:Decision"}}}),
        json!({"s":op,"p":"urn:p:request","o":{"kind":"iri","value":REQUEST_ID}}),
        json!({"s":op,"p":"urn:p:revision","o":{"kind":"int","value":1}}),
        json!({"s":op,"p":"urn:p:seed","o":{"kind":"iri","value":"urn:item:one"}}),
        json!({"s":op,"p":"urn:p:action","o":{"kind":"str","value":action.name()}}),
        json!({"s":op,"p":"urn:p:id","o":{"kind":"str","value":id}}),
    ];
    if let Some(choice) = choice {
        datums.push(json!({"s":op,"p":"urn:p:choice","o":{"kind":"str","value":choice}}));
    }
    if !note.is_empty() {
        datums.push(json!({"s":op,"p":"urn:p:comment","o":{"kind":"str","value":note}}));
    }
    if action != Action::Comment {
        datums.push(json!({"s":rev,"p":"urn:p:decided","o":{"kind":"iri","value":op}}));
    }
    serde_json::from_value(json!({"signer":"dGVzdA","graph":ANSWER,"datums":datums,"expect":[
        {"graph":REQUEST,"s":REQUEST_ID,"p":"urn:p:head","o":{"kind":"int","value":1}},
        {"graph":ANSWER,"s":rev,"p":"urn:p:decided","o":null},
        {"graph":ITEM,"s":"urn:item:one","p":"urn:p:revision","o":{"kind":"int","value":1}},
        {"graph":ITEM,"s":"urn:item:one","p":"urn:p:status","o":{"kind":"iri","value":"urn:status:open"}},
        {"graph":ANSWER,"s":op,"p":"urn:p:type","o":null}
    ]})).unwrap()
}

fn shape(action: Action, choice: Option<&str>) -> Shape {
    let prototype = make(
        MARKER_ID,
        action,
        choice,
        if action == Action::Comment {
            "example"
        } else {
            ""
        },
    );
    let subjects = if action == Action::Choose { 7 } else { 6 };
    Shape {
        action,
        choice: choice.map(str::to_string),
        prototype,
        id_datum: 5,
        operation_subjects: (0..subjects).collect(),
        decided_object: (action != Action::Comment).then_some(subjects),
        absence_expect: 4,
        comment_index: subjects,
    }
}

fn fixture() -> Pattern {
    let head = make(MARKER_ID, Action::Choose, Some("yes"), "").expect[0].clone();
    Pattern {
        version: 1,
        slots: Slots {
            operation_id: "urn:p:id".into(),
            operation_prefix: PREFIX.into(),
            action: "urn:p:action".into(),
            choice: "urn:p:choice".into(),
            comment: "urn:p:comment".into(),
            decided: "urn:p:decided".into(),
            type_predicate: "urn:p:type".into(),
            request: "urn:p:request".into(),
            revision: "urn:p:revision".into(),
            decision_type: "urn:type:Decision".into(),
            comment_type: "urn:type:Comment".into(),
        },
        request: RequestPin {
            head,
            manifest: Expect {
                graph: REQUEST.into(),
                s: format!("{REQUEST_ID}#r-1"),
                p: "urn:p:manifest".into(),
                o: Some(TypedValue::Str(
                    json!({"id":REQUEST_ID,"revision":1,"options":["yes","no"],
                "actions":["choose","later","comment"],"expiresAt":1000})
                    .to_string(),
                )),
            },
            revision_separator: "#r-".into(),
            fields: Fields {
                id: "id".into(),
                revision: "revision".into(),
                options: "options".into(),
                actions: "actions".into(),
                expires_at: "expiresAt".into(),
            },
        },
        shapes: vec![
            shape(Action::Choose, Some("yes")),
            shape(Action::Choose, Some("no")),
            shape(Action::Later, None),
            shape(Action::Comment, None),
        ],
    }
}

#[test]
fn all_choices_and_notes_use_original_signed_bytes() {
    let pattern = fixture();
    pattern.validate().unwrap();
    for (action, choice, note) in [
        (Action::Choose, Some("yes"), "note"),
        (Action::Choose, Some("no"), ""),
        (Action::Later, None, "with note"),
        (Action::Comment, None, "required"),
    ] {
        let actual = make(&"a".repeat(64), action, choice, note);
        let before = actual.clone();
        assert_eq!(
            pattern.matches(&actual, 1).unwrap(),
            format!("{PREFIX}{}", "a".repeat(64))
        );
        assert_eq!(
            actual, before,
            "policy matching never rewrites signed intent"
        );
    }
    assert!(
        pattern
            .matches(
                &make(&"a".repeat(64), Action::Choose, Some("foreign"), ""),
                1
            )
            .is_err()
    );
    assert!(
        pattern
            .matches(
                &make(&"a".repeat(64), Action::Choose, Some("yes"), ""),
                1000
            )
            .is_err()
    );
}

#[test]
fn comments_are_plain_bounded_bytes_with_no_normalization() {
    let pattern = fixture();
    for note in ["a".repeat(4096), "é".repeat(2048), "\u{85}".into()] {
        assert!(
            pattern
                .matches(&make(&"a".repeat(64), Action::Comment, None, &note), 1)
                .is_ok()
        );
    }
    for note in [
        "a".repeat(4097),
        format!("{}a", "é".repeat(2048)),
        "".into(),
        " \n\t\u{feff}".into(),
        "bad\0control".into(),
    ] {
        assert!(
            pattern
                .matches(&make(&"a".repeat(64), Action::Comment, None, &note), 1)
                .is_err()
        );
    }
    let mut typed = make(&"a".repeat(64), Action::Comment, None, "literal");
    typed.datums[6].o = TypedValue::Iri("urn:literal".into());
    assert!(pattern.matches(&typed, 1).is_err());
    assert!(
        serde_json::from_str::<TypedValue>(r#"{"kind":"str","value":"x","xml:lang":"en"}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<TypedValue>(r#"{"kind":"str","value":"\ud800"}"#).is_err());
}

#[test]
fn missing_extra_order_and_inconsistent_links_refuse() {
    let pattern = fixture();
    let good = make(&"a".repeat(64), Action::Choose, Some("yes"), "");
    let mut bad = good.clone();
    bad.datums.pop();
    assert!(pattern.matches(&bad, 1).is_err());
    bad = good.clone();
    bad.datums.push(bad.datums[0].clone());
    assert!(pattern.matches(&bad, 1).is_err());
    bad = good.clone();
    bad.datums.swap(0, 1);
    assert!(pattern.matches(&bad, 1).is_err());
    bad = good.clone();
    bad.datums[7].o = TypedValue::Iri(format!("{PREFIX}{}", "b".repeat(64)));
    assert!(pattern.matches(&bad, 1).is_err());
    bad = good.clone();
    bad.expect[4].s = format!("{PREFIX}{}", "b".repeat(64));
    assert!(pattern.matches(&bad, 1).is_err());
    bad = good;
    bad.datums[3].o = TypedValue::Str(format!("{PREFIX}{}", "a".repeat(64)));
    assert!(pattern.matches(&bad, 1).is_err());
    for id in [
        "A".repeat(64),
        "a".repeat(63),
        "a".repeat(65),
        MARKER_ID.into(),
    ] {
        assert!(
            pattern
                .matches(&make(&id, Action::Choose, Some("yes"), ""), 1)
                .is_err()
        );
    }
}

#[test]
fn manifests_and_owner_alternatives_are_closed() {
    let mut pattern = fixture();
    pattern.shapes.remove(1);
    assert!(pattern.validate().is_err());
    pattern = fixture();
    pattern.shapes[0].choice = Some("not-enumerated".into());
    assert!(pattern.validate().is_err());
    pattern = fixture();
    let Some(TypedValue::Str(raw)) = pattern.request.manifest.o.as_mut() else {
        unreachable!()
    };
    *raw = raw.replacen("\"options\":", "\"options\":[\"foreign\"],\"options\":", 1);
    assert!(
        pattern.validate().is_err(),
        "duplicate manifest keys cannot widen choices"
    );
    pattern = fixture();
    pattern.shapes[0].operation_subjects.pop();
    assert!(pattern.validate().is_err());
}

#[test]
fn pinned_rikuy_builder_vectors_match_without_changing_the_intent() {
    let value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/vectors/attest-gateway-pattern-v1.json"
    ))
    .unwrap();
    assert_eq!(
        value["publisher_git_sha"],
        "3d744bfa7dc2cb356fb701a055ae67adc5f2504c"
    );
    let pattern: Pattern = serde_json::from_value(value["pattern"].clone()).unwrap();
    pattern.validate().unwrap();
    let cases: Vec<Proposal> = serde_json::from_value(value["cases"].clone()).unwrap();
    assert_eq!(cases.len(), 4);
    for proposal in cases {
        let before = proposal.clone();
        assert!(pattern.matches(&proposal, 1).is_ok());
        assert_eq!(proposal, before);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn random_ids_notes_preserve_authority_but_not_full_intent_hash(
        first in 1u8..=255,rest in any::<[u8;31]>(),yes in any::<bool>(),note in "[A-Za-z0-9é中 \\n\\t]{0,64}"
    ) {
        let mut bytes=vec![first];bytes.extend_from_slice(&rest);let id=hex::encode(bytes);
        let actual=make(&id,Action::Choose,Some(if yes {"yes"} else {"no"}),&note);
        let saved=actual.clone();let policy=fixture();
        prop_assert!(policy.matches(&actual,1).is_ok());prop_assert_eq!(&actual,&saved);
        prop_assert_ne!(crate::attest_gateway::proposal_digest(&actual).unwrap(),
            crate::attest_gateway::proposal_digest(&policy.shapes[if yes {0}else{1}].prototype).unwrap());
        let mut changed=actual;changed.datums[0].p="urn:p:foreign".into();
        prop_assert!(policy.matches(&changed,1).is_err());
    }
}

#[test]
fn operation_subject_must_equal_declared_prefix_and_id() {
    let pattern = fixture();
    let mut proposal = make(&"a".repeat(64), Action::Choose, Some("yes"), "");
    let real = format!("{PREFIX}{}", "a".repeat(64));
    let foreign = format!("urn:foreign:{}", "a".repeat(64));
    for datum in &mut proposal.datums {
        if datum.s == real {
            datum.s = foreign.clone();
        }
        if datum.o == TypedValue::Iri(real.clone()) {
            datum.o = TypedValue::Iri(foreign.clone());
        }
    }
    for expected in &mut proposal.expect {
        if expected.s == real {
            expected.s = foreign.clone();
        }
    }
    assert!(pattern.matches(&proposal, 1).is_err());
}

#[test]
fn unrelated_literal_marker_collision_is_never_a_variable_slot() {
    let mut pattern = fixture();
    // The seed datum is fixed profile data, never one of the three variables.
    // A generic all-occurrences masker would collapse this fixed literal into
    // the operation-ID marker, so collision must refuse at owner admission.
    for shape in &mut pattern.shapes {
        shape.prototype.datums[3].o = TypedValue::Str(MARKER_ID.into());
    }
    assert!(pattern.validate().is_err());
    let mut actual = make(&"a".repeat(64), Action::Choose, Some("yes"), "");
    actual.datums[3].o = TypedValue::Str("a".repeat(64));
    assert!(pattern.matches(&actual, 1).is_err());
}
