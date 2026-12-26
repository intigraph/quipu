//! An enrolled store whose serving handle holds no admission: ordinary reads
//! work, and the replication stream refuses on every pooled path.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_enrolled_store_without_admission_serves_no_stream() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("enrolled.db");
    let path = path.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    write(&mut store, "urn:item:1", "one");
    drop(store);
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE ownership_handoff_enrollment(id INTEGER PRIMARY KEY CHECK (id = 1), binding TEXT NOT NULL)",
        )
        .unwrap();
    let mut store = Store::open_read_only(path).unwrap();
    let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    store.set_signing_identity(Arc::new(quipu::signing::SigningIdentity::new(
        Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
        "quipu",
    )));
    let readers = crate::ReadPool::open(path, &store, 2);
    assert_eq!(readers.len(), 2, "direct reads keep their pool");
    let shared = Arc::new(StoreHandle::serving(
        store,
        readers,
        path,
        quipu::config::FederationConfig::default(),
    ));
    let response = stream(State(shared.clone()), axum::Json(request(&shared))).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(body.contains("enrolled startup"), "{body}");
}
