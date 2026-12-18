//! Layered multi-source 0–1 BFS over asserted ROOT references.
use super::{Result, Snapshot, Store, invalid};
use crate::namespace::{OWL, OWL_SAME_AS, RDF_TYPE, RDFS};
use crate::owl::schema_closure::{Direction, State};
use crate::types::Value::Ref;
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const NODES: usize = 5_000;
const HUB: usize = 150;
const SCANS: usize = 50_000;

type Id = i64;

struct Scope<'a> {
    store: &'a Store,
    at: Option<&'a str>,
    alias: Option<Id>,
    via: BTreeSet<(Id, Direction)>,
    classes: BTreeSet<Id>,
    typed: bool,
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

    fn matches_type(&self, node: Id) -> Result<bool> {
        if !self.typed {
            return Ok(true);
        }
        let Some(ty) = self.store.lookup(RDF_TYPE)? else {
            return Ok(false);
        };
        let mut stmt = self.store.conn.prepare_cached(
            "SELECT v FROM facts WHERE e=?1 AND a=?2 AND g=0 AND op=1
             AND ((?3 IS NULL AND valid_to IS NULL) OR
                (valid_from<=?3 AND (valid_to IS NULL OR valid_to>?3)))",
        )?;
        let mut rows = stmt.query(params![node, ty, self.at])?;
        while let Some(row) = rows.next()? {
            if let Ref(id) = crate::Value::from_bytes(&row.get::<_, Vec<u8>>(0)?)?
                && self.classes.contains(&id)
            {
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

#[derive(Default)]
struct Walk {
    seeds: Vec<(Id, i64)>,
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
    ) -> Result<()> {
        if let Some(&old) = self.distance.get(&step.to) {
            if old < hop {
                return Ok(());
            }
        } else if self.distance.len() == NODES {
            self.skip("node_limit", hop);
            return Ok(());
        } else {
            self.distance.insert(step.to, hop);
            discovered.push(step.to);
        }
        self.arcs
            .entry(from)
            .or_default()
            .insert((scope.store.resolve(step.to)?, step));
        Ok(())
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
        let filter = if aliases { "a=?4" } else { "a<>?4" };
        let live = "g=0 AND op=1 AND ((?3 IS NULL AND valid_to IS NULL) OR
                    (valid_from<=?3 AND (valid_to IS NULL OR valid_to>?3)))";
        let sql = format!(
            "SELECT a,v,NULL FROM facts WHERE e=?1 AND substr(v,1,1)=x'00' AND {filter} AND {live}
                UNION ALL SELECT a,NULL,e FROM facts WHERE v=?2 AND {filter} AND {live}
                ORDER BY 1,2,3"
        );
        let mut statements = Vec::new();
        for _ in nodes {
            crate::time::check_request_deadline()?;
            statements.push(scope.store.conn.prepare_cached(&sql)?);
        }
        let mut cursors = VecDeque::new();
        for (&node, stmt) in nodes.iter().zip(&mut statements) {
            let rows = stmt.query(params![
                node,
                Ref(node).to_bytes(),
                scope.at,
                scope.alias.unwrap_or(-1)
            ])?;
            let guard = !aliases && !self.seeds.iter().any(|&(id, _)| id == node);
            cursors.push_back((node, rows, guard, Vec::<Step>::new()));
        }
        while let Some((from, mut rows, guard, mut pending)) = cursors.pop_front() {
            crate::time::check_request_deadline()?;
            let Some(row) = rows.next()? else {
                for step in pending {
                    if !scope.via.contains(&(step.predicate, step.direction)) {
                        continue;
                    }
                    self.discover(scope, from, step, hop, &mut discovered)?;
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
            let (to, direction) = if let Some(id) = row.get::<_, Option<Id>>(2)? {
                (id, Direction::In)
            } else {
                let Ref(id) = crate::Value::from_bytes(&row.get::<_, Vec<u8>>(1)?)? else {
                    return Err(invalid("invalid reference"));
                };
                (id, Direction::Out)
            };
            let step = Step {
                to,
                direction,
                predicate: row.get(0)?,
            };
            if guard {
                pending.push(step);
                if pending.len() + self.aliases.get(&from).copied().unwrap_or(0) > HUB {
                    self.hubs += 1;
                    self.skip("hub", hop);
                    continue;
                }
            } else if aliases || scope.via.contains(&(step.predicate, direction)) {
                self.discover(scope, from, step, hop, &mut discovered)?;
            }
            cursors.push_back((from, rows, guard, pending));
        }
        Ok(discovered)
    }

    // Among shortest weighted paths, claim in seed rank order, then by
    // number of steps and full IRI sequence, independently of scan order.
    fn predecessors(&mut self) {
        let mut claimed = BTreeSet::new();
        for &(seed, _) in &self.seeds {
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

fn traverse(store: &Store, snapshot: &Snapshot<'_>) -> Result<Walk> {
    let scope = Scope::new(store, snapshot)?;
    let req = &snapshot.plan.request.neighborhood;
    let (seeds, bounded) = store.title_seeds(&req.seed_query, req.seed_limit, snapshot.valid_at)?;
    let mut ring: Vec<_> = seeds.iter().map(|&(id, _)| id).collect();
    let mut result = Walk {
        seeds,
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
    Ok(result)
}

pub(super) fn diagnostics(store: &Store, snapshot: &Snapshot<'_>) -> Result<Value> {
    let walk = traverse(store, snapshot)?;
    let status = if !walk.reasons.is_empty() {
        "partial"
    } else if walk.seeds.is_empty() {
        "no_seeds"
    } else if walk.eligible.is_empty() {
        "no_eligible_entities"
    } else {
        "ok"
    };
    Ok(json!({"neighborhood":{
        "contract":"quipu-neighborhood/v1", "scope":"strict","snapshot_tx":snapshot.snapshot_tx,
        "status":status,"seed_count":walk.seeds.len(),"reached":walk.distance.len(),
        "eligible":walk.eligible.len(),"truncated":!walk.reasons.is_empty(),
        "reasons":walk.reasons,"scanned_edges":walk.scanned,"hubs_not_expanded":walk.hubs,
        "first_incomplete_hop":walk.first_incomplete
    }, "ranking":"unavailable","results":[],"count":0,"context_results":[],"insufficient_context":true}))
}
