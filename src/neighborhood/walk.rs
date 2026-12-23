//! Layered multi-source 0–1 BFS over asserted ROOT references.
use super::{Phase, Result, Snapshot, Store, invalid, phase};
use crate::namespace::{OWL, OWL_SAME_AS, RDF_TYPE, RDFS};
use crate::owl::schema_closure::{Direction, State};
use crate::types::Value::Ref;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod evidence;
const NODES: usize = 5_000;
pub(super) const HUB: usize = 150;
const SCANS: usize = 50_000;

type Id = i64;

struct Scope<'a> {
    store: &'a Store,
    at: Option<&'a str>,
    alias: Option<Id>,
    via: BTreeSet<(Id, Direction)>,
    classes: BTreeSet<Id>,
    typed: bool,
    type_assertions: BTreeMap<Id, Id>,
}

impl<'a> Scope<'a> {
    fn new(store: &'a Store, snapshot: &Snapshot<'a>) -> Result<Self> {
        let mut scope = Self {
            store,
            at: snapshot.valid_at,
            alias: store.lookup(OWL_SAME_AS)?,
            via: BTreeSet::new(),
            classes: BTreeSet::new(),
            typed: false,
            type_assertions: BTreeMap::new(),
        };
        for state in snapshot.closure.states() {
            match state {
                State::Class(iri) => {
                    scope.typed = true;
                    if let Some(id) = store.lookup(iri)? {
                        scope.classes.insert(id);
                    }
                }
                State::Predicate(iri, dir) => {
                    if iri == RDF_TYPE || iri.starts_with(RDFS) || iri.starts_with(OWL) {
                        return Err(invalid(
                            "type, identity and schema predicates cannot be via",
                        ));
                    }
                    if let Some(id) = store.lookup(iri)? {
                        scope.via.insert((id, dir));
                    }
                }
            }
        }
        Ok(scope)
    }

