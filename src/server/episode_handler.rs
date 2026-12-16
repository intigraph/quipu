//! Episode HTTP admission, resolution and scoped commit.
use super::{
    AppError, JsonValue, SharedStore, State, episode_read_blocking_until, finish_deferred_embed,
    write_blocking_until,
};
use quipu::episode_profile::{Phase, reader, reader::Step};

#[cfg(test)]
#[path = "episode_phase_tests.rs"]
mod phase_tests;
#[cfg(test)]
#[path = "episode_strict_tests.rs"]
mod strict_tests;

/// `/episode` in two phases (aegis-xi0).
///
/// Non-strict entity resolution is advisory, and it is the expensive part of an
/// episode: one embedding and one label scan per node. Run under the writer, a
/// 57-node episode on a production-size store spent its whole budget holding
/// the single writer and was then refused. So resolution runs first on a READ
/// connection, and the writer is taken only to revalidate it against what
/// committed in between and to commit, exactly as [`rw_handler`] does.
///
/// One deadline, stamped here, covers both admissions. Where two phases do not
/// apply (strict resolution, no read pool, a reader whose frozen layers cannot
/// be synced) the request takes the single-phase path unchanged.
pub(crate) async fn episode(
    State(s): State<SharedStore>,
    axum::Json(i): axum::Json<JsonValue>,
) -> Result<axum::Json<JsonValue>, AppError> {
    let (started, deadline) = super::super::admission::episode_budget();
    let profile = crate::request_middleware::EPISODE
        .try_with(Clone::clone)
        .ok();
    let enter = |phase| {
        if let Some(p) = &profile {
            p.enter(phase);
        }
    };
    let prepared = if !super::super::auth::request_identity()
        .is_some_and(|i| i.auth_class == "scoped_named_bearer")
        && s.resolves_off_writer()
    {
        let (reader_store, input) = (s.clone(), i.clone());
        let reader_profile = profile.clone();
        enter(Phase::AdmissionWait);
        let result = episode_read_blocking_until(started, deadline, move || {
            if let Some(p) = reader_profile {
                p.enter(Phase::ReaderPreparation);
            }
            let (prepared, steps) = reader::observe(|| {
                let pooled = {
                    let _wait = reader::step(Step::PoolWait);
                    pooled_episode_reader(&reader_store)
                };
                let Some(mut reader) = pooled else {
                    return Ok(None);
                };
                let synced = {
                    let _sync = reader::step(Step::AttachmentSync);
                    reader.sync_frozen_attachments()
                };
                if synced.is_err() {
                    return Ok(None);
                }
                quipu::tool_episode_prepare(&reader, &input)
            });
            quipu::metrics::metrics().observe_episode_reader_steps(&steps);
            Ok(prepared?)
        })
        .await;
        enter(Phase::Response);
        result?
    } else {
        None
    };
    let writer_profile = profile.clone();
    enter(Phase::AdmissionWait);
    let result = write_blocking_until(std::time::Instant::now(), deadline, move || {
        let work = || {
            let (out, work) = {
                let mut st = s.write_lock()?;
                quipu::transaction_auth::refuse_if_refused()?;
                let targets = super::super::update::writer_targets::json(&i);
                let out = st.with_writer_scope(
                    quipu::writer_scope::WriteOperation::Episode,
                    &targets,
                    |st| match prepared {
                        Some(prepared) => quipu::tool_episode_commit(st, prepared),
                        None => quipu::tool_episode(st, &i),
                    },
                )?;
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
                if let Some(p) = &writer_profile {
                    p.enter(Phase::DeferredEmbedding);
                }
                let result = finish_deferred_embed(&s, &work);
                if let Some(p) = &writer_profile {
                    p.enter(Phase::Response);
                }
                result?;
            }
            Ok(axum::Json(super::super::input_fields::annotate(
                stringify!(quipu::tool_episode),
                &i,
                out,
            )))
        };
        match &writer_profile {
            Some(p) => p.writer(work),
            None => work(),
        }
    })
    .await;
    enter(Phase::Response);
    result
}

/// Preparation must never inherit the ordinary reader's writer fallback.
/// A sync failure returns to normal writer admission and its lock accounting.
fn pooled_episode_reader(
    store: &SharedStore,
) -> Option<parking_lot::FairMutexGuard<'_, quipu::Store>> {
    let readers = &store.readers.conns[usize::from(store.readers.point_reserve)..];
    if readers.is_empty() || !store.vector_reads_pooled {
        return None;
    }
    Some(
        readers
            .iter()
            .find_map(parking_lot::FairMutex::try_lock)
            .unwrap_or_else(|| {
                let next = store
                    .readers
                    .next
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                readers[next % readers.len()].lock()
            }),
    )
}
