//! Offline model. Inputs are visible, asserted ROOT facts and distinct seeds in
//! keyword rank order. IDs compare in normalized full IRI order.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub type Id = u32;
const NODES: usize = 5_000;
const HUB: usize = 150;
const SCANS: usize = 50_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Predicate {
    SameAs,
    Type,
    Schema(Id),
    Object(Id),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Direction {
    Out,
    In,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Step {
    pub to: Id,
    pub predicate: Predicate,
    pub direction: Direction,
}

#[derive(Default)]
struct Adjacency {
    aliases: BTreeSet<Step>,
    ordinary: BTreeSet<Step>,
}

#[derive(Default)]
pub struct Root {
    edges: BTreeMap<Id, Adjacency>,
    types: BTreeSet<(Id, Id)>,
}

impl Root {
    pub fn assert_fact(&mut self, s: Id, predicate: Predicate, o: Id) {
        if predicate == Predicate::Type {
            self.types.insert((s, o));
        }
        for (from, to, direction) in [(s, o, Direction::Out), (o, s, Direction::In)] {
            let index = self.edges.entry(from).or_default();
            let set = if predicate == Predicate::SameAs {
                &mut index.aliases
            } else {
                &mut index.ordinary
            };
            set.insert(Step {
                to,
                predicate,
                direction,
            });
        }
    }
}

pub struct Request {
    pub seeds: Vec<Id>,
    pub via: BTreeSet<(Predicate, Direction)>,
    pub types: BTreeSet<Id>,
    pub include_seeds: bool,
    pub hops: usize,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    Hub,
    NodeLimit,
    EdgeLimit,
}

#[derive(Default)]
pub struct Walk {
    pub distance: BTreeMap<Id, usize>,
    pub parent: BTreeMap<Id, (Id, Step)>,
    pub eligible: BTreeSet<Id>,
    pub scanned: usize,
    pub hubs: usize,
    pub reasons: BTreeSet<Reason>,
    pub first_incomplete: Option<usize>,
    // Only arcs that could witness a shortest path.
    arcs: BTreeMap<Id, BTreeSet<Step>>,
}

impl Walk {
    pub fn status(&self) -> &'static str {
        if !self.reasons.is_empty() {
            "partial"
        } else if self.distance.is_empty() {
            "no_seeds"
        } else if self.eligible.is_empty() {
            "no_eligible_entities"
        } else {
            "ok"
        }
    }

    fn skip(&mut self, reason: Reason, hop: usize) {
        self.reasons.insert(reason);
        self.first_incomplete = Some(self.first_incomplete.map_or(hop, |old| old.min(hop)));
    }

    // One edge per active cursor per round. A batch of one also gives the
    // second seed a turn before the first can fill the shared node budget.
    fn expand(
        &mut self,
        root: &Root,
        req: &Request,
        nodes: &[Id],
        hop: usize,
        aliases: bool,
    ) -> Vec<Id> {
        let mut cursors = VecDeque::new();
        for &node in nodes {
            let Some(adj) = root.edges.get(&node) else {
                continue;
            };
            let edges = if aliases {
                &adj.aliases
            } else if !req.seeds.contains(&node) && adj.aliases.len() + adj.ordinary.len() > HUB {
                if !adj.ordinary.is_empty() {
                    self.hubs += 1;
                    self.skip(Reason::Hub, hop);
                }
                continue;
            } else {
                &adj.ordinary
            };
            if !edges.is_empty() {
                cursors.push_back((node, edges.iter()));
            }
        }

        let mut discovered = Vec::new();
        while let Some((from, mut edges)) = cursors.pop_front() {
            if self.scanned == SCANS {
                self.skip(Reason::EdgeLimit, hop);
                break;
            }
            let step = *edges.next().unwrap();
            self.scanned += 1;
            if edges.len() > 0 {
                cursors.push_back((from, edges));
            }
            match step.predicate {
                Predicate::SameAs => (),
                Predicate::Object(_) if req.via.contains(&(step.predicate, step.direction)) => (),
                _ => continue,
            }
            if let Some(&old) = self.distance.get(&step.to) {
                if old < hop {
                    continue;
                }
            } else if self.distance.len() == NODES {
                self.skip(Reason::NodeLimit, hop);
                continue;
            } else {
                self.distance.insert(step.to, hop);
                discovered.push(step.to);
            }
            self.arcs.entry(from).or_default().insert(step);
        }
        discovered
    }

    // All retained paths to a node have the same weighted distance. Visit
    // seeds in rank order, then BFS by step count and sorted IRI sequence.
    // Each winner owns its entire subtree, even if a later seed got there
    // first during scanning. No path copies or repeated adjacency reads.
    fn predecessors(&mut self, seeds: &[Id]) {
        let mut claimed = BTreeSet::new();
        for &seed in seeds {
            if !claimed.insert(seed) {
                continue;
            }
            let mut queue = VecDeque::from([seed]);
            while let Some(from) = queue.pop_front() {
                for &step in self.arcs.get(&from).into_iter().flatten() {
                    if claimed.insert(step.to) {
                        self.parent.insert(step.to, (from, step));
                        queue.push_back(step.to);
                    }
                }
            }
        }
    }
}

pub fn walk(root: &Root, req: &Request) -> Walk {
    let mut result = Walk::default();
    let mut ring = req.seeds.clone();
    result.distance.extend(ring.iter().map(|&id| (id, 0)));
    for hop in 0..=req.hops {
        // Layered 0–1 BFS. Exhaust the zero-cost front before admitting
        // any node at the next distance, including at the outer ring.
        let mut start = 0;
        while start < ring.len() {
            let more = result.expand(root, req, &ring[start..], hop, true);
            start = ring.len();
            ring.extend(more);
        }
        if hop == req.hops || ring.is_empty() || result.reasons.contains(&Reason::EdgeLimit) {
            break;
        }
        ring = result.expand(root, req, &ring, hop + 1, false);
    }
    result.predecessors(&req.seeds);
    for (&node, &distance) in &result.distance {
        if (req.include_seeds || distance > 0)
            && (req.types.is_empty()
                || req.types.iter().any(|&ty| root.types.contains(&(node, ty))))
        {
            result.eligible.insert(node);
        }
    }
    result
}
