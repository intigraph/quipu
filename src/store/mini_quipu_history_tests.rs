//! A mini holds the active state at its cut: current reads match home at the
//! cut, history reads route home or refuse typed, and merge-back still plans
//! against the cut.
use super::super::super::merge::{MergeBack, MergeMode, MergeRequest, merge_on_legacy};
use super::super::super::tests::{FROM, Home, LEG, home};
use super::super::super::{MemberRole, MiniForkMember};
use super::super::{MaterializeSpec, MiniQuipu, StoreCursor, materialize_on_legacy};
use super::*;
use crate::store::Datum;
use crate::types::{Op, Value};

const T1: &str = "2026-01-10T00:00:00Z";
const T2: &str = "2026-01-20T00:00:00Z";
const LOCAL: &str = "2026-02-01T00:00:00Z";
const TD: &str = "2026-03-01T00:00:00Z";

fn datum(store: &Store, entity: &str, value: &str, at: &str, op: Op) -> Datum {
    Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern("urn:value").unwrap(),
        value: Value::Str(value.into()),
        valid_from: at.into(),
        valid_to: None,
        op,
    }
}

fn write(home: &mut Home, ds: &[(&str, &str, &str, Op)]) {
    let g = home.legacy.committed_graph_id(LEG).unwrap().unwrap();
    let ds: Vec<Datum> = ds
        .iter()
        .map(|(e, v, at, op)| datum(&home.legacy, e, v, at, *op))
        .collect();
    home.legacy
        .ownership_operation(|s| s.transact_graph_batches_tx(&[(g, ds)], T2, None, None))
        .unwrap();
}

/// A home whose member carries history before the cut: `urn:item` moved
/// from "draft" to "final", and `urn:gone` was asserted then retracted.
fn forked(dir: &std::path::Path) -> (Home, MiniQuipu) {
    let mut home = home();
    write(
        &mut home,
        &[
            ("urn:item", "draft", T1, Op::Assert),
            ("urn:gone", "brief", T1, Op::Assert),
        ],
    );
    write(
        &mut home,
        &[
            ("urn:item", "draft", T2, Op::Retract),
            ("urn:item", "final", T2, Op::Assert),
            ("urn:gone", "brief", T2, Op::Retract),
        ],
    );
    let spec = MaterializeSpec {
        base_row_budget: 10_000,
        name: "agent-a".into(),
        members: vec![
            MiniForkMember {
                iri: LEG.into(),
                role: MemberRole::Writable,
            },
            MiniForkMember {
                iri: ROOT_GRAPH_IRI.into(),
                role: MemberRole::Reference,
            },
        ],
        created_at: FROM.into(),
    };
    let path = dir.join("mini.db");
    let mini = materialize_on_legacy(&home.catalog, &mut home.legacy, &spec, &path).unwrap();
    (home, mini)
}

fn current() -> AsOf {
    AsOf {
        tx: None,
        valid_at: None,
    }
}

fn valid_at(at: &str) -> AsOf {
    AsOf {
        tx: None,
        valid_at: Some(at.into()),
    }
}

fn refusal(error: &crate::Error) -> Option<Refusal> {
    error.mini_quipu_refusal()
}

#[test]
fn an_active_only_fork_answers_current_state_like_home_at_the_cut() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (home, mini) = forked(dir.path());
    let cut = AsOf {
        tx: Some(mini.home_route().cut),
        valid_at: None,
    };
    let local = match mini.member_rows_as_of(LEG, &current(), None).unwrap() {
        Answered::Local(rows) => rows,
        other @ Answered::Home(_) => panic!("current state must be answered locally: {other:?}"),
    };
    assert_eq!(local, rows(&home.legacy, LEG, &cut).unwrap());
    assert!(
        local.iter().any(|r| r.triple.contains("\"final\"")),
        "{local:?}"
    );
    // Only active rows were copied: no retracted history is on the file.
    let g = mini.store().committed_graph_id(LEG).unwrap().unwrap();
    let copied: i64 = mini
        .store()
        .conn
        .query_row("SELECT count(*) FROM facts WHERE g = ?1", [g], |r| r.get(0))
        .unwrap();
    assert_eq!(copied, i64::try_from(local.len()).unwrap());
    let home_g = home.legacy.committed_graph_id(LEG).unwrap().unwrap();
    let history: i64 = home
        .legacy
        .conn
        .query_row("SELECT count(*) FROM facts WHERE g = ?1", [home_g], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(history > copied, "home {history} vs mini {copied}");
}

