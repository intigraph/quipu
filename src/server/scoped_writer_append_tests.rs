//! `comment_append`: a scoped writer may append allowed predicates on
//! work-item subjects of its granted graph, and nothing else. Real HTTP
//! adapter, synthetic credentials and a disposable store.
use std::{collections::BTreeSet, sync::Arc};

use axum::{Router, middleware, response::IntoResponse, routing::post};
use quipu::{
    Store,
    http_auth::{AccessDecision, BearerPolicy},
    writer_scope::{AppendScope, WriteGrant, WriteOperation},
};
use serde_json::json;

use super::{registry, request};

const ITEMS: &str = "urn:g:items";
const OTHER: &str = "urn:g:other";
const ITEM: &str = "https://seeds.example/item/";
const COMMENT: &str = "https://seeds.example/ontology/comment";
const LABEL: &str = "https://seeds.example/ontology/label";
const STATUS: &str = "https://seeds.example/ontology/status";

fn append_grant(store: &Store, graph: &str, revision: u64, revoked: bool) -> WriteGrant {
    WriteGrant {
        version: 1,
        id: "alice-append".into(),
        principal: "urn:writer:alice".into(),
        credential_id: "alice".into(),
        instance: store.writer_graph_instance(graph).unwrap(),
        operations: BTreeSet::from([WriteOperation::CommentAppend]),
        valid_from: 0,
        valid_until: quipu::time::epoch_secs() + 3600,
        revision,
        revoked,
        mint_scope: None,
        append_scope: Some(AppendScope {
            subject_prefix: ITEM.into(),
            predicates: BTreeSet::from([COMMENT.into(), LABEL.into()]),
        }),
    }
}

#[test]
fn comment_append_grants_must_carry_exactly_their_scope() {
    let store = Store::open_in_memory().unwrap();
    store.graph_create(ITEMS).unwrap();
    let mut grants = Vec::new();
    let mut unscoped = append_grant(&store, ITEMS, 1, false);
    unscoped.append_scope = None;
    grants.push(unscoped);
    let mut widened = append_grant(&store, ITEMS, 1, false);
    widened.operations.insert(WriteOperation::Knot);
    grants.push(widened);
    let mut stray = append_grant(&store, ITEMS, 1, false);
    stray.operations = BTreeSet::from([WriteOperation::Knot]);
    grants.push(stray);
    let mut empty = append_grant(&store, ITEMS, 1, false);
    empty.append_scope.as_mut().unwrap().predicates.clear();
    grants.push(empty);
    let mut wildcard = append_grant(&store, ITEMS, 1, false);
    wildcard.append_scope.as_mut().unwrap().predicates = BTreeSet::from(["*".into()]);
    grants.push(wildcard);
    let mut relative = append_grant(&store, ITEMS, 1, false);
    relative.append_scope.as_mut().unwrap().subject_prefix = "item/".into();
    grants.push(relative);
    for grant in grants {
        assert!(store.writer_grant_apply(&grant).is_err(), "{grant:?}");
    }
    store
        .writer_grant_apply(&append_grant(&store, ITEMS, 1, false))
        .unwrap();
}

