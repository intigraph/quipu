//! Shared write handler, including the runtime attachment transition fence.
macro_rules! rw_handler {
    ($name:ident, $tool:path) => {
        rw_handler!($name, $tool, false);
    };
    ($name:ident, $tool:path, $topology:expr) => {
        pub(crate) async fn $name(
            State(s): State<SharedStore>,
            headers: axum::http::HeaderMap,
            matched: Option<axum::extract::MatchedPath>,
            axum::Json(i): axum::Json<JsonValue>,
        ) -> Result<axum::Json<JsonValue>, AppError> {
            let client = super::query_usage::client(&headers);
            // The route template, not the raw path, bounds the label set, as
            // request_middleware does. A direct call has no matched route.
            let endpoint =
                matched.map_or_else(|| "unmatched".to_owned(), |m| m.as_str().to_owned());
            write_blocking(move || {
                // Phase 1 under the lock: the transaction itself (plus cheap
                // embed-work collection). Phase 2 (ONNX embed) runs after the
                // guard drops; phase 3 relocks to write vectors. See
                // finish_deferred_embed.
                let (out, work) = {
                    let waiting = std::time::Instant::now();
                    // Always readers before writer; a failed reader sync drops
                    // its pool guard before falling back to the writer.
                    let mut readers = s.readers.lock_topology($topology);
                    let mut st = s.write_lock()?;
                    let wait = waiting.elapsed().as_secs_f64();
                    let acquired = std::time::Instant::now();
                    // A refused signed write stops here, before a tool that
                    // mutates outside a transaction can act (aegis-bys8d1).
                    let ((out, profile), observers) =
                        quipu::write_observation::observers::collect(|| {
                            st.observe_poststate(|st| {
                                quipu::transaction_auth::refuse_if_refused()
                                    .map_err(AppError::from)
                                    .and_then(|()| {
                                        super::update::writer_targets::tool(
                                            st,
                                            &endpoint,
                                            &i,
                                            |st, i| $tool(st, i),
                                        )
                                        .map_err(AppError::from)
                                    })
                            })
                        });
                    // While the guard is alive, so `held` is the lock interval
                    // (aegis-wlf0: writes recorded no store time before).
                    observe_write(
                        &st,
                        &client,
                        &endpoint,
                        wait,
                        acquired,
                        out.is_ok(),
                        (profile, &observers),
                    );
                    // Reconcile every connection before any becomes available,
                    // including after a failed thaw that remounted its pack.
                    let synced = readers
                        .iter_mut()
                        .try_for_each(|r| r.sync_frozen_attachments().map(|_| ()));
                    let out = out?;
                    synced?;
                    (
                        out,
                        if quipu::writer_scope::is_scoped_request() {
                            let _ = st.take_deferred_embed();
                            None
                        } else {
                            st.take_deferred_embed()
                        },
                    )
                };
                if let Some(work) = work {
                    finish_deferred_embed(&s, &work)?;
                }
                Ok(axum::Json(super::input_fields::annotate(
                    stringify!($tool),
                    &i,
                    out,
                )))
            })
            .await
        }
    };
}