    fn matches_type(&mut self, node: Id) -> Result<bool> {
        if !self.typed {
            return Ok(true);
        }
        let Some(ty) = self.store.lookup(RDF_TYPE)? else {
            return Ok(false);
        };
        let mut stmt = self.store.conn.prepare_cached(
            "SELECT v,rowid FROM facts WHERE e=?1 AND a=?2 AND g=0 AND op=1
             AND ((?3 IS NULL AND valid_to IS NULL) OR
                (valid_from<=?3 AND (valid_to IS NULL OR valid_to>?3)))",
        )?;
        let mut rows = stmt.query(params![node, ty, self.at])?;
        while let Some(row) = rows.next()? {
            if let Ref(id) = crate::Value::from_bytes(&row.get::<_, Vec<u8>>(0)?)?
                && self.classes.contains(&id)
            {
                self.type_assertions.insert(node, row.get(1)?);
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Step {
    to: Id,
    predicate: Id,
    direction: Direction,
}

// Resume each adjacency scan by its EAV or VAE index key. Two shared
// statements suffice even when the active ring contains thousands of nodes.
struct Cursor {
    from: Id,
    direction: Direction,
    predicate: Id,
    last: Id,
    pending: Option<Vec<Step>>,
}

impl Cursor {
    fn next(
        &mut self,
        scope: &Scope<'_>,
        out: &mut rusqlite::Statement<'_>,
        incoming: &mut rusqlite::Statement<'_>,
    ) -> Result<Option<Step>> {
        if self.direction == Direction::Out {
            let row = out
                .query_row(
                    params![
                        self.from,
                        self.predicate,
                        Ref(self.last).to_bytes(),
                        scope.alias.unwrap_or(-1),
                        scope.at
                    ],
                    |row| Ok((row.get(0)?, row.get::<_, Vec<u8>>(1)?)),
                )
                .optional()?;
            if let Some((predicate, bytes)) = row {
                let Ref(to) = crate::Value::from_bytes(&bytes)? else {
                    return Err(invalid("invalid reference"));
                };
                return Ok(Some(self.advance(predicate, to)));
            }
            self.direction = Direction::In;
            self.predicate = 0;
            self.last = 0;
        }
        let row = incoming
            .query_row(
                params![
                    Ref(self.from).to_bytes(),
                    self.predicate,
                    self.last,
                    scope.alias.unwrap_or(-1),
                    scope.at
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(row.map(|(predicate, to)| self.advance(predicate, to)))
    }

    fn advance(&mut self, predicate: Id, to: Id) -> Step {
        self.predicate = predicate;
        self.last = to;
        Step {
            to,
            predicate,
            direction: self.direction,
        }
    }
}

#[derive(Default)]
struct Walk {
    types: BTreeMap<Id, Id>,
    seed_cutoff: bool,
    node_limit: usize,
    seed_hits: Vec<(Id, i64)>,
    distance: BTreeMap<Id, usize>,
    parent: BTreeMap<Id, (Id, Step)>,
    eligible: BTreeSet<Id>,
    scanned: usize,
    hubs: usize,
    reasons: BTreeSet<&'static str>,
    first_incomplete: Option<usize>,
    aliases: BTreeMap<Id, usize>,
    arcs: BTreeMap<Id, BTreeSet<(String, Step)>>,
}

impl Walk {
    fn skip(&mut self, reason: &'static str, hop: usize) {
        self.reasons.insert(reason);
        self.first_incomplete = Some(self.first_incomplete.map_or(hop, |old| old.min(hop)));
    }

    fn discover(
        &mut self,
        scope: &Scope<'_>,
        from: Id,
        step: Step,
        hop: usize,
        discovered: &mut Vec<Id>,
    ) -> Result<bool> {
        let previous = self.distance.get(&step.to).copied();
        if let Some(old) = previous {
            if old < hop {
                return Ok(false);
            }
        } else if self.distance.len() == self.node_limit {
            self.skip("node_limit", hop);
            return Ok(false);
        } else {
            self.distance.insert(step.to, hop);
            discovered.push(step.to);
        }
        self.arcs
            .entry(from)
            .or_default()
            .insert((scope.store.resolve(step.to)?, step));
        Ok(previous.is_none())
    }

    // One row per active cursor per round. Buffer ordinary non-seed edges
    // until the degree is known. Hub probes consume the same scan budget.
    fn expand(
        &mut self,
        scope: &Scope<'_>,
        nodes: &[Id],
        hop: usize,
        aliases: bool,
    ) -> Result<Vec<Id>> {
        let mut discovered = Vec::new();
        if aliases && scope.alias.is_none() {
            return Ok(discovered);
        }
        let filter = if aliases { "=" } else { "<>" };
        let condition = format!(
            "g=0 AND op=1 AND a{filter}?4 AND
             ((?5 IS NULL AND valid_to IS NULL) OR
              (valid_from<=?5 AND (valid_to IS NULL OR valid_to>?5)))"
        );
        let mut out = scope.store.conn.prepare_cached(&format!(
            "SELECT a,v FROM facts WHERE e=?1 AND (a,v)>(?2,?3)
             AND substr(v,1,1)=x'00' AND {condition} ORDER BY a,v LIMIT 1"
        ))?;
        let mut incoming = scope.store.conn.prepare_cached(&format!(
            "SELECT a,e FROM facts WHERE v=?1 AND (a,e)>(?2,?3)
             AND {condition} ORDER BY a,e LIMIT 1"
        ))?;
        let mut cursors: VecDeque<_> = nodes
            .iter()
            .map(|&from| {
                let guard = !aliases && !self.seed_hits.iter().any(|&(id, _)| id == from);
                Cursor {
                    from,
                    direction: Direction::Out,
                    predicate: 0,
                    last: 0,
                    pending: guard.then(Vec::new),
                }
            })
            .enumerate()
            .collect();
        // Keep ring order even when shorter scans finish first. Seeds can
        // share a ring with guarded aliases, so defer their ordinary edges too.
        let mut ready = vec![Vec::new(); nodes.len()];
        while let Some((index, mut cursor)) = cursors.pop_front() {
            crate::time::check_request_deadline()?;
            let from = cursor.from;
            let Some(step) = cursor.next(scope, &mut out, &mut incoming)? else {
                if let Some(mut pending) = cursor.pending {
                    pending.retain(|step| scope.via.contains(&(step.predicate, step.direction)));
                    ready[index] = pending;
                }
                continue;
            };
            if self.scanned == SCANS {
                self.skip("edge_limit", hop);
                break;
            }
            self.scanned += 1;
            if aliases {
                *self.aliases.entry(from).or_default() += 1;
            }
            if let Some(pending) = &mut cursor.pending {
                pending.push(step);
                if pending.len() + self.aliases.get(&from).copied().unwrap_or(0) > HUB {
                    self.hubs += 1;
                    self.skip("hub", hop);
                    continue;
                }
            } else if aliases || scope.via.contains(&(step.predicate, step.direction)) {
                ready[index].push(step);
            }
            cursors.push_back((index, cursor));
        }

        // At each BFS distance, while budget remains, every non-hub cursor
        // with an unreached target admits one new node per round in stable
        // order. Reached targets never spend a turn, but equal-distance
        // arcs still participate in predecessor tie-breaking.
        let mut turns: VecDeque<_> = nodes
            .iter()
            .copied()
            .zip(ready)
            .filter(|(_, steps)| !steps.is_empty())
            .map(|(from, steps)| (from, steps.into_iter()))
            .collect();
        while let Some((from, mut steps)) = turns.pop_front() {
            while let Some(step) = steps.next() {
                crate::time::check_request_deadline()?;
                if self.discover(scope, from, step, hop, &mut discovered)? {
                    turns.push_back((from, steps));
                    break;
                }
            }
        }
        Ok(discovered)
    }

    // Among shortest weighted paths, claim in seed rank order, then by
    // number of steps and full IRI sequence, independently of scan order.
    fn predecessors(&mut self) {
        let mut claimed = BTreeSet::new();
        for &(seed, _) in &self.seed_hits {
            if !claimed.insert(seed) {
                continue;
            }
            let mut queue = VecDeque::from([seed]);
            while let Some(from) = queue.pop_front() {
                for (_, step) in self.arcs.get(&from).into_iter().flatten() {
                    if claimed.insert(step.to) {
                        self.parent.insert(step.to, (from, *step));
                        queue.push_back(step.to);
                    }
                }
            }
        }
    }
}

fn traverse(store: &Store, snapshot: &Snapshot<'_>, node_limit: usize) -> Result<Walk> {
    let mut scope = Scope::new(store, snapshot)?;
    let req = &snapshot.plan.request.neighborhood;
    let seed_timer = phase(Phase::SeedDiscovery);
    let (mut seed_hits, bounded) =
        store.title_seed_hits(&req.seed_query, req.seed_limit + 1, snapshot.valid_at)?;
    let seed_cutoff = seed_hits.len() > req.seed_limit;
    seed_hits.truncate(req.seed_limit);
    drop(seed_timer);
    let _walk = phase(Phase::Walk);
    let mut ring: Vec<_> = seed_hits.iter().map(|&(id, _)| id).collect();
    let mut result = Walk {
        node_limit,
        seed_cutoff,
        seed_hits,
        ..Walk::default()
    };
    if bounded {
        result.skip("lexical_guard", 0);
    }
    result.distance.extend(ring.iter().map(|&id| (id, 0)));
    for hop in 0..=req.max_hops {
        // Exhaust the zero-cost front, including the outermost ring.
        let mut start = 0;
        while start < ring.len() && !result.reasons.contains("edge_limit") {
            let more = result.expand(&scope, &ring[start..], hop, true)?;
            start = ring.len();
            ring.extend(more);
        }
        if hop == req.max_hops || ring.is_empty() || result.reasons.contains("edge_limit") {
            break;
        }
        ring = result.expand(&scope, &ring, hop + 1, false)?;
    }
    result.predecessors();
    for (&node, &distance) in &result.distance {
        crate::time::check_request_deadline()?;
        if (req.include_seeds || distance > 0) && scope.matches_type(node)? {
            result.eligible.insert(node);
        }
    }
    result.types = scope.type_assertions;
    Ok(result)
}

#[cfg(test)]
pub(super) fn bounded_walk(
    store: &Store,
    snapshot: &Snapshot<'_>,
    limit: usize,
) -> Result<(BTreeMap<Id, usize>, BTreeSet<Id>, usize)> {
    let walk = traverse(store, snapshot, limit)?;
    Ok((walk.distance, walk.eligible, walk.hubs))
}

pub(super) fn diagnostics(store: &Store, snapshot: &Snapshot<'_>) -> Result<Value> {
    let walk = traverse(store, snapshot, NODES)?;
    let ranking = phase(Phase::ScopedRanking);
    let ranked = super::rank::rank(store, snapshot, &walk.eligible)?;
    drop(ranking);
    let _admission = phase(Phase::EvidenceAdmission);
    let partial = !walk.reasons.is_empty() || ranked.bound.is_some();
    let status = if partial {
        "partial"
    } else if walk.seed_hits.is_empty() {
        "no_seeds"
    } else if walk.eligible.is_empty() {
        "no_eligible_entities"
    } else {
        "ok"
    };
    let mut response = json!({"neighborhood":{
        "candidate_limit":ranked.limit,"cutoffs":{"seed":walk.seed_cutoff,"lexical":ranked.lexical_cutoff,"vector":ranked.vector_cutoff},
        "contract":"quipu-neighborhood/v1", "scope":"strict","snapshot_tx":snapshot.snapshot_tx,
        "status":status,"seed_count":walk.seed_hits.len(),"reached":walk.distance.len(),
        "eligible":walk.eligible.len(),"truncated":partial,
        "keyword_bound":{"seed":walk.reasons.contains("lexical_guard"),"ranking":ranked.bound},
        "reasons":walk.reasons,"scanned_edges":walk.scanned,"hubs_not_expanded":walk.hubs,
        "first_incomplete_hop":walk.first_incomplete
    }, "ranking":"hybrid","count":ranked.rows.len()});
    evidence::admit(store, snapshot, &walk, ranked.rows, &mut response)?;
    crate::time::check_request_deadline()?;
    Ok(response)
}
