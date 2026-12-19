//! Count transaction-visible rows, retaining the separate valid-time refusal.
use super::*;
use crate::{
    store::Datum,
    types::{Op, Value},
};

const TIME: &str = "2026-01-01T00:00:00Z";

#[test]
fn budget_counts_visible_rows_at_cut_instead_of_retracted_history() {
    let mut store = Store::open_in_memory().unwrap();
    let row = Datum {
        entity: store.intern("urn:item").unwrap(),
        attribute: store.intern("urn:value").unwrap(),
        value: Value::Str("old".into()),
        valid_from: TIME.into(),
        valid_to: None,
        op: Op::Assert,
    };
    let first = store
        .transact(std::slice::from_ref(&row), TIME, None, None)
        .unwrap();
    let mut retract = row.clone();
    retract.op = Op::Retract;
    let mut new = row;
    new.value = Value::Str("new".into());
    let cut = store
        .transact(&[retract, new], "2026-02-01T00:00:00Z", None, None)
        .unwrap();
    assert!(cut > first);
    let historical: i64 = store
        .conn
        .query_row("SELECT count(*) FROM facts WHERE op=1 AND g=0", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(historical, 2);
    assert_eq!(store.fact_count_as_of(0, cut).unwrap(), 1);
    for tx in [first, cut] {
        assert!(member_journal_with_budget(&store, tx, ROOT_GRAPH_IRI, 0).is_err());
        assert_eq!(
            member_journal_with_budget(&store, tx, ROOT_GRAPH_IRI, 1)
                .unwrap()
                .rows()
                .len(),
            1
        );
        assert_eq!(
            member_journal_with_budget(&store, tx, ROOT_GRAPH_IRI, 2)
                .unwrap()
                .rows()
                .len(),
            1
        );
    }
}

#[test]
fn legacy_registry_entry_defaults_to_original_budget() {
    let mut home = super::super::tests::home();
    let seed = Store::open_in_memory().unwrap();
    let request = super::super::MiniForkRequest {
        name: "legacy-budget".into(),
        store_id: seed.store_id().unwrap(),
        log_epoch: seed.log_epoch().unwrap(),
        created_at: TIME.into(),
        members: vec![super::super::MiniForkMember {
            iri: super::super::tests::LEG.into(),
            role: super::super::MemberRole::Writable,
        }],
        base_row_budget: DEFAULT_BASE_ROW_BUDGET,
    };
    let entry = super::super::record_on_legacy(&home.catalog, &mut home.legacy, &request).unwrap();
    let mut json = serde_json::to_value(&entry).unwrap();
    json.as_object_mut().unwrap().remove("base_row_budget");
    let decoded: super::super::MiniForkEntry = serde_json::from_value(json).unwrap();
    assert_eq!(decoded, entry);
}

#[test]
fn rendered_journal_matches_the_validated_statement_form() {
    let mut store = Store::open_in_memory().unwrap();
    let item = store.intern("urn:item").unwrap();
    let other = store.intern("urn:other").unwrap();
    let values = [
        Value::Ref(other),
        Value::Str("line\nwith \"quotes\" and \\ slash".into()),
        Value::Int(-7),
        Value::Float(2.5),
        Value::Bool(true),
        Value::Lang {
            lexical: "bonjour".into(),
            lang: "fr".into(),
        },
        Value::Typed {
            lexical: "2026-01-01".into(),
            datatype: "http://www.w3.org/2001/XMLSchema#date".into(),
        },
    ];
    let rows: Vec<Datum> = values
        .iter()
        .enumerate()
        .map(|(i, value)| Datum {
            entity: item,
            attribute: store.intern(&format!("urn:p{i}")).unwrap(),
            value: value.clone(),
            valid_from: TIME.into(),
            valid_to: None,
            op: Op::Assert,
        })
        .collect();
    let cut = store.transact(&rows, TIME, None, None).unwrap();
    let journal = member_journal(&store, cut, ROOT_GRAPH_IRI).unwrap();
    let expected = store
        .graph_facts_as_of(0, cut)
        .unwrap()
        .iter()
        .map(|fact| BaseRow {
            triple: crate::changeset_store::fact_statement(&store, fact, None)
                .unwrap()
                .triple,
            valid_from: fact.valid_from.clone(),
            valid_to: None,
        })
        .collect::<Vec<_>>();
    let validated = BaseJournal::new(
        journal.store_id().into(),
        journal.log_epoch().into(),
        cut,
        "ROOT".into(),
        shapes_hash(&store, cut).unwrap(),
        expected,
    )
    .unwrap();
    assert_eq!(journal.rows().len(), values.len());
    assert_eq!(journal.rows(), validated.rows());
}