#[test]
fn history_reads_refuse_typed_without_a_home() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (home, mini) = forked(dir.path());
    let err = mini
        .member_rows_as_of(LEG, &valid_at(T1), None)
        .unwrap_err();
    assert_eq!(refusal(&err), Some(Refusal::HistoryAtHome));
    let text = err.to_string();
    assert!(text.contains("history-at-home"), "{text}");
    assert!(
        text.contains(&home.legacy_id),
        "names the home route: {text}"
    );
    // A local position before the cut is history too, through every path.
    let before = StoreCursor {
        tx: mini.cut_position().unwrap() - 1,
        ..mini.head().unwrap()
    };
    let err = mini.at(&before).err().unwrap();
    assert_eq!(refusal(&err), Some(Refusal::HistoryAtHome));
    let err = mini
        .member_rows_as_of(LEG, &before_cut(&mini), Some(&home.legacy))
        .unwrap_err();
    assert_eq!(refusal(&err), Some(Refusal::HistoryAtHome));
    // The cut itself and the head are the mini's own positions.
    let at_cut = StoreCursor {
        tx: mini.cut_position().unwrap(),
        ..mini.head().unwrap()
    };
    assert!(mini.at(&at_cut).is_ok());
    assert!(mini.at(&mini.head().unwrap()).is_ok());
}

fn before_cut(mini: &MiniQuipu) -> AsOf {
    AsOf {
        tx: Some(mini.cut_position().unwrap() - 1),
        valid_at: None,
    }
}

#[test]
fn a_history_read_routes_home_and_is_never_partial() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut home, mini) = forked(dir.path());
    let cut = mini.home_route().cut;
    // A home write after the cut never leaks into a routed answer.
    write(&mut home, &[("urn:item", "later", T1, Op::Assert)]);
    let routed = match mini
        .member_rows_as_of(LEG, &valid_at(T1), Some(&home.legacy))
        .unwrap()
    {
        Answered::Home(rows) => rows,
        other @ Answered::Local(_) => panic!("history must be answered at home: {other:?}"),
    };
    let expected = rows(
        &home.legacy,
        LEG,
        &AsOf {
            tx: Some(cut),
            valid_at: Some(T1.into()),
        },
    )
    .unwrap();
    assert_eq!(routed, expected);
    // The answer holds the history the mini does not: both closed values.
    for value in ["\"draft\"", "\"brief\""] {
        assert!(
            routed.iter().any(|r| r.triple.contains(value)),
            "{routed:?}"
        );
    }
    assert!(!routed.iter().any(|r| r.triple.contains("\"later\"")));
    // A home of another lineage is not this mini's home.
    let other = Store::open_in_memory().unwrap();
    let err = mini
        .member_rows_as_of(LEG, &valid_at(T1), Some(&other))
        .unwrap_err();
    assert_eq!(refusal(&err), Some(Refusal::WrongOwner));
    // A graph outside the declaration refuses before any read.
    let err = mini
        .member_rows_as_of("urn:not-a-member", &current(), Some(&home.legacy))
        .unwrap_err();
    assert_eq!(refusal(&err), Some(Refusal::MembershipMismatch));
}

#[test]
fn an_active_only_fork_merges_back_against_the_cut() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut home, mut mini) = forked(dir.path());
    let d = vec![datum(mini.store(), "urn:note", "local", LOCAL, Op::Assert)];
    mini.transact(LEG, &d, LOCAL, None).unwrap();
    // The mini's own edits after the cut are local positions it answers.
    assert!(matches!(
        mini.member_rows_as_of(LEG, &current(), None).unwrap(),
        Answered::Local(rows) if rows.iter().any(|r| r.triple.contains("\"local\""))
    ));
    let path = dir.path().join("mini.db");
    let request = MergeRequest {
        name: "agent-a",
        mode: MergeMode::Atomic,
        decided: None,
        timestamp: TD,
        actor: Some("applier"),
    };
    let merged = merge_on_legacy(&home.catalog, &mut home.legacy, &path, &request).unwrap();
    assert!(matches!(merged, MergeBack::Merged(_)), "{merged:?}");
    let now = rows(&home.legacy, LEG, &current()).unwrap();
    assert!(
        now.iter().any(|r| r.triple.contains("\"local\"")),
        "{now:?}"
    );
    assert!(
        now.iter().any(|r| r.triple.contains("\"final\"")),
        "{now:?}"
    );
    // The history the mini never held is untouched at home.
    assert!(
        !now.iter().any(|r| r.triple.contains("\"draft\"")),
        "{now:?}"
    );
}
