//! One selected graph retains the serial request budget and snapshot.
use super::*;

pub(super) fn run(
    store: &Store,
    input: &Value,
    search: fn(&Store, &Value) -> Result<Value>,
    scope: &GraphScope,
    shard: &Shard,
) -> Result<Option<Value>> {
    // A single selected graph has no healthy sibling to answer instead.
    // Preserve the serial request budget, including reader preparation.
    crate::time::check_request_deadline()?;
    let mut request = input.clone();
    request["verbose"] = json!(true);
    // The home already resolved defaults and exclusions. An independent
    // reader must execute that selected shard, not resolve home defaults again.
    let object = request.as_object_mut().expect("validated object");
    object.remove("graphs");
    object.remove("all_graphs");
    object.insert("graph".into(), json!(shard.graph));
    // Attached graphs own their term spaces and indexes. Search their file,
    // rather than interpreting those identifiers through the home connection.
    let attached = if shard.source != "main" {
        let mut reader = Store::open_read_only(&shard.path)?;
        reader.search_config = store.search_config.clone();
        reader.search_config.parallel = false;
        reader.base_ns = store.base_ns.clone();
        reader.namespace_settings = store.namespace_settings.clone();
        reader.owl_config = store.owl_config.clone();
        reader.labels_config = store.labels_config.clone();
        reader.embedding_config = store.embedding_config.clone();
        reader.embedding_provider = store.embedding_provider.clone();
        if let Some(deadline) = crate::time::request_deadline() {
            reader.set_busy_timeout(Duration::from_millis(deadline.remaining_millis()))?;
        }
        Some(reader)
    } else {
        None
    };
    let reader = attached.as_ref().unwrap_or(store);
    crate::time::check_request_deadline()?;
    let snapshot = reader.conn.unchecked_transaction()?;
    let as_of_tx = reader.latest_tx_id()?;
    let trace = crate::search_trace::shard::Trace::new(input);
    let mut result = trace.run(|| search(reader, &request))?;
    snapshot.rollback()?;
    crate::time::check_request_deadline()?;
    result["search_scope"]["as_of_tx"] = json!(as_of_tx);
    let mut complete = status(shard, "complete", None);
    trace.annotate(&mut complete);
    complete["retrieval"] = result["retrieval"].clone();
    complete["as_of_tx"] = result["search_scope"]["as_of_tx"].clone();
    let mut response = merge::responses(store, input, vec![(shard.clone(), result)])?;
    response["search_scope"] = scope.coverage(store, input);
    response["search_scope"]["execution"] = json!("parallel-graphs/v1");
    response["search_scope"]["shards"] = json!([complete]);
    response["search_scope"]["searched"] = json!(1);
    response["search_scope"]["skipped"] = json!(0);
    response["search_scope"]["partial"] = json!(false);
    response["search_scope"]["shard_timeout_ms"] = Value::Null;
    Ok(Some(response))
}
