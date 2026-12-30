//! Two graphs, one caller authorized for one: its subscriptions never carry
//! the other graph, on either feed or transport, and a revoked grant ends an
//! open subscription before its next frame. Real owner policy and credential
//! registry files, as the replication stream's grant check reads them.
use std::sync::Arc;
use std::time::Duration;

use quipu::read_authorization::{OwnerReadPolicy, ReadGrant, ReadOperation, profile};
use quipu::store::{Datum, Store};
use quipu::types::{Op, Value};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use super::super::{Cursor, FeedFrame, Params};
use super::{DENIED, REVOKED, UNSCOPED};
use crate::auth::replication_access::Scope;
use crate::{SharedStore, StoreHandle};

const T: &str = "2026-10-25T00:00:00Z";
pub(crate) const GRANTED: &str = "urn:graph:granted";
pub(crate) const WITHHELD: &str = "urn:graph:withheld";
const OWNER: &str = "urn:owner";

pub(crate) fn write(shared: &SharedStore, graph: &str, entity: &str) -> i64 {
    let mut store = shared.lock();
    let datum = Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern("urn:p:title").unwrap(),
        value: Value::Str(format!("title of {entity}")),
        valid_from: T.into(),
        valid_to: None,
        op: Op::Assert,
    };
    let g = match store.registered_graph_id(graph).unwrap() {
        Some(g) => g,
        None => store.graph_create(graph).unwrap(),
    };
    store.transact_to_graph(&[datum], T, None, None, g).unwrap()
}

/// An owner policy granting `urn:follower` replication of [`GRANTED`] only,
/// and a registry holding its credential `first`.
pub(crate) struct Fixture {
    _dir: tempfile::TempDir,
    authority: OwnerReadPolicy,
    grant: ReadGrant,
    pub(crate) profile: profile::ScopedReplicationConfig,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let policy = dir.path().join("policy.db");
        let registry = dir.path().join("registry.json");
        let mut authority = OwnerReadPolicy::open(policy.to_str().unwrap(), OWNER).unwrap();
        let grant = ReadGrant {
            store_wide_shapes: Default::default(),
            version: 1,
            id: "urn:grant".into(),
            principal: "urn:follower".into(),
            graphs: [GRANTED.to_string()].into(),
            operations: [ReadOperation::Replicate].into(),
            valid_from: 1,
            valid_until: quipu::time::epoch_secs() + 3600,
            max_offline_seconds: 60,
            issuer: OWNER.into(),
            revision: 1,
            revoked: false,
        };
        authority.apply(&grant, "fixture").unwrap();
        let credential = json!({"credential_id": "first", "principal": "urn:follower",
            "audience": "quipu", "token_sha256": format!("{:x}", Sha256::digest(b"first"))});
        std::fs::write(
            &registry,
            json!({"version": 1, "credentials": [credential]}).to_string(),
        )
        .unwrap();
        let profile = profile::ScopedReplicationConfig {
            shape_scopes: Default::default(),
            credentials_file: registry.display().to_string(),
            policy: profile::ScopedReadConfig {
                policy_path: policy.display().to_string(),
                owner: OWNER.into(),
            },
        };
        Self {
            _dir: dir,
            authority,
            grant,
            profile,
        }
    }

    pub(crate) fn scope(&self) -> Scope {
        Scope::for_caller(&self.profile, "Bearer first")
    }

    pub(crate) fn grant_root(&mut self) {
        self.grant
            .graphs
            .insert(quipu::schema::ROOT_GRAPH_IRI.into());
        self.set_revoked(false);
    }

    pub(crate) fn set_revoked(&mut self, revoked: bool) {
        self.grant.revoked = revoked;
        self.grant.revision += 1;
        self.authority.apply(&self.grant, "fixture").unwrap();
    }
}

fn shared() -> SharedStore {
    let shared: SharedStore = Arc::new(StoreHandle::writer_only(Store::open_in_memory().unwrap()));
    write(&shared, GRANTED, "urn:granted:seed");
    write(&shared, WITHHELD, "urn:withheld:seed");
    shared
}

fn cursor(store: &SharedStore, since: i64, scope: Json, changes: bool) -> Cursor {
    let params: Params = serde_json::from_value(scope).unwrap();
    Cursor::open(store.clone(), since, params, changes, None)
}