#[tokio::test]
async fn comment_append_admits_comment_and_label_and_refuses_everything_else() {
    let mut store = Store::open_in_memory().unwrap();
    store.set_base_ns("https://example.org/ontology/");
    for graph in [ITEMS, OTHER] {
        store.graph_create(graph).unwrap();
    }
    store
        .writer_grant_apply(&append_grant(&store, ITEMS, 1, false))
        .unwrap();
    let shared = Arc::new(crate::StoreHandle::writer_only(store));
    let policy = BearerPolicy::new(Some("fixture-operator".into()), None, None, 0)
        .unwrap()
        .with_scoped_writers(registry())
        .unwrap();
    let router = Router::new()
        .route("/update", post(crate::update::update_post))
        .route("/knot", post(crate::publication::knot))
        .with_state(shared.clone())
        .layer(middleware::from_fn(
            move |req: axum::extract::Request, next| {
                let policy = policy.clone();
                async move {
                    let (header, authorization) =
                        super::super::authorize_request(&req, &policy, false);
                    if authorization.decision != AccessDecision::Allow {
                        return (axum::http::StatusCode::UNAUTHORIZED, "invalid credential")
                            .into_response();
                    }
                    super::super::run_authorized(
                        req,
                        next,
                        &policy,
                        authorization,
                        header.as_deref(),
                    )
                    .await
                }
            },
        ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let serving = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    tokio::task::spawn_blocking(move || {
        let mime = "application/json";
        let knot = |graph: &str, turtle: String| {
            json!({"graph": graph, "turtle": turtle, "snapshot": "brief"}).to_string()
        };
        // An operator-seeded open item with ordinary fields.
        let seed =
            format!("INSERT DATA {{ GRAPH <{ITEMS}> {{ <{ITEM}a1> <{STATUS}> \"open\" }} }}");
        let seeded = ureq::post(&format!("http://{address}/update"))
            .set("authorization", "Bearer fixture-operator")
            .set("content-type", "application/sparql-update")
            .send_string(&seed)
            .unwrap();
        assert_eq!(seeded.status(), 200);

        // One comment plus one label on the open item is admitted.
        let body = knot(
            ITEMS,
            format!("<{ITEM}a1> <{COMMENT}> \"chosen: option b\" ; <{LABEL}> \"brief:chosen\" ."),
        );
        let (status, report) = request(&address, "alice", "/knot", &body, mime);
        assert_eq!(status, 200, "{report}");
        let tx = shared.lock().latest_tx_id().unwrap();
        let evidence = shared.lock().transaction_auth(tx).unwrap().unwrap();
        assert_eq!(evidence.principal, "urn:writer:alice");
        assert_eq!(evidence.auth_class, "scoped_named_bearer");

        let before = shared.lock().latest_tx_id().unwrap();
        let refused = [
            // Field edits: predicates outside the allow-list.
            knot(ITEMS, format!("<{ITEM}a1> <{STATUS}> \"closed\" .")),
            knot(
                ITEMS,
                format!("<{ITEM}a1> <https://seeds.example/ontology/title> \"x\" ."),
            ),
            knot(
                ITEMS,
                format!("<{ITEM}a1> <https://seeds.example/ontology/version> 2 ."),
            ),
            // An allowed triple smuggling a field edit refuses the whole write.
            knot(
                ITEMS,
                format!("<{ITEM}a1> <{COMMENT}> \"ok\" ; <{STATUS}> \"closed\" ."),
            ),
            // A subject outside the work-item prefix.
            knot(ITEMS, format!("<urn:elsewhere:a1> <{COMMENT}> \"x\" .")),
            // Another graph.
            knot(OTHER, format!("<{ITEM}a1> <{COMMENT}> \"x\" .")),
            // A delete: replacing the admitted snapshot without its label
            // would retract that label.
            json!({"graph": ITEMS,
                   "turtle": format!("<{ITEM}a1> <{COMMENT}> \"chosen: option b\" ."),
                   "snapshot": "brief", "replace_snapshot": true})
            .to_string(),
        ];
        for body in refused {
            let (status, out) = request(&address, "alice", "/knot", &body, mime);
            assert_eq!(status, 403, "{body}: {out}");
            assert_eq!(shared.lock().latest_tx_id().unwrap(), before, "{body}");
        }
        // The append grant is not an update grant: no SPARQL delete or edit.
        for update in [
            format!(
                "DELETE DATA {{ GRAPH <{ITEMS}> {{ <{ITEM}a1> <{LABEL}> \"brief:chosen\" }} }}"
            ),
            format!("INSERT DATA {{ GRAPH <{ITEMS}> {{ <{ITEM}a1> <{COMMENT}> \"x\" }} }}"),
        ] {
            let (status, out) = request(
                &address,
                "alice",
                "/update",
                &update,
                "application/sparql-update",
            );
            assert_eq!(status, 403, "{update}: {out}");
            assert_eq!(shared.lock().latest_tx_id().unwrap(), before);
        }
        // Withdrawal by a higher revoked revision refuses the next append.
        let revoke = append_grant(&shared.lock(), ITEMS, 2, true);
        shared.lock().writer_grant_apply(&revoke).unwrap();
        let body = knot(ITEMS, format!("<{ITEM}a1> <{COMMENT}> \"again\" ."));
        let (status, out) = request(&address, "alice", "/knot", &body, mime);
        assert_eq!(status, 403, "{out}");
        assert_eq!(shared.lock().latest_tx_id().unwrap(), before);
    })
    .await
    .unwrap();
    serving.abort();
}
