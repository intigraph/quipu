//! Single-owner episodes use the ordinary single-phase resolution and commit.
use super::{BTreeSet, GraphSetOwner, OwnerHold, Result, Store, Value, refused};
use crate::{EmbeddingConfig, EmbeddingProvider};
use std::sync::Arc;
use std::time::Instant;

/// Snapshot only the validation dependency and inference settings. No legacy
/// terms, labels, vectors or connections enter the owner.
pub struct EpisodeContext {
    shapes: Vec<(String, String)>,
    config: EmbeddingConfig,
    provider: Option<Arc<dyn EmbeddingProvider>>,
}

fn registry(store: &Store) -> Result<Vec<(String, String)>> {
    Ok(store
        .list_shapes()?
        .into_iter()
        .map(|(name, ttl, _)| (name, ttl))
        .collect())
}

impl EpisodeContext {
    /// Capture at request admission, releasing the ROOT reader before queuing.
    pub fn from_root(root: &Store) -> Result<Self> {
        Ok(Self {
            shapes: registry(root)?,
            config: root.embedding_config().clone(),
            provider: root.embedding_provider(),
        })
    }

    // Other graph-set operations have no embedding drain. Restore their
    // settings and discard leftover work even on refusal or unwind.
    fn with_embedding<T>(
        &self,
        store: &mut Store,
        work: impl FnOnce(&mut Store) -> Result<T>,
    ) -> Result<T> {
        struct Restore<'a> {
            store: &'a mut Store,
            config: EmbeddingConfig,
            provider: Option<Arc<dyn EmbeddingProvider>>,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.store.pending_embed = None;
                std::mem::swap(&mut self.store.embedding_config, &mut self.config);
                self.store.embedding_provider = self.provider.take();
            }
        }
        let guard = Restore {
            config: std::mem::replace(&mut store.embedding_config, self.config.clone()),
            provider: std::mem::replace(&mut store.embedding_provider, self.provider.clone()),
            store,
        };
        work(guard.store)
    }
}

impl GraphSetOwner {
    /// Resolve and persist in this file alone. Reuse routed update admission,
    /// but authorize the actual operation as an episode.
    pub fn episode(&self, input: &Value, context: &EpisodeContext) -> Result<Value> {
        let graph = input["graph"]
            .as_str()
            .filter(|g| !g.trim().is_empty())
            .ok_or_else(|| refused("a routed episode requires a named graph"))?;
        let targets = BTreeSet::from([graph.to_owned()]);
        // Keep one mailbox slot through inference. A full queue cannot
        // strand already committed work on re-entry.
        let _admission = self.admit_members(&targets)?;
        crate::episode_profile::waiting_for_writer();
        let (out, pending) = self.write_admitted(
            |store| {
                let _window = crate::episode_profile::writer_window();
                crate::time::check_request_deadline()?;
                crate::transaction_auth::refuse_if_refused()?;
                if registry(store)? != context.shapes {
                    return Err(refused("episode owner shapes differ from ROOT"));
                }
                let id = store
                    .committed_graph_id(graph)?
                    .ok_or_else(|| refused("episode member is no longer committed"))?;
                context.with_embedding(store, |store| {
                    let out = store.with_writer_scope(
                        crate::writer_scope::WriteOperation::Episode,
                        &targets,
                        |store| {
                            store.with_write_reference_graphs(id, &[id], |store| {
                                crate::tool_episode(store, input)
                            })
                        },
                    )?;
                    let work = store
                        .take_deferred_embed()
                        .filter(|_| !crate::writer_scope::is_scoped_request());
                    Ok((out, work))
                })
            },
            Instant::now(),
            &mut OwnerHold::default(),
        )?;

        if let (Some(work), Some(provider)) = (pending, &context.provider) {
            let size = match context.config.embed_batch_size {
                0 => 32,
                n => n,
            };
            let mut vectors = Vec::new();
            for chunk in work.texts().chunks(size) {
                vectors.extend(provider.embed_batch(chunk)?);
            }
            self.write_admitted(
                |store| {
                    context
                        .with_embedding(store, |store| store.apply_deferred_embed(&work, &vectors))
                },
                Instant::now(),
                &mut OwnerHold::default(),
            )?;
        }
        Ok(out)
    }
}
