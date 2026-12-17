//! The same pooled read and JSON projection as `ro_handler`, with explicit
//! response conversion so serialization belongs to the handler interval.
use crate::{
    SharedStore,
    admission::read_blocking,
    resolve_profile::{Phase::*, current},
};
use axum::{
    Json,
    extract::State,
    response::{IntoResponse, Response},
};
use serde_json::Value;

pub(crate) async fn resolve_probe(State(s): State<SharedStore>, Json(i): Json<Value>) -> Response {
    let profile = current();
    if let Some(call) = &profile {
        call.enter(&i);
    }
    let blocking = profile.clone();
    let result = read_blocking(move || {
        if let Some(call) = &blocking {
            call.phase(Connection);
        }
        let store = s.read();
        let run = || quipu::tool_resolve_entity(&store, &i);
        let result = if let Some(call) = blocking {
            call.phase(Input);
            quipu::resolution::observation::scoped(move |event| call.core(event), run)
        } else {
            run()
        };
        drop(store);
        Ok(Json(crate::input_fields::annotate(
            stringify!(quipu::tool_resolve_entity),
            &i,
            result?,
        )))
    })
    .await;
    if let Some(call) = &profile {
        call.phase(Serialization);
    }
    let response = result.into_response();
    if let Some(call) = profile {
        call.exit();
    }
    response
}
