//! Episode-scoped retraction, written in the graph that owns each fact.
//!
//! An episode source can write into ROOT and into any number of named graphs.
//! A retraction only closes a fact in the graph it is written to, so the
//! episode's facts are planned and retracted graph by graph: one retraction
//! transaction per owning graph, all inside one savepoint, so a refusal in any
//! graph leaves every graph unchanged.
//!
//! A graph that moved to its own owner file is out of that savepoint's reach:
//! this file holds a frozen copy, and no write spans two files. The retraction
//! therefore refuses, before it writes anything, when the episode still has
//! facts in a moved graph, and names every moved graph nobody could read.

use rusqlite::params;

use crate::error::Result;
use crate::types::{Fact, Op};

use super::Datum;
use super::Store;
use super::ops::SOURCE_RETRACTION_SQL;
use super::retraction::{
    GraphRetraction, IdentityOrphan, OrphanPolicy, OwnerEpisodeFacts, RetractEpisodeOutcome,
};

const SAVEPOINT: &str = "quipu_retract_episode";

/// What retracting one graph's share of an episode will do.
struct GraphPlan {
    graph: i64,
    retracted: Vec<Fact>,
    preserved: Vec<Fact>,
    datums: Vec<Datum>,
}

impl Store {
    /// [`retract_episode`](Store::retract_episode) with an explicit ghost-node
    /// policy and a full report of what the retraction did to node identity.
    ///
    /// Episode scope alone is *not* attribute-aware: `rdfs:label` and `rdf:type`
    /// are ordinary facts, so retracting the episode that declared a node's
    /// identity strips its name and type while edges asserted by OTHER episodes
    /// survive — leaving a node that answers predicate queries but is invisible
    /// to every label scan and type query the read path uses. See
    /// [`OrphanPolicy`] for the three contracts and which one is the default.
    ///
    /// **Owning graph.** Each fact is retracted in the graph its episode
    /// transaction wrote it to, and identity orphans are judged within that
    /// graph. Every graph's shapes are checked before anything is written, and
    /// the per-graph writes share one savepoint: a refusal in any graph (shape,
    /// graph writability or authority) leaves all graphs unchanged.
    ///
    /// Whatever the policy, the outcome names the affected entities: the API can
    /// no longer return an identical `{"retracted": N}` for a clean cleanup and
    /// a mutilation.
    ///
    /// **Moved graphs.** This store alone cannot read the owner file of a moved
    /// graph. Facts in its frozen copy refuse the call; otherwise the outcome
    /// lists the graph in
    /// [`moved_graphs`](RetractEpisodeOutcome::moved_graphs). A caller that can
    /// read the owners uses
    /// [`retract_episode_with_owners`](Store::retract_episode_with_owners).
    ///
    /// # Errors
    /// [`Error::GraphMoved`](crate::Error::GraphMoved) as described above, and
    /// every refusal of an ordinary retraction.
    pub fn retract_episode_with_policy(
        &mut self,
        episode_name: &str,
        timestamp: &str,
        actor: Option<&str>,
        policy: OrphanPolicy,
    ) -> Result<RetractEpisodeOutcome> {
        let unread = OwnerEpisodeFacts::new();
        self.retract_episode_with_owners(episode_name, timestamp, actor, policy, &unread)
    }

