//! The Episodes example query in the UI must read the predicates the episode
//! writer emits, or every recorded body and source renders as an empty cell.

use quipu::store::Store;
use quipu::types::Value;

/// Extract the `data-query` of the example whose label is `label`, with the
/// HTML entities the attribute uses decoded back to SPARQL.
fn example_query(label: &str) -> String {
    let html = super::assets::UI_HTML;
    let marker = format!("<span class=\"label\">{label}</span>");
    let at = html.find(&marker).expect("example label present");
    let open = "data-query=\"";
    let start = html[..at].rfind(open).expect("data-query attribute") + open.len();
    let end = start + html[start..].find('"').expect("attribute closes");
    html[start..end]
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

fn ingest(store: &mut Store, episode: serde_json::Value) {
    let episode: quipu::episode::Episode = serde_json::from_value(episode).unwrap();
    let base = store.base_ns().to_string();
    quipu::episode::ingest_episode(store, &episode, "2026-01-01T00:00:00Z", &base).unwrap();
}

fn text(row: &quipu::sparql::Bindings, var: &str) -> Option<String> {
    match row.get(var) {
        Some(Value::Str(s)) => Some(s.clone()),
        None => None,
        other => panic!("{var} bound to a non-literal: {other:?}"),
    }
}

#[test]
fn episodes_example_binds_recorded_body_and_source_and_keeps_partial_rows() {
    let mut store = Store::open_in_memory().unwrap();
    store.set_base_ns(quipu::namespace::DEFAULT_BASE_NS.to_string());
    ingest(
        &mut store,
        serde_json::json!({
            "name": "complete-activity",
            "episode_body": "synthetic body",
            "source": "synthetic-source",
        }),
    );
    ingest(&mut store, serde_json::json!({"name": "bare-activity"}));

    let query = example_query("Episodes");
    assert!(query.contains("LIMIT 50"), "example keeps its limit: {query}");
    let result = quipu::sparql::query(&store, &query).unwrap();
    let rows = result.rows();

    let row_for = |suffix: &str| {
        rows.iter()
            .find(|row| match row.get("ep") {
                Some(Value::Ref(id)) => store
                    .resolve(*id)
                    .map(|iri| iri.ends_with(suffix))
                    .unwrap_or(false),
                _ => false,
            })
            .unwrap_or_else(|| panic!("no row for {suffix} in {rows:?}"))
    };

    let complete = row_for("episode_complete-activity");
    assert_eq!(text(complete, "body").as_deref(), Some("synthetic body"));
    assert_eq!(text(complete, "source").as_deref(), Some("synthetic-source"));

    let bare = row_for("episode_bare-activity");
    assert_eq!(text(bare, "body"), None);
    assert_eq!(text(bare, "source"), None);
}
