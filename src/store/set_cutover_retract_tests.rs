//! Episode retraction after a real cutover: the central file holds a frozen
//! copy of the moved graph, and the owner file holds the present facts.
use super::*;
use crate::store::ops::{OrphanPolicy, OwnerEpisodeFacts};
use crate::{tool_retract_episode, tool_retract_episode_with_owners};

const MOVED: &str = GRAPHS[0];
const WHEN: &str = "2026-11-03T00:00:00Z";

/// One fact of `episode` about `subject` in `graph`.
fn claim(s: &mut Store, graph: &str, subject: &str, episode: &str) {
    let g = if graph == crate::schema::ROOT_GRAPH_IRI {
        crate::schema::ROOT_GRAPH
    } else {
        s.graph_create(graph).unwrap()
    };
    let d = Datum {
        entity: s.intern(subject).unwrap(),
        attribute: s.intern("urn:p").unwrap(),
        value: Value::Str("v".into()),
        valid_from: AT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    let source = format!("episode:{episode}");
    s.transact_to_graph(&[d], LATER, None, Some(&source), g)
        .unwrap();
}

/// `both` wrote into ROOT and the graph that then moved, `central` into ROOT
/// and a graph that stayed, and `late` into the owner file after the move.
fn moved() -> Lab {
    let mut lab = Lab::prepared_filled(false, None, &|l, g| match g {
        MOVED => claim(l, g, "urn:both", "both"),
        OTHER => claim(l, g, "urn:central", "central"),
        crate::schema::ROOT_GRAPH_IRI => {
            for episode in ["both", "central", "late"] {
                claim(l, g, &format!("urn:{episode}"), episode);
            }
        }
        _ => claim(l, g, "urn:unrelated", "unrelated"),
    });
    lab.seal();
    assert!(lab.run(true, |_| Ok(())).unwrap().published);
    claim(&mut lab.owner, MOVED, "urn:late", "late");
    lab
}

/// What a server reads from its owners: a count for every moved graph.
fn owner_facts(lab: &Lab, episode: &str) -> OwnerEpisodeFacts {
    let held = lab.owner.episode_fact_counts(episode).unwrap();
    GRAPHS
        .iter()
        .map(|g| ((*g).to_owned(), held.get(*g).copied().unwrap_or(0)))
        .collect()
}

fn refused(result: Result<serde_json::Value>, episode: &str) {
    let error = result.expect_err("a plain success would hide the moved facts");
    let Error::GraphMoved { graph, reason } = &error else {
        panic!("expected a moved-graph refusal, got {error}");
    };
    assert_eq!(graph, MOVED);
    assert!(reason.contains("nothing was retracted"), "{reason}");
    assert!(reason.contains(&format!("{episode:?}")), "{reason}");
    assert!(reason.contains(&format!("<{MOVED}>: 1")), "{reason}");
    assert!(!error.to_string().contains('\n'), "{error}");
}

fn live(s: &Store, episode: &str) -> OwnerEpisodeFacts {
    s.episode_fact_counts(episode).unwrap()
}

#[test]
fn facts_in_a_moved_graph_refuse_the_whole_retraction() {
    let mut lab = moved();
    let before = lab.legacy.latest_tx_id().unwrap();
    // The fence in the file is enough; no server has to list the graphs.
    for told in [false, true] {
        if told {
            lab.legacy
                .set_moved_graphs(GRAPHS.map(String::from).to_vec());
        }
        for (episode, owners) in [
            ("both", OwnerEpisodeFacts::new()),
            ("both", owner_facts(&lab, "both")),
            ("late", owner_facts(&lab, "late")),
        ] {
            let out = tool_retract_episode_with_owners(
                &mut lab.legacy,
                &json!({"episode": episode}),
                |_| Ok(owners),
            );
            refused(out, episode);
        }
        let input = json!({"episode": "both"});
        refused(tool_retract_episode(&mut lab.legacy, &input), "both");
    }
    assert_eq!(lab.legacy.latest_tx_id().unwrap(), before);
    assert_eq!(live(&lab.legacy, "both").len(), 2);
    assert_eq!(live(&lab.legacy, "late").len(), 1);
}

#[test]
fn an_unread_owner_is_named_and_the_answer_is_not_complete() {
    let mut lab = moved();
    // Only the owner file knows about `late`, and nobody asked it.
    let input = json!({"episode": "late", "timestamp": WHEN});
    let out = tool_retract_episode(&mut lab.legacy, &input).unwrap();
    assert_eq!(out["retracted"], 1, "{out}");
    assert_eq!(out["complete"], false, "{out}");
    assert_eq!(out["moved_graphs"], json!(GRAPHS), "{out}");
    // A repeat finds nothing here and still does not claim to be complete.
    let again = tool_retract_episode(&mut lab.legacy, &input).unwrap();
    assert_eq!(again["retracted"], 0, "{again}");
    assert_eq!(again["moved_graphs"], json!(GRAPHS), "{again}");
    // An owner read that covers some graphs leaves the others named.
    let partly = tool_retract_episode_with_owners(&mut lab.legacy, &input, |_| {
        Ok([(MOVED.to_owned(), 0)].into())
    })
    .unwrap();
    assert_eq!(partly["moved_graphs"], json!(GRAPHS[1..]), "{partly}");
    // The short form has no field for the names.
    assert!(matches!(
        lab.legacy.retract_episode("central", WHEN, None),
        Err(Error::GraphMoved { .. })
    ));
    assert_eq!(live(&lab.legacy, "central").len(), 2);
}

#[test]
fn a_failed_owner_read_writes_nothing() {
    let mut lab = moved();
    let before = lab.legacy.latest_tx_id().unwrap();
    let out =
        tool_retract_episode_with_owners(&mut lab.legacy, &json!({"episode": "central"}), |_| {
            Err(Error::WriteAdmissionTimeout { waited_ms: 1 })
        });
    assert!(matches!(out, Err(Error::WriteAdmissionTimeout { .. })));
    assert_eq!(lab.legacy.latest_tx_id().unwrap(), before);
}

#[test]
fn an_episode_the_owners_no_longer_hold_is_retracted_and_complete() {
    let mut lab = moved();
    let frozen = current_digest(&lab.legacy, MOVED).unwrap();
    lab.owner
        .retract_episode_with_policy("both", WHEN, None, OrphanPolicy::default())
        .unwrap();
    for episode in ["both", "central"] {
        let owners = owner_facts(&lab, episode);
        let input = json!({"episode": episode, "timestamp": WHEN});
        let out =
            tool_retract_episode_with_owners(&mut lab.legacy, &input, |_| Ok(owners)).unwrap();
        let graphs: Vec<_> = out["graphs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["graph"].as_str().unwrap().to_owned())
            .collect();
        let mut expected = vec![crate::schema::ROOT_GRAPH_IRI.to_owned()];
        if episode == "central" {
            expected.push(OTHER.into());
        }
        assert_eq!(graphs, expected, "{out}");
        assert_eq!(out["retracted"], expected.len(), "{out}");
        assert!(out.get("complete").is_none(), "{out}");
        assert!(out.get("moved_graphs").is_none(), "{out}");
    }
    assert!(live(&lab.legacy, "central").is_empty());
    // The frozen copy is history: neither changed nor counted.
    assert_eq!(current_digest(&lab.legacy, MOVED).unwrap(), frozen);
}
