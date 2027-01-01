//! Owner-qualified logs and single-file historical queries. No scalar union.
use super::*;
use quipu::{graph_catalog::Route, store::graph_owner::CapturedRead};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Coordinate {
    pub(crate) store_id: String,
    pub(crate) log_epoch: String,
    pub(crate) local_tx: i64,
}

impl Coordinate {
    /// The start of `route`'s log, before any transaction.
    pub(crate) fn start(route: &Route) -> Self {
        Self {
            store_id: route.store_id.clone(),
            log_epoch: route.log_epoch.clone(),
            local_tx: 0,
        }
    }
}

fn invalid(reason: &str) -> quipu::Error {
    quipu::Error::InvalidValue(format!("owner history refused: {reason}"))
}

fn owners(serving: &Serving) -> Vec<&Route> {
    let catalog = serving.dataset.catalog().physical();
    catalog
        .routes()
        .chain(catalog.legacy_participant())
        .collect()
}

fn coordinate(value: &JsonValue) -> quipu::Result<Coordinate> {
    serde_json::from_value(value.clone())
        .map_err(|_| invalid("expected store_id, log_epoch, local_tx"))
}

pub(crate) fn validate(pin: &Coordinate, routes: &[&Route]) -> quipu::Result<()> {
    let route = routes
        .iter()
        .find(|r| r.store_id == pin.store_id)
        .ok_or_else(|| invalid("unknown store_id"))?;
    if route.log_epoch != pin.log_epoch {
        return Err(invalid("unknown or stale log_epoch"));
    }
    if pin.local_tx < 0 {
        return Err(invalid("negative local_tx"));
    }
    Ok(())
}

pub(crate) fn check_head(pin: &Coordinate, read: &CapturedRead<'_>) -> quipu::Result<()> {
    if pin.local_tx > read.published_tx {
        return Err(invalid("local_tx exceeds published owner head"));
    }
    Ok(())
}

fn identity(
    serving: &Serving,
    headers: &HeaderMap,
) -> quipu::Result<quipu::transaction_auth::Identity> {
    if let Some(original) = crate::auth::request_identity() {
        current(serving, headers, &original)?;
        Ok(original)
    } else {
        authenticate(serving, headers)
    }
}

fn recheck(
    serving: &Serving,
    headers: &HeaderMap,
    original: &quipu::transaction_auth::Identity,
) -> quipu::Result<()> {
    #[cfg(test)]
    if let Some(barrier) = &serving.before_recheck {
        barrier();
    }
    current(serving, headers, original)?;
    Ok(())
}

fn response(
    result: quipu::Result<ComposedQueryOutput>,
) -> Result<axum::response::Response, AppError> {
    let output = match result {
        Ok(output) => output,
        Err(error @ quipu::Error::InvalidValue(_)) => {
            return Err(error.into());
        }
        Err(quipu::Error::PolicyDenied(message)) if message == "composed read denied" => {
            return Err(denied().into());
        }
        Err(_) => return Ok(unavailable_response()),
    };
    let headers = [
        (header::CONTENT_TYPE, output.content_type()),
        (header::CACHE_CONTROL, "private, no-store"),
    ];
    Ok((
        headers,
        axum::body::Body::from(Bytes::from_owner(Output(output))),
    )
        .into_response())
}

