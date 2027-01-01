//! Episode HTTP admission, resolution and scoped commit.
use super::{
    AppError, JsonValue, SharedStore, State, episode_read_blocking_until,
    finish_deferred_embed_observed, write_blocking_until,
};
use quipu::episode_profile::Phase;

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
    let timing = crate::request_middleware::episode_timing::Timeline::current();
    let result = run_episode_request(s, i, timing.clone()).await;
    timing.enter("response");
    result
}

async fn run_episode_request(
    s: SharedStore,
    i: JsonValue,
    timing: crate::request_middleware::episode_timing::Timeline,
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
    #[cfg(unix)]
    let owner = episode_owner(crate::update::update_route::episode_router(), &i)?;
    #[cfg(unix)]
    let legacy = owner.is_none();
    #[cfg(not(unix))]
    let legacy = true;
    let prepared = if legacy
        && !super::super::auth::request_identity()
            .is_some_and(|i| i.auth_class == "scoped_named_bearer")
        && s.resolves_off_writer()
    {
        let (reader_store, input) = (s.clone(), i.clone());
        let (read, reader_profile) = (timing.clone(), profile.clone());
        enter(Phase::AdmissionWait);
        let result = episode_read_blocking_until(started, deadline, move || {
            if let Some(p) = &reader_profile {
                p.enter(Phase::ReaderPreparation);
            }
            quipu::episode_profile::preparing(reader_profile, || {
                read.enter("pool_wait");
                let acquire = quipu::episode_profile::reader_phase(Phase::ReaderAcquire);
                let Some(mut reader) = pooled_episode_reader(&reader_store) else {
                    return Ok(None);
                };
                drop(acquire);
                read.enter("prepare");
                let sync = quipu::episode_profile::reader_phase(Phase::ReaderSync);
                if reader.sync_frozen_attachments().is_err() {
                    return Ok(None);
                }
                drop(sync);
                Ok(quipu::tool_episode_prepare(&reader, &input)?)
            })
        })
        .await;
        enter(Phase::Response);
        result?
    } else {
        None
    };
    let writer_profile = profile.clone();
    enter(Phase::AdmissionWait);
    timing.enter("write_permit");
    let result = write_blocking_until(std::time::Instant::now(), deadline, move || {
        let work = || {
            #[cfg(unix)]
            if let Some(owner) = owner {
                timing.enter("write");
                let out = routed_episode(owner, &s, &i)?;
                timing.enter("response");
                return Ok(axum::Json(super::super::input_fields::annotate(
                    stringify!(quipu::tool_episode),
                    &i,
                    out,
                )));
            }
            let (out, work) = {
                timing.enter("lock_wait");
                let mut st = s.write_lock_observed(|| timing.enter("write"))?;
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
                timing.enter("deferred");
                let result = finish_deferred_embed_observed(&s, &work, &timing);
                if let Some(p) = &writer_profile {
                    p.enter(Phase::Response);
                }
                result?;
            }
            timing.enter("response");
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

#[cfg(unix)]
pub(crate) fn episode_owner<'a>(
    router: Option<&'a quipu::store::graph_owner::GraphSetRouter>,
    input: &JsonValue,
) -> quipu::Result<Option<&'a quipu::store::graph_owner::GraphSetOwner>> {
    use quipu::store::graph_owner::SetTarget;
    let (Some(router), Some(graph)) = (router, input.get("graph").and_then(JsonValue::as_str))
    else {
        return Ok(None);
    };
    match router.target_graphs(&[Some(graph.to_owned())].into())? {
        SetTarget::Legacy => Ok(None),
        SetTarget::Routed(key) => router
            .routed_owner(key)
            .map(Some)
            .ok_or_else(|| quipu::Error::InvalidValue("episode owner is not admitted".into())),
    }
}

#[cfg(unix)]
pub(crate) fn routed_episode(
    owner: &quipu::store::graph_owner::GraphSetOwner,
    legacy: &SharedStore,
    input: &JsonValue,
) -> quipu::Result<JsonValue> {
    let context = quipu::store::graph_owner::EpisodeContext::from_root(&legacy.read())?;
    owner.episode(input, &context)
}

/// `/episode/retract`. With graph sets installed the owner files say whether
/// the episode still has facts in a moved graph, whatever `episodes` is set to:
/// facts from before the move are there too.
pub(crate) fn tool_retract_episode(
    store: &mut quipu::Store,
    input: &JsonValue,
) -> quipu::Result<JsonValue> {
    #[cfg(unix)]
    if let Some(router) = crate::update::update_route::router() {
        return retract_with_owners(router, store, input);
    }
    quipu::tool_retract_episode(store, input)
}

#[cfg(unix)]
pub(crate) fn retract_with_owners(
    router: &quipu::store::graph_owner::GraphSetRouter,
    store: &mut quipu::Store,
    input: &JsonValue,
) -> quipu::Result<JsonValue> {
    quipu::tool_retract_episode_with_owners(store, input, |episode| router.episode_facts(episode))
}
