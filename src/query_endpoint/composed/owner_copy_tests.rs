//! The first copy of a routed owner, and the owner stream that continues it.
use super::owner_stream_tests::{STREAM, scoped, send_request, setup};
use super::*;
use axum::{body::BodyDataStream, response::Response};
use futures::StreamExt;
use quipu::applier::{Applier, BootstrapTrust, Outcome, Source};
use quipu::asof_share::Manifest;
use serde_json::Value;

const COPY: &str = "/share/asof";
/// Enough bytes that a copy takes more than one frame.
const WIDE: usize = 48;

fn copy_body() -> Value {
    json!({"graphs":[GRAPH],"owner_cut":true})
}

async fn serial() -> tokio::sync::MutexGuard<'static, ()> {
    crate::publication::asof::SERIAL.lock().await
}

/// One SSE event, `(event, data)`, or `None` once the response has ended.
async fn frame(stream: &mut BodyDataStream) -> Option<(String, String)> {
    let bytes = tokio::time::timeout(Duration::from_secs(20), stream.next())
        .await
        .expect("stream stalled")?
        .unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    let field = |name: &str| text.lines().find_map(|line| line.strip_prefix(name));
    Some((
        field("event: ").unwrap().to_owned(),
        field("data: ").unwrap().to_owned(),
    ))
}

async fn copied(response: Response) -> Vec<(String, String)> {
    assert_eq!(response.status(), 200);
    let mut stream = response.into_body().into_data_stream();
    let mut frames = Vec::new();
    while let Some(next) = frame(&mut stream).await {
        frames.push(next);
    }
    frames
}

fn manifest(frames: &[(String, String)]) -> (Manifest, String) {
    let first: Value = serde_json::from_str(&frames[0].1).unwrap();
    (
        serde_json::from_value(first["manifest"].clone()).unwrap(),
        first["manifest_signature"].as_str().unwrap().to_owned(),
    )
}

/// The three values a reader resumes with, taken from the signed manifest.
fn cursor(manifest: &Manifest) -> Value {
    json!({"store_id":manifest.source.store_id,"log_epoch":manifest.source.log_epoch,
        "local_tx":manifest.watermark_tx})
}

fn insert(router: &GraphSetRouter, graph: &str, data: &str) {
    router
        .owner(graph)
        .unwrap()
        .update(&BTreeSet::from([graph.to_owned()]), |store| {
            let g = store.committed_graph_id(graph)?.unwrap();
            quipu::rdf::ingest_rdf_to_graph(
                store,
                data.as_bytes(),
                oxrdfio::RdfFormat::NTriples,
                None,
                "2026-01-02T00:00:00Z",
                None,
                None,
                g,
            )?;
            Ok(())
        })
        .unwrap();
}

/// Every statement of `graph`, sorted.
fn statements(store: &Store, graph: &str) -> Vec<String> {
    let query = format!("SELECT ?s ?p ?o FROM <{graph}> WHERE {{ ?s ?p ?o }}");
    let answer = quipu::tool_query(store, &json!({"query":query,"limit":10_000})).unwrap();
    let mut rows: Vec<String> = answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(Value::to_string)
        .collect();
    rows.sort();
    rows
}

fn owner_statements(f: &Fx, graph: &str) -> Vec<String> {
    f.router
        .owner(graph)
        .unwrap()
        .read_members(
            &BTreeSet::from([graph.to_owned()]),
            Instant::now() + Duration::from_secs(5),
            |reads| Ok(statements(reads[0].store, graph)),
        )
        .unwrap()
}

/// This process's finished spools still on disk.
fn spools() -> usize {
    let mark = format!("-{}-", std::process::id());
    std::fs::read_dir(crate::publication::asof::spool_dir())
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().contains(&mark))
                .count()
        })
        .unwrap_or(0)
}

/// A replica that accepts only the copy its operator admitted.
fn replica(f: &Fx, frames: &[(String, String)]) -> (Store, Applier) {
    let (manifest, signature) = manifest(frames);
    let key = f
        .state
        .writer
        .lock()
        .signing_identity()
        .unwrap()
        .public_key_hex();
    assert!(quipu::asof_share::verify_manifest(
        &manifest, &key, &signature
    ));
    let mut store = Store::open_in_memory().unwrap();
    let mut applier = Applier::open(&store).unwrap();
    applier
        .require_signed_bootstrap(BootstrapTrust {
            public_key_hex: key,
            source: Source {
                store_id: manifest.source.store_id.clone(),
                log_epoch: manifest.source.log_epoch.clone(),
            },
            scope_digest: manifest.scope_digest.clone(),
            policy_digest: manifest.policy_digest.clone(),
            manifest_sha256: format!(
                "sha256:{:x}",
                Sha256::digest(quipu::asof_share::manifest_bytes(&manifest).unwrap())
            ),
        })
        .unwrap();
    let mut last = Outcome::Idle;
    for (event, data) in frames {
        last = applier.apply_frame(&mut store, event, data, 1).unwrap();
    }
    assert!(
        matches!(last, Outcome::Bootstrapped { source_tx } if source_tx == manifest.watermark_tx),
        "{last:?}"
    );
    (store, applier)
}

