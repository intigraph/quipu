use super::*;
use crate::tools::episode_handler::{episode_owner, retract_with_owners, routed_episode};
use serde_json::{Value, json};

fn input() -> Value {
    json!({"graph": PROV, "name":"routed", "nodes":[{"name":"widget", "type":"Document"}]})
}

fn send(f: &Fx, input: &Value) -> quipu::Result<Value> {
    let owner = episode_owner(Some(&f.router), input)?.expect("member must route");
    routed_episode(owner, &f.legacy, input)
}

#[test]
fn episode_member_persists_once_with_local_provenance() {
    let f = fx();
    let legacy = head(&f.root, "legacy.db");
    let other = head(&f.root, "other.db");
    assert_eq!(send(&f, &input()).unwrap()["outcome"], "created");
    let committed = head(&f.root, "tracker.db");
    assert!(holds(
        &f.root,
        "tracker.db",
        PROV,
        "https://example.org/episode_routed",
        "http://www.w3.org/ns/prov#generatedAtTime"
    ));
    assert_eq!(send(&f, &input()).unwrap()["outcome"], "unchanged");
    assert_eq!(head(&f.root, "tracker.db"), committed);
    assert_eq!(head(&f.root, "legacy.db"), legacy);
    assert_eq!(head(&f.root, "other.db"), other);
}

#[test]
fn episode_disabled_root_and_unowned_keep_legacy_dispatch() {
    let f = fx();
    assert!(episode_owner(None, &input()).unwrap().is_none());
    for body in [json!({}), json!({"graph": LEG}), json!({"graph":null})] {
        assert!(episode_owner(Some(&f.router), &body).unwrap().is_none());
    }
    let owner = f.router.owner(Q).unwrap();
    assert!(routed_episode(owner, &f.legacy, &input()).is_err());
}

#[test]
fn episode_shape_drift_and_matched_shacl_violation_both_refuse() {
    let f = fx();
    let shape = r"@prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix ex: <https://example.org/> .
        ex:Required a sh:NodeShape ; sh:targetClass ex:Document ;
        sh:property [ sh:path ex:required ; sh:minCount 1 ] .";
    f.legacy
        .lock()
        .load_shapes("required", shape, "2026-01-01")
        .unwrap();
    let before = head(&f.root, "tracker.db");
    let legacy = head(&f.root, "legacy.db");
    let err = send(&f, &input()).unwrap_err();
    assert!(err.to_string().contains("shapes differ"), "{err}");
    assert_eq!(head(&f.root, "tracker.db"), before);
    f.router
        .owner(P)
        .unwrap()
        .load_shapes("required", shape, "2026-01-02")
        .unwrap();
    let before = head(&f.root, "tracker.db");
    let err = send(&f, &input()).unwrap_err();
    assert!(
        matches!(err, quipu::Error::ValidationFailed { .. }),
        "{err}"
    );
    let owner = Store::open_read_only(f.root.join("tracker.db").to_str().unwrap()).unwrap();
    assert_eq!(owner.refusals_by_gate().unwrap(), vec![("shacl".into(), 1)]);
    assert!(f.legacy.lock().refusals_by_gate().unwrap().is_empty());
    assert_eq!(head(&f.root, "tracker.db"), before);
    assert_eq!(head(&f.root, "legacy.db"), legacy);
}

#[test]
fn episode_ungranted_scope_cannot_write() {
    let f = fx();
    let before = head(&f.root, "tracker.db");
    let mut identity = who("ungranted").unwrap();
    identity.auth_class = "scoped_named_bearer".into();
    assert!(with_identity(Some(identity), || send(&f, &input())).is_err());
    assert_eq!(head(&f.root, "tracker.db"), before);
}

