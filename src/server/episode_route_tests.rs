use super::*;
use crate::tools::episode_handler::{episode_owner, routed_episode};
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