/// Resume from the copy's own cursor until coverage reaches the owner's head.
async fn resume(app: &Router, manifest: &Manifest, replica: &mut (Store, Applier), head: i64) {
    let body = json!({"graphs":manifest.scope,"context_graphs":manifest.context_graphs,
        "owner_cursor":cursor(manifest)});
    let response = send_request(app, STREAM, &body).await;
    assert_eq!(response.status(), 200);
    let mut stream = response.into_body().into_data_stream();
    while replica.1.coverage().is_none_or(|w| w < head) {
        let (event, data) = frame(&mut stream).await.expect("stream ended early");
        let outcome = replica
            .1
            .apply_frame(&mut replica.0, &event, &data, 1)
            .unwrap();
        assert!(
            !matches!(
                outcome,
                Outcome::Refused { .. }
                    | Outcome::Resume { .. }
                    | Outcome::Duplicate
                    | Outcome::Rebootstrap { .. }
            ),
            "{event}: {outcome:?}"
        );
    }
}

fn head(f: &Fx) -> i64 {
    f.router
        .owner(GRAPH)
        .unwrap()
        .read_members(
            &BTreeSet::from([GRAPH.to_owned()]),
            Instant::now() + Duration::from_secs(5),
            |reads| Ok(reads[0].published_tx),
        )
        .unwrap()
}

#[tokio::test]
async fn copy_then_write_then_resume_equals_the_owner() {
    let _serial = serial().await;
    let (f, app, _) = setup();
    // A write that commits while the copy is taken belongs to the stream.
    let before = head(&f);
    let router = f.router.clone();
    *f.during.lock().unwrap() = Some(Box::new(move || {
        insert(&router, GRAPH, "<urn:raced> <urn:title> \"during\" .");
    }));
    let frames = copied(send_request(&app, COPY, &copy_body()).await).await;
    let (manifest, _) = manifest(&frames);
    assert_eq!(manifest.watermark_tx, before);
    assert_eq!(manifest.source_head_tx, before);
    assert!(!frames.iter().any(|(_, data)| data.contains("during")));
    let mut replica = replica(&f, &frames);
    insert(
        &f.router,
        ITEMS,
        "<urn:item> <urn:title> \"sibling secret\" .",
    );
    insert(&f.router, GRAPH, "<urn:later> <urn:title> \"after\" .");
    resume(&app, &manifest, &mut replica, head(&f)).await;
    let owner = owner_statements(&f, GRAPH);
    assert!(owner.iter().any(|row| row.contains("during")));
    assert!(owner.iter().any(|row| row.contains("after")));
    assert_eq!(statements(&replica.0, GRAPH), owner);
    assert!(replica.0.committed_graph_id(ITEMS).unwrap().is_none());
    assert_eq!(spools(), 0);
}

#[tokio::test]
async fn copy_carries_only_the_named_graphs_of_the_owner() {
    let _serial = serial().await;
    let (_f, app, _) = setup();
    let one = copied(send_request(&app, COPY, &copy_body()).await).await;
    assert!(!one.iter().any(|(_, data)| data.contains("Lab item")));
    let (only, _) = manifest(&one);
    assert_eq!(only.completeness.graphs.keys().collect::<Vec<_>>(), [GRAPH]);
    let mut body = copy_body();
    body["context_graphs"] = json!([ITEMS]);
    let both = copied(send_request(&app, COPY, &body).await).await;
    assert!(both.iter().any(|(_, data)| data.contains("Lab item")));
    let (both, _) = manifest(&both);
    assert_eq!(both.completeness.graphs.len(), 2);
    assert_ne!(both.scope_digest, only.scope_digest);
}

#[tokio::test]
async fn copy_refuses_what_is_not_one_routed_owner() {
    let _serial = serial().await;
    let (f, app, _) = setup();
    for graph in [
        "urn:other",
        quipu::schema::ROOT_GRAPH_IRI,
        "ROOT",
        "urn:none",
    ] {
        let mut mixed = copy_body();
        mixed["context_graphs"] = json!([graph]);
        let status = send_request(&app, COPY, &mixed).await.status();
        assert_eq!(status, 400, "{graph}");
    }
    let root = json!({"graphs":[quipu::schema::ROOT_GRAPH_IRI],"owner_cut":true});
    assert_eq!(send_request(&app, COPY, &root).await.status(), 400);
    let mut no = copy_body();
    no["owner_cut"] = json!(false);
    assert_eq!(send_request(&app, COPY, &no).await.status(), 400);
    // A published head is the only cut: a transaction or store is not a choice.
    for (key, value) in [("tx", json!(1)), ("expected_store_id", json!("x"))] {
        let mut bad = copy_body();
        bad[key] = value;
        assert_eq!(send_request(&app, COPY, &bad).await.status(), 422);
    }
    // Without the split store there is no owner to copy; a store cut is as it was.
    let plain = crate::publication::acquisition_routes().with_state(f.legacy.clone());
    assert_eq!(send_request(&plain, COPY, &copy_body()).await.status(), 503);
    let store_id = f.legacy.writer.lock().store_id().unwrap();
    let store_cut = json!({"graphs":[GRAPH],"expected_store_id":store_id});
    let response = send_request(&plain, COPY, &store_cut).await;
    assert_eq!(response.status(), 200);
    let bare = send_request(&plain, COPY, &json!({"graphs":[GRAPH]})).await;
    assert_eq!(bare.status(), 422);
    let message = to_bytes(bare.into_body(), 4096).await.unwrap();
    assert!(String::from_utf8_lossy(&message).contains("expected_store_id"));
}