    /// [`retract_episode_with_policy`](Store::retract_episode_with_policy) for
    /// a caller that has read the owner files of moved graphs. `owners` is the
    /// present state of those graphs, so their frozen copies here are ignored.
    ///
    /// # Errors
    /// [`Error::GraphMoved`](crate::Error::GraphMoved), with nothing written,
    /// when an owner still has facts of this episode or the frozen copy of a
    /// graph absent from `owners` does.
    pub fn retract_episode_with_owners(
        &mut self,
        episode_name: &str,
        timestamp: &str,
        actor: Option<&str>,
        policy: OrphanPolicy,
        owners: &OwnerEpisodeFacts,
    ) -> Result<RetractEpisodeOutcome> {
        let source_tag = format!("episode:{episode_name}");
        let moved = crate::moved_graphs::all(self)?;
        let mut held = owners.clone();
        held.retain(|_, facts| *facts > 0);
        let moved_graphs: Vec<String> = moved
            .iter()
            .filter(|graph| !owners.contains_key(*graph))
            .cloned()
            .collect();
        let noop = |retracted, preserved_identity, orphans| RetractEpisodeOutcome {
            tx_id: crate::episode::NOOP_TX,
            retracted,
            graphs: Vec::new(),
            preserved_identity,
            orphans,
            policy,
            moved_graphs: moved_graphs.clone(),
        };

        // Selection is per owning graph: a fact is in scope only if its own
        // owning tx (or a live co-owner claim) carried the episode source tag.
        let mut selected = Vec::new();
        for graph in self.episode_source_graphs(&source_tag)? {
            let name = self.graph_iri_of(graph);
            let frozen = moved.contains(&name);
            if frozen && owners.contains_key(&name) {
                continue;
            }
            let facts = self.episode_facts_in(&source_tag, graph)?;
            if facts.is_empty() {
                continue;
            }
            if frozen {
                held.insert(name, facts.len());
                continue;
            }
            let orphans = self.identity_orphans(&facts, &source_tag, graph)?;
            selected.push((graph, facts, orphans));
        }
        crate::moved_graphs::refuse_episode(episode_name, &held)?;
        if selected.is_empty() {
            return Ok(noop(Vec::new(), Vec::new(), Vec::new()));
        }
        let orphans: Vec<IdentityOrphan> = selected
            .iter()
            .flat_map(|(_, _, o)| o.iter().cloned())
            .collect();

        if policy == OrphanPolicy::Refuse && !orphans.is_empty() {
            return Err(self.orphan_refusal(episode_name, &orphans));
        }

        let plans: Vec<GraphPlan> = selected
            .into_iter()
            .map(|(graph, facts, orphans)| self.plan_graph(graph, facts, &orphans, policy))
            .collect::<Result<_>>()?;
        let preserved_identity: Vec<Fact> =
            plans.iter().flat_map(|p| p.preserved.clone()).collect();
        if plans.iter().all(|p| p.retracted.is_empty()) {
            return Ok(noop(Vec::new(), preserved_identity, orphans));
        }

        // Stamp the retraction tx with a distinct source so it is traceable and
        // never re-selected as one of the episode's own assertions.
        let tag = format!("retract-episode:{episode_name}");
        // Refuse, naming the nodes, if what is left of a node still
        // typed by another writer misses a value a reject shape requires. Every
        // graph is judged before any graph is written.
        for plan in plans.iter().filter(|p| !p.datums.is_empty()) {
            self.enforce_retraction_shapes(
                &plan.datums,
                plan.graph,
                Some(&source_tag),
                actor,
                Some(&tag),
            )?;
        }
        let graphs = self.write_graph_plans(&plans, timestamp, actor, &tag, &source_tag)?;
        Ok(RetractEpisodeOutcome {
            tx_id: graphs.last().map_or(crate::episode::NOOP_TX, |g| g.tx_id),
            retracted: plans.into_iter().flat_map(|p| p.retracted).collect(),
            graphs,
            preserved_identity,
            orphans,
            policy,
            moved_graphs,
        })
    }

    /// The number of current facts `episode_name` holds in each graph of this
    /// file: what retracting it would select. Graphs without one are absent.
    pub fn episode_fact_counts(&self, episode_name: &str) -> Result<OwnerEpisodeFacts> {
        let source_tag = format!("episode:{episode_name}");
        let mut counts = OwnerEpisodeFacts::new();
        for graph in self.episode_source_graphs(&source_tag)? {
            let facts = self.episode_facts_in(&source_tag, graph)?.len();
            if facts > 0 {
                counts.insert(self.graph_iri_of(graph), facts);
            }
        }
        Ok(counts)
    }

    /// Current facts and live co-owner claims of `source_tag` in `graph`.
    fn episode_facts_in(&self, source_tag: &str, graph: i64) -> Result<Vec<Fact>> {
        let mut stmt = self.conn.prepare(SOURCE_RETRACTION_SQL)?;
        let mut facts = Self::collect_facts(&mut stmt, params![source_tag, graph])?;
        facts.extend(self.co_owned_facts(source_tag, Some(graph))?);
        Ok(facts)
    }