async fn frame(cursor: &mut Cursor) -> Option<FeedFrame> {
    tokio::time::timeout(Duration::from_secs(5), cursor.next_frame())
        .await
        .expect("a frame within 5 s")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scoped_caller_subscribes_only_to_its_granted_graph() {
    let fixture = Fixture::new();
    let scope = fixture.scope();
    let store = shared();
    for changes in [true, false] {
        let mut unscoped = cursor(&store, 0, json!({}), changes);
        assert_eq!(unscoped.authorize(&scope).await, Err(UNSCOPED));
        let mut withheld = cursor(&store, 0, json!({"graph": WITHHELD}), changes);
        assert_eq!(withheld.authorize(&scope).await, Err(DENIED));
        // An unknown graph is no wider than a withheld one.
        let mut unknown = cursor(&store, 0, json!({"graph": "urn:graph:none"}), changes);
        assert_eq!(unknown.authorize(&scope).await, Err(DENIED));
    }
    // Central callers are unchanged: a request without a scoped caller.
    let mut central = cursor(&store, 0, json!({}), true);
    assert_eq!(central.authorize(&Scope::current()).await, Ok(()));

    for i in 0..3 {
        write(&store, WITHHELD, &format!("urn:withheld:{i}"));
        write(&store, GRANTED, &format!("urn:granted:{i}"));
    }
    let head = store.read().latest_tx_id().unwrap();
    let mut changes = cursor(&store, 0, json!({"graph": GRANTED}), true);
    assert_eq!(changes.authorize(&scope).await, Ok(()));
    let mut granted = 0;
    while changes.offset() < head {
        let frame = frame(&mut changes).await.unwrap();
        assert_eq!(frame.event, "quipu.changes", "{}", frame.data);
        let page: Json = serde_json::from_str(&frame.data).unwrap();
        for record in page["records"].as_array().unwrap() {
            assert_eq!(record["graph"], GRANTED, "{record}");
            granted += 1;
        }
    }
    assert_eq!(granted, 4, "seed and three writes in the granted graph");

    let mut events = cursor(&store, 0, json!({"graph": GRANTED}), false);
    assert_eq!(events.authorize(&scope).await, Ok(()));
    for _ in 0..4 {
        let frame = frame(&mut events).await.unwrap();
        assert_eq!(frame.event, "quipu.events", "{}", frame.data);
        assert!(frame.data.contains("urn:granted:"), "{}", frame.data);
        assert!(!frame.data.contains("urn:withheld"), "{}", frame.data);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_grant_ends_the_subscription_before_its_next_frame() {
    let mut fixture = Fixture::new();
    let store = shared();
    let first = write(&store, GRANTED, "urn:granted:first");
    let mut sub = cursor(&store, first - 1, json!({"graph": GRANTED}), true);
    assert_eq!(sub.authorize(&fixture.scope()).await, Ok(()));
    let delivered = frame(&mut sub).await.unwrap();
    assert_eq!(delivered.id, Some(first));

    fixture.set_revoked(true);
    let withheld = write(&store, GRANTED, "urn:granted:after-revocation");
    let refused = frame(&mut sub).await.unwrap();
    assert_eq!(refused, FeedFrame::error(REVOKED));
    assert_eq!(
        sub.offset(),
        first,
        "the withheld frame is not acknowledged"
    );
    assert_eq!(frame(&mut sub).await, None, "the subscription has ended");
    // Revoked, a new subscription is refused at subscribe time.
    let mut again = cursor(&store, first, json!({"graph": GRANTED}), true);
    assert_eq!(again.authorize(&fixture.scope()).await, Err(DENIED));

    // Re-granted, resuming from the last delivered id loses nothing.
    fixture.set_revoked(false);
    let mut resumed = cursor(&store, sub.offset(), json!({"graph": GRANTED}), true);
    assert_eq!(resumed.authorize(&fixture.scope()).await, Ok(()));
    assert_eq!(frame(&mut resumed).await.unwrap().id, Some(withheld));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoked_event_subscription_resumes_at_the_last_delivered_graph_offset() {
    async fn expect_event(sub: &mut Cursor, row: &quipu::store::events::EventRow) {
        let delivered = frame(sub).await.unwrap();
        assert_eq!(delivered.event, "quipu.events");
        assert_eq!(delivered.id, Some(row.offset));
        let page: Json = serde_json::from_str(&delivered.data).unwrap();
        assert_eq!(page["events"], json!([row.to_json()]));
        assert_eq!(page["next_offset"], row.offset);
        assert_eq!(sub.offset(), row.offset);
    }

    let mut fixture = Fixture::new();
    let store = shared();
    // Advance the transaction sequence without advancing the named graph log.
    {
        let mut writer = store.lock();
        let root = Datum {
            entity: writer.intern("urn:root:only").unwrap(),
            attribute: writer.intern("urn:p:title").unwrap(),
            value: Value::Str("root".into()),
            valid_from: T.into(),
            valid_to: None,
            op: Op::Assert,
        };
        writer.transact(&[root], T, None, None).unwrap();
    }
    let subscribe = |since| cursor(&store, since, json!({"graph": GRANTED}), false);
    let log = |since| {
        store
            .read()
            .events_after_in(since, 10, None, None, Some(GRANTED))
            .unwrap()
    };
    let start = store.read().latest_event_offset_in(Some(GRANTED)).unwrap();
    write(&store, GRANTED, "urn:granted:first");
    let first = log(start);
    assert_eq!(first.len(), 1);
    assert_ne!(first[0].offset, first[0].tx_id);
    let mut sub = subscribe(start);
    assert_eq!(sub.authorize(&fixture.scope()).await, Ok(()));
    expect_event(&mut sub, &first[0]).await;
    let saved = sub.offset();

    fixture.set_revoked(true);
    write(&store, GRANTED, "urn:granted:second");
    write(&store, WITHHELD, "urn:withheld:other");
    write(&store, GRANTED, "urn:granted:third");
    assert_eq!(frame(&mut sub).await, Some(FeedFrame::error(REVOKED)));
    assert_eq!(sub.offset(), saved);
    assert_eq!(frame(&mut sub).await, None);
    assert_eq!(
        subscribe(saved).authorize(&fixture.scope()).await,
        Err(DENIED)
    );

    fixture.set_revoked(false);
    let mut resumed = subscribe(saved);
    assert_eq!(resumed.authorize(&fixture.scope()).await, Ok(()));
    let expected = log(saved);
    assert_eq!(expected.len(), 2);
    for row in &expected {
        expect_event(&mut resumed, row).await;
    }
}

/// Both transports apply the same admission: SSE answers 403 before any
/// frame, and the WebSocket refuses that one subscription.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sse_and_websocket_refuse_a_withheld_graph() {
    use axum::http::{HeaderMap, StatusCode};
    let fixture = Fixture::new();
    let scope = fixture.scope();
    let store = shared();
    for (graph, want) in [
        (Some(WITHHELD), StatusCode::FORBIDDEN),
        (None, StatusCode::FORBIDDEN),
        (Some(GRANTED), StatusCode::OK),
    ] {
        for changes in [true, false] {
            let params: Params = serde_json::from_value(json!({"graph": graph})).unwrap();
            let response = super::super::scoped_stream(
                store.clone(),
                &HeaderMap::new(),
                params,
                changes,
                &scope,
            )
            .await;
            assert_eq!(response.status(), want, "{graph:?} changes={changes}");
        }
    }

    static QUOTA: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let (outbox, mut frames) = tokio::sync::mpsc::channel(64);
    let mut subs = std::collections::HashMap::new();
    let subscribe = json!({"op": "subscribe", "sub": "w", "feed": "changes", "since": 0,
        "graph": WITHHELD});
    let reply = super::super::feed_ws::handle(
        &store,
        &scope,
        &subscribe.to_string(),
        &mut subs,
        &outbox,
        &QUOTA,
    );
    assert!(reply.is_none(), "the subscribe itself is well formed");
    let refused: Json = serde_json::from_str(
        &tokio::time::timeout(Duration::from_secs(5), frames.recv())
            .await
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(refused["sub"], "w");
    assert_eq!(refused["event"], "quipu.error");
    assert_eq!(refused["data"], DENIED);
}