pub(super) async fn query(
    serving: Arc<Serving>,
    headers: HeaderMap,
    mut input: JsonValue,
    graphs: BTreeSet<String>,
) -> Result<axum::response::Response, AppError> {
    let original = identity(&serving, &headers)?;
    if headers.contains_key("x-quipu-require-substring") {
        return Err(invalid("substring contract is current only").into());
    }
    if input
        .get("query")
        .and_then(JsonValue::as_str)
        .is_none_or(|q| q.len() > 65_536)
    {
        return Err(invalid("query exceeds the composed query bound").into());
    }
    let pin = coordinate(&input["tx"])?;
    let routes = owners(&serving);
    validate(&pin, &routes)?;
    let plans = serving
        .dataset
        .catalog()
        .plan_read(&graphs.iter().map(String::as_str).collect::<Vec<_>>())?;
    if plans.len() != 1 || plans[0].owner.store_id != pin.store_id {
        return Err(invalid(
            "cross-owner pin; every selected graph must belong to the named owner",
        )
        .into());
    }
    input["tx"] = json!(pin.local_tx);
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let format = quipu::w3c::negotiate(accept);
    let deadline = Instant::now() + serving.timeout;
    let Ok(permit) = serving.admission.try_reserve() else {
        return Ok(unavailable_response());
    };
    query_blocking(false, false, None, move || {
        let names = graphs.iter().map(String::as_str).collect::<Vec<_>>();
        let result = serving.dataset.read(&names, deadline, |reads| {
            let read = reads
                .first()
                .ok_or_else(|| invalid("empty owner selection"))?;
            check_head(&pin, read)?;
            let output = permit.owner_query_response(read.store, &input, format, |json| {
                crate::input_fields::annotate_query(&input, json)
            });
            recheck(&serving, &headers, &original)?;
            output
        });
        response(result)
    })
    .await
}

pub(crate) async fn transactions(
    serving: Arc<Serving>,
    headers: HeaderMap,
    since: Option<i64>,
    limit: Option<i64>,
    cursor: Option<String>,
) -> Result<axum::response::Response, AppError> {
    let original = identity(&serving, &headers)?;
    if since.is_some() {
        return Err(invalid("scalar since is ambiguous; use the owner cursor vector").into());
    }
    let routes = owners(&serving);
    let mut positions: BTreeMap<String, Coordinate> = BTreeMap::new();
    if let Some(cursor) = cursor {
        let pins: Vec<Coordinate> =
            serde_json::from_str(&cursor).map_err(|_| invalid("malformed cursor vector"))?;
        for pin in pins {
            validate(&pin, &routes)?;
            if positions.insert(pin.store_id.clone(), pin).is_some() {
                return Err(invalid("duplicate cursor owner").into());
            }
        }
        if positions.len() != routes.len() {
            return Err(invalid("incomplete cursor vector").into());
        }
    } else {
        for route in &routes {
            positions.insert(route.store_id.clone(), Coordinate::start(route));
        }
    }
    let names: Vec<String> = routes.iter().map(|r| r.graph.clone()).collect();
    let limit = limit.unwrap_or(1000).clamp(1, 10_000);
    let deadline = Instant::now() + serving.timeout;
    let Ok(permit) = serving.admission.try_reserve() else {
        return Ok(unavailable_response());
    };
    query_blocking(false, false, None, move || {
        let result = serving.dataset.read(&names.iter().map(String::as_str).collect::<Vec<_>>(), deadline, |reads| {
            let output = permit.owner_json_response(|| {
                let mut logs = BTreeMap::new();
                for read in reads {
                    let pin = &positions[&read.route.store_id];
                    check_head(pin, read)?;
                    let txns: VecDeque<_> = read.store.list_transactions_since(pin.local_tx, limit)?
                        .into_iter().filter(|t| t.id <= read.published_tx).collect();
                    logs.insert(read.route.store_id.clone(), (read, txns));
                }
                let mut entries = Vec::new();
                for _ in 0..limit {
                    let next = logs.iter().filter_map(|(id, (_, log))| {
                        log.front().map(|t| (t.timestamp.clone(), id.clone()))
                    }).min();
                    let Some((_, id)) = next else { break; };
                    let (read, log) = logs.get_mut(&id).expect("selected owner");
                    let t = log.pop_front().expect("selected transaction");
                    positions.get_mut(&id).expect("owner coordinate").local_tx = t.id;
                    entries.push(json!({"store_id":id, "log_epoch":read.route.log_epoch,
                        "local_tx":t.id, "timestamp":t.timestamp, "actor":t.actor, "source":t.source,
                        "authenticated":read.store.transaction_auth(t.id)?,
                        "declared":read.store.transaction_declarations_disclosed(t.id)?,
                        "provenance":read.store.transaction_provenance(t.id)?}));
                }
                Ok(json!({"count":entries.len(), "transactions":entries,
                    "next_cursor":positions.values().collect::<Vec<_>>()}))
            });
            recheck(&serving, &headers, &original)?;
            output
        });
        response(result)
    }).await
}