#[test]
fn episode_deferred_vectors_stay_in_owner() {
    struct Fixed;
    impl quipu::EmbeddingProvider for Fixed {
        fn embed_text(&self, _: &str) -> quipu::Result<Vec<f32>> {
            Ok(vec![1., 0., 0.])
        }

        fn dimension(&self) -> usize {
            3
        }
    }
    let f = fx();
    {
        let mut root = f.legacy.lock();
        root.set_embedding_provider(Arc::new(Fixed));
        root.embedding_config_mut().auto_embed = true;
    }
    let vectors = |file: &str| -> i64 {
        rusqlite::Connection::open_with_flags(
            f.root.join(file),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap()
        .query_row("SELECT count(*) FROM vectors", [], |r| r.get(0))
        .unwrap()
    };
    send(&f, &input()).unwrap();
    assert!(vectors("tracker.db") > 0);
    assert_eq!(vectors("legacy.db"), 0);
    assert_eq!(send(&f, &input()).unwrap()["outcome"], "unchanged");
}

fn retract(f: &Fx, episode: &str) -> quipu::Result<Value> {
    retract_with_owners(
        &f.router,
        &mut f.legacy.lock(),
        &json!({"episode": episode}),
    )
}

/// An episode with facts in ROOT only.
fn central(f: &Fx) {
    let body = json!({"name":"central", "nodes":[{"name":"gadget", "type":"Document"}]});
    let mut store = f.legacy.lock();
    store.set_base_ns("https://example.org/");
    quipu::tool_episode(&mut store, &body).unwrap();
}

/// One episode in the central file (ROOT and a graph that stayed) and in two
/// moved graphs.
fn spread(f: &Fx) {
    f.legacy.lock().set_base_ns("https://example.org/");
    for graph in [None, Some(LEG)] {
        let mut body = input();
        body["graph"] = json!(graph);
        body["nodes"][0]["name"] = json!("gadget");
        quipu::tool_episode(&mut f.legacy.lock(), &body).unwrap();
    }
    for graph in [PROV, P] {
        let mut body = input();
        body["graph"] = json!(graph);
        send(f, &body).unwrap();
    }
}

#[test]
fn retracting_an_episode_with_facts_in_a_moved_graph_refuses_and_changes_nothing() {
    let f = fx();
    spread(&f);
    let files = ["legacy.db", "tracker.db", "other.db"];
    let before = files.map(|file| head(&f.root, file));
    let error = retract(&f, "routed").unwrap_err();
    let quipu::Error::GraphMoved { graph, reason } = &error else {
        panic!("expected a moved-graph refusal, got {error}");
    };
    assert_eq!(graph, P);
    for named in [P, PROV] {
        assert!(reason.contains(&format!("<{named}>: ")), "{reason}");
    }
    for clean in [EPH, Q, LEG] {
        assert!(!reason.contains(&format!("<{clean}>")), "{reason}");
    }
    assert_eq!(files.map(|file| head(&f.root, file)), before);

    // The way out the refusal names: delete in the owner file, then repeat.
    for graph in [P, PROV] {
        let delete = format!(
            "DELETE {{ GRAPH <{graph}> {{ ?s ?p ?o }} }} WHERE {{ GRAPH <{graph}> {{ ?s ?p ?o }} }}"
        );
        assert!(retract(&f, "routed").is_err());
        report(run(Some(&f.router), &f.legacy, &delete));
    }
    let owner = head(&f.root, "tracker.db");
    let out = retract(&f, "routed").unwrap();
    assert_eq!(out["graphs"].as_array().unwrap().len(), 2, "{out}");
    assert!(out["retracted"].as_u64().unwrap() > 0, "{out}");
    assert!(out.get("complete").is_none(), "{out}");
    assert!(out.get("moved_graphs").is_none(), "{out}");
    assert!(
        f.legacy
            .lock()
            .episode_fact_counts("routed")
            .unwrap()
            .is_empty()
    );
    assert_eq!(head(&f.root, "tracker.db"), owner);
    assert_eq!(retract(&f, "routed").unwrap()["retracted"], 0);
}

#[test]
fn retracting_a_central_episode_is_unchanged_by_the_router() {
    let (routed, plain) = (fx(), fx());
    for f in [&routed, &plain] {
        send(f, &input()).unwrap();
        central(f);
    }
    let owner = head(&routed.root, "tracker.db");
    let out = retract(&routed, "central").unwrap();
    assert!(out["retracted"].as_u64().unwrap() > 0, "{out}");
    // Without the owners' word the same retraction names what it did not read.
    let body = json!({"episode":"central"});
    let mut alone = quipu::tool_retract_episode(&mut plain.legacy.lock(), &body).unwrap();
    let fields = alone.as_object_mut().unwrap();
    assert_eq!(fields.remove("complete"), Some(json!(false)));
    assert_eq!(
        fields.remove("moved_graphs"),
        Some(json!([P, EPH, PROV, Q]))
    );
    assert_eq!(out["retracted"], alone["retracted"]);
    assert_eq!(
        out.as_object().unwrap().keys().collect::<Vec<_>>(),
        alone.as_object().unwrap().keys().collect::<Vec<_>>()
    );
    assert_eq!(head(&routed.root, "tracker.db"), owner);
}

#[test]
fn a_busy_owner_stops_the_retraction_before_it_writes() {
    let f = fx();
    central(&f);
    let before = head(&f.root, "legacy.db");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let out = f
        .router
        .owner(P)
        .unwrap()
        .read_members(&[P.to_owned()].into(), deadline, |_| {
            Ok(retract(&f, "central"))
        })
        .unwrap();
    assert!(
        matches!(out, Err(quipu::Error::WriteAdmissionTimeout { .. })),
        "{out:?}"
    );
    assert_eq!(head(&f.root, "legacy.db"), before);
    assert!(retract(&f, "central").unwrap()["retracted"].as_u64() > Some(0));
}

#[test]
fn a_scoped_writer_learns_nothing_about_moved_graphs_from_a_retraction() {
    let f = fx();
    spread(&f);
    let mut identity = who("ungranted").unwrap();
    identity.auth_class = "scoped_named_bearer".into();
    let error = with_identity(Some(identity), || {
        crate::update::writer_targets::tool(
            &mut f.legacy.lock(),
            "/episode/retract",
            &json!({"episode":"routed"}),
            |store, body| retract_with_owners(&f.router, store, body),
        )
    })
    .unwrap_err();
    assert!(matches!(error, quipu::Error::PolicyDenied(_)), "{error}");
    assert!(!error.to_string().contains(P), "{error}");
}