#[tokio::test]
async fn copy_is_refused_when_its_source_cannot_sign_a_stream() {
    let _serial = serial().await;
    let f = fx(false);
    let app = crate::publication::acquisition_routes().with_state(f.state.clone());
    assert_eq!(send_request(&app, COPY, &copy_body()).await.status(), 400);
}

/// What changes under a copy, as a write to the owner's or the legacy file.
const CHANGES: [(&str, &str); 2] = [
    (
        "application.db",
        "UPDATE log_epoch SET epoch='restored' WHERE id=1",
    ),
    (
        "legacy.db",
        "UPDATE routed_graph_fence SET generation=2 WHERE iri='urn:app'",
    ),
];

#[tokio::test]
async fn copy_is_refused_after_a_change_during_the_read() {
    let _serial = serial().await;
    for (file, sql) in CHANGES {
        let (f, app, _) = setup();
        let path = f._dir.path().join(file);
        *f.during.lock().unwrap() = Some(Box::new(move || {
            assert_eq!(spools(), 1, "control: the cut was complete");
            let db = rusqlite::Connection::open(path).unwrap();
            assert_eq!(db.execute(sql, []).unwrap(), 1);
        }));
        let response = send_request(&app, COPY, &copy_body()).await;
        assert!(!response.status().is_success(), "{sql}");
        assert_eq!(spools(), 0, "{sql}");
    }
    let (f, app, _) = setup();
    let registry = f.registry.clone();
    *f.during.lock().unwrap() = Some(Box::new(move || {
        std::fs::write(registry, "{\"version\":1,\"credentials\":[]}").unwrap();
    }));
    assert_eq!(send_request(&app, COPY, &copy_body()).await.status(), 403);
    assert_eq!(spools(), 0);
}

fn widen(f: &Fx) {
    let row = "x".repeat(64 * 1024);
    let data: String = (0..WIDE)
        .map(|i| format!("<urn:wide:{i}> <urn:title> \"{row}\" .\n"))
        .collect();
    insert(&f.router, GRAPH, &data);
}

/// Open a copy of several parts and read its first frame.
async fn begun(app: &Router) -> BodyDataStream {
    let response = send_request(app, COPY, &copy_body()).await;
    assert_eq!(response.status(), 200);
    let mut stream = response.into_body().into_data_stream();
    assert_eq!(frame(&mut stream).await.unwrap().0, "quipu.asof.begin");
    stream
}

#[tokio::test]
async fn copy_in_parts_applies_whole_and_withholds_its_barrier_after_a_change() {
    let _serial = serial().await;
    let (f, app, _) = setup();
    widen(&f);
    let frames = copied(send_request(&app, COPY, &copy_body()).await).await;
    assert!(frames.len() > 3, "{}", frames.len());
    let (store, _) = replica(&f, &frames);
    assert_eq!(statements(&store, GRAPH), owner_statements(&f, GRAPH));
    for (file, sql) in CHANGES {
        let (f, app, _) = setup();
        widen(&f);
        let mut stream = begun(&app).await;
        let db = rusqlite::Connection::open(f._dir.path().join(file)).unwrap();
        assert_eq!(db.execute(sql, []).unwrap(), 1);
        let mut events = Vec::new();
        while let Some((event, _)) = frame(&mut stream).await {
            events.push(event);
        }
        assert!(
            events.iter().all(|event| event == "quipu.asof.part"),
            "{sql}: {events:?}"
        );
    }
}

#[tokio::test]
async fn copy_grant_never_opens_a_sibling_and_its_loss_ends_delivery() {
    let _serial = serial().await;
    let (f, _, _) = setup();
    widen(&f);
    let (app, mut authority, mut grant) = scoped(&f);
    for field in ["graphs", "context_graphs"] {
        let mut bad = copy_body();
        bad[field] = json!([ITEMS]);
        assert_eq!(send_request(&app, COPY, &bad).await.status(), 403);
    }
    let mut stream = begun(&app).await;
    grant.revision += 1;
    grant.revoked = true;
    authority.apply(&grant, "fixture").unwrap();
    assert!(frame(&mut stream).await.is_none());
    assert_eq!(send_request(&app, COPY, &copy_body()).await.status(), 403);
}