    /// Graphs holding live facts or co-owner claims of `source_tag`, ROOT first.
    fn episode_source_graphs(&self, source_tag: &str) -> Result<Vec<i64>> {
        let mut graphs = std::collections::BTreeSet::new();
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT f.g FROM facts f JOIN transactions t ON f.tx = t.id \
             WHERE t.source = ?1 AND f.op = 1 AND f.valid_to IS NULL",
        )?;
        for g in stmt.query_map(params![source_tag], |r| r.get::<_, i64>(0))? {
            graphs.insert(g?);
        }
        for graph in self.co_owned_graphs(source_tag)? {
            graphs.insert(graph);
        }
        Ok(graphs.into_iter().collect())
    }

    /// Split one graph's selected facts into what is retracted and what
    /// `Preserve` keeps alive as identity.
    fn plan_graph(
        &self,
        graph: i64,
        facts: Vec<Fact>,
        orphans: &[IdentityOrphan],
        policy: OrphanPolicy,
    ) -> Result<GraphPlan> {
        // Under Preserve, identity facts for at-risk entities stay ACTIVE: a
        // node that survives the retraction keeps its name and type. A node with
        // no surviving references is not at risk and is removed whole.
        let preserved: Vec<Fact> = if policy == OrphanPolicy::Preserve {
            let (label_id, type_id) = self.identity_predicate_ids()?;
            facts
                .iter()
                .filter(|f| {
                    orphans.iter().any(|o| {
                        o.entity == f.entity
                            && ((o.lost_label && Some(f.attribute) == label_id)
                                || (o.lost_type && Some(f.attribute) == type_id))
                    })
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let retracted: Vec<Fact> = facts
            .into_iter()
            .filter(|f| {
                !preserved.iter().any(|p| {
                    p.entity == f.entity && p.attribute == f.attribute && p.value == f.value
                })
            })
            .collect();
        let datums = retracted
            .iter()
            .map(|f| Datum {
                entity: f.entity,
                attribute: f.attribute,
                value: f.value.clone(),
                valid_from: f.valid_from.clone(),
                valid_to: None,
                op: Op::Retract,
            })
            .collect();
        Ok(GraphPlan {
            graph,
            retracted,
            preserved,
            datums,
        })
    }

    /// Write every graph's retraction under one savepoint, so a refusal in a
    /// later graph also discards the earlier graphs' retractions.
    fn write_graph_plans(
        &mut self,
        plans: &[GraphPlan],
        timestamp: &str,
        actor: Option<&str>,
        tag: &str,
        source_tag: &str,
    ) -> Result<Vec<GraphRetraction>> {
        self.ensure_ownership_writable()?;
        self.conn.execute_batch(&format!("SAVEPOINT {SAVEPOINT}"))?;
        let mut written = Vec::new();
        for plan in plans.iter().filter(|p| !p.datums.is_empty()) {
            match self.transact_to_graph_scoped(
                &plan.datums,
                timestamp,
                actor,
                Some(tag),
                plan.graph,
                Some(source_tag),
            ) {
                Ok(tx_id) => written.push(GraphRetraction {
                    graph: plan.graph,
                    tx_id,
                    retracted: plan.retracted.len(),
                }),
                Err(error) => {
                    super::release::rollback_release(&self.conn, SAVEPOINT)?;
                    self.read_model.borrow_mut().clear();
                    return Err(error);
                }
            }
        }
        super::release::release(&self.conn, SAVEPOINT)?;
        Ok(written)
    }

    fn orphan_refusal(&self, episode_name: &str, orphans: &[IdentityOrphan]) -> crate::Error {
        let mut names: Vec<String> = orphans
            .iter()
            .map(|o| {
                let iri = self
                    .resolve(o.entity)
                    .unwrap_or_else(|_| o.entity.to_string());
                let missing = match (o.lost_label, o.lost_type) {
                    (true, true) => "rdfs:label + rdf:type",
                    (true, false) => "rdfs:label",
                    _ => "rdf:type",
                };
                if o.graph == crate::schema::ROOT_GRAPH {
                    format!("{iri} (loses {missing})")
                } else {
                    let graph = self.graph_iri_of(o.graph);
                    format!("{iri} in <{graph}> (loses {missing})")
                }
            })
            .collect();
        names.sort();
        crate::error::Error::InvalidValue(format!(
            "retracting episode '{episode_name}' would orphan the identity of {} node(s) that \
             keep surviving references — they would become unlabelled/untyped ghosts, \
             invisible to label scans and rdf:type queries: {}. Re-run with \
             on_orphan=preserve to keep their identity, or on_orphan=allow to accept the \
             ghosts (and re-post identity yourself).",
            orphans.len(),
            names.join(", ")
        ))
    }
}
