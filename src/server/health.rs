//! Report store ownership at startup and on liveness checks.

use axum::{extract::State, response::IntoResponse};
use serde_json::json;

use super::{SharedStore, StoreHandle};

pub(crate) fn report_startup(handle: &StoreHandle) {
    if handle.ownership_read_only {
        eprintln!(
            "warning: server is READ-ONLY because store ownership could not be verified for this host and path"
        );
    }
}

pub(crate) async fn health_check(State(store): State<SharedStore>) -> impl IntoResponse {
    if store.ownership_read_only {
        return axum::Json(
            json!({"status":"ok", "read_only":true, "reason":"store_ownership_unverified"}),
        );
    }
    axum::Json(json!({"status": "ok"}))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::Value as JsonValue;

    #[tokio::test]
    async fn health_reports_an_unbound_snapshot_without_waiting_for_the_writer() {
        let dir = tempfile::tempdir().unwrap();
        let owner = dir.path().join("owner.db");
        let copy = dir.path().join("copy.db");
        drop(quipu::Store::open(owner.to_str().unwrap()).unwrap());
        quipu::Store::adopt(owner.to_str().unwrap()).unwrap();
        std::fs::copy(&owner, &copy).unwrap();
        for (path, unbound) in [(owner, false), (copy, true)] {
            let store = quipu::Store::open(path.to_str().unwrap()).unwrap();
            let state = StoreHandle::writer_only(store).into_shared();
            let response = health_check(State(state)).await.into_response();
            assert_eq!(response.status(), 200);
            let body = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            let value: JsonValue = serde_json::from_slice(&body).unwrap();
            assert_eq!(value["status"], "ok");
            assert_eq!(value["read_only"] == true, unbound);
            assert_eq!(value["reason"] == "store_ownership_unverified", unbound);
        }
    }
}
