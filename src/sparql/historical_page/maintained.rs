//! A single lazy or operator-selected view per connection. The indexed transaction
//! can move either way. Read the change interval and replace whole subject
//! partitions from the requested SQLite snapshot, never invert an assertion.
use super::{
    plan::{Plan, restrict},
    *,
};
use std::collections::{BTreeMap, HashMap};

const MAX_ROWS: usize = 1_000_000;
const MAX_BYTES: usize = 128 << 20;
const MAX_CHANGES: usize = 256;

#[derive(Eq, PartialEq, Ord, PartialOrd, Clone)]
enum Atom {
    Number(i64),
    Text(String),
}
type Sort = Vec<Atom>;

#[derive(Default)]
struct Subject {
    member: Option<String>,
    order: Option<Sort>,
    edges: Vec<(i64, Option<String>)>,
    bytes: usize,
}
#[derive(Default)]
struct Counts {
    rows: usize,
    keys: HashMap<String, usize>,
}

#[derive(Default)]
struct Data {
    subjects: HashMap<i64, Subject>,
    members: HashMap<String, usize>,
    ordered: BTreeMap<Sort, i64>,
    targets: HashMap<i64, Counts>,
    types: Vec<bool>,
    bytes: usize,
    rows: usize,
}

pub(crate) struct Index {
    text: String,
    tx: i64,
    plan: Plan,
    data: Data,
    row_cap: Option<usize>,
    hits: u64,
}

fn adjust(map: &mut HashMap<String, usize>, key: &str, add: bool) {
    if add {
        *map.entry(key.to_owned()).or_default() += 1;
    } else if let Some(n) = map.get_mut(key) {
        *n -= 1;
        if *n == 0 {
            map.remove(key);
        }
    }
}

impl Data {
    fn remove(&mut self, id: i64) {
        let Some(row) = self.subjects.remove(&id) else {
            return;
        };
        self.bytes -= row.bytes;
        self.rows -= 1 + row.edges.len();
        if let Some(key) = row.member {
            adjust(&mut self.members, &key, false);
        }
        if let Some(sort) = row.order {
            self.ordered.remove(&sort);
        }
        for (target, key) in row.edges {
            if let Some(count) = self.targets.get_mut(&target) {
                count.rows -= 1;
                if let Some(key) = key {
                    adjust(&mut count.keys, &key, false);
                }
                if count.rows == 0 {
                    self.targets.remove(&target);
                }
            }
        }
    }

    fn insert(&mut self, id: i64, row: Subject) -> Option<()> {
        self.bytes += row.bytes;
        self.rows += 1 + row.edges.len();
        if self.bytes > MAX_BYTES || self.rows > MAX_ROWS {
            return None;
        }
        if let Some(key) = &row.member {
            adjust(&mut self.members, key, true);
        }
        if let Some(sort) = &row.order {
            let types = sort
                .iter()
                .map(|k| matches!(k, Atom::Text(_)))
                .collect::<Vec<_>>();
            if self.types.is_empty() {
                self.types = types;
            } else if types != self.types {
                return None;
            }
            // Leave ties to the evaluator's stable input order.
            if self.ordered.insert(sort.clone(), id).is_some() {
                return None;
            }
        }
        for (target, key) in &row.edges {
            let count = self.targets.entry(*target).or_default();
            count.rows += 1;
            if let Some(key) = key {
                adjust(&mut count.keys, key, true);
            }
        }
        self.subjects.insert(id, row);
        Some(())
    }
}

impl Plan {
    fn project(
        &self,
        store: &Store,
        ctx: &TemporalContext,
        id: Option<i64>,
    ) -> Option<HashMap<i64, Subject>> {
        let node = id
            .map(|id| store.resolve(id))
            .transpose()
            .ok()?
            .map(NamedNode::new_unchecked);
        let eval = |p: &P, s: &Variable| {
            let mut restricted;
            let p = if let Some(n) = &node {
                restricted = p.clone();
                restrict(&mut restricted, s, n);
                &restricted
            } else {
                p
            };
            eval_pattern(store, p, ctx).ok().map(|(rows, _)| rows)
        };
        let mut subjects: HashMap<i64, Subject> = HashMap::new();
        for mut row in eval(&self.members, &self.subject)? {
            let Value::Ref(s) = row.remove(self.subject.as_str())? else {
                return None;
            };
            let Value::Str(key) = row.remove(self.distinct.as_str())? else {
                return None;
            };
            let subject = subjects.entry(s).or_default();
            subject.bytes += key.len();
            if subject.member.replace(key).is_some() {
                return None;
            }
        }
        for row in eval(&self.sorted, &self.subject)? {
            let &Value::Ref(s) = row.get(self.subject.as_str())? else {
                return None;
            };
            let subject = subjects.entry(s).or_default();
            let mut sort = Vec::new();
            for v in &self.order {
                sort.push(match row.get(v.as_str())? {
                    Value::Int(n) => Atom::Number(*n),
                    Value::Str(x) => {
                        subject.bytes += x.len();
                        Atom::Text(x.clone())
                    }
                    _ => return None,
                });
            }
            if subject.order.replace(sort).is_some() {
                return None;
            }
        }
        for mut row in eval(&self.edges, &self.source)? {
            let Value::Ref(s) = row.remove(self.source.as_str())? else {
                return None;
            };
            let Value::Ref(target) = row.remove(self.target.as_str())? else {
                continue;
            };
            let subject = subjects.entry(s).or_default();
            let key = match row.remove(self.key.as_str()) {
                Some(Value::Str(x)) => {
                    subject.bytes += x.len();
                    Some(x)
                }
                None => None,
                _ => return None,
            };
            subject.edges.push((target, key));
        }
        if let Some(id) = id
            && subjects.keys().any(|k| *k != id)
        {
            return None;
        }
        Some(subjects)
    }
}

impl Index {
    fn build(
        store: &Store,
        text: &str,
        ctx: &TemporalContext,
        tx: i64,
        mut plan: Plan,
    ) -> Option<Self> {
        plan.freeze_lookups(store, ctx)?;
        let mut data = Data::default();
        for (id, row) in plan.project(store, ctx, None)? {
            data.insert(id, row)?;
        }
        Some(Index {
            text: text.into(),
            tx,
            plan,
            data,
            row_cap: ctx.row_cap,
            hits: 0,
        })
    }

    fn advance(&mut self, store: &Store, ctx: &TemporalContext, tx: i64) -> Option<()> {
        if tx == self.tx {
            return Some(());
        }
        // Each assertion and closure has an immutable transaction-log row.
        // Refuse a long interval before collecting an unbounded set of keys.
        let mut stmt = store
            .conn
            .prepare_cached(
                "SELECT g,e FROM facts INDEXED BY idx_tx WHERE tx>?1 AND tx<=?2 LIMIT ?3",
            )
            .ok()?;
        let mut rows = stmt
            .query([tx.min(self.tx), tx.max(self.tx), MAX_CHANGES as i64 + 1])
            .ok()?;
        let mut changed = HashSet::new();
        for i in 0..=MAX_CHANGES {
            let Some(row) = rows.next().ok()? else { break };
            if i == MAX_CHANGES {
                return None;
            }
            let g: i64 = row.get(0).ok()?;
            if g == 0 {
                continue;
            }
            let iri = store.resolve(g).ok()?;
            if self.plan.frozen.contains(&iri) {
                return None;
            }
            if self.plan.graphs.contains(&iri) {
                changed.insert(row.get::<_, i64>(1).ok()?);
            }
        }
        for &id in &changed {
            self.data.remove(id);
        }
        for id in changed {
            for (s, row) in self.plan.project(store, ctx, Some(id))? {
                self.data.insert(s, row)?;
            }
        }
        self.tx = tx;
        Some(())
    }

    fn apply(&self, store: &Store, ctx: &TemporalContext, p: &mut P) -> Option<()> {
        let number = |n: usize| Some(GroundTerm::Literal(Literal::from(n as i64)));
        visit(p, &mut |node, vars, ordered| {
            let mut bindings = vec![];
            if ordered {
                for &id in self.data.ordered.values().take(self.plan.limit) {
                    let term = Some(GroundTerm::NamedNode(NamedNode::new_unchecked(
                        store.resolve(id)?,
                    )));
                    if let Some(count) = self.data.targets.get(&id) {
                        bindings.push(vec![term, number(count.keys.len())]);
                    } else {
                        // No contributing edge: preserve optional and unbound
                        // expressions by running this one group verbatim.
                        let mut single = node.clone();
                        let Some(slice) = driver(&mut single) else {
                            return Ok(false);
                        };
                        *slice = P::Values {
                            variables: vec![vars[0].clone()],
                            bindings: vec![vec![term.clone()]],
                        };
                        let (rows, _) = eval_pattern(store, &single, ctx)?;
                        if rows.is_empty() {
                            continue;
                        }
                        let Some(&Value::Int(n)) = rows[0].get(vars[1].as_str()) else {
                            return Ok(false);
                        };
                        bindings.push(vec![term, Some(GroundTerm::Literal(Literal::from(n)))]);
                    }
                }
            } else {
                bindings.push(vec![number(self.data.members.len())]);
            }
            *node = P::Values {
                variables: vars.to_vec(),
                bindings,
            };
            Ok(true)
        })
        .ok()?
        .then_some(())
    }
}

impl Store {
    /// Install one bounded index for a fixed pinned SELECT at the current head.
    /// False leaves ordinary evaluation selected. No persistent schema changes.
    pub fn install_historical_page(&self, text: &str) -> Result<bool> {
        self.page_index.replace(None);
        if self.has_attachments() || !self.conn.is_autocommit() || text.len() > 65536 {
            return Ok(false);
        }
        let index = self.query_snapshot(|tx| {
            let ctx = TemporalContext {
                as_of_tx: Some(tx),
                ..Default::default()
            };
            super::super::read_snapshot::with_query(self, text, &ctx, |mut parsed, ctx, _| {
                Ok((|| {
                    let Query::Select {
                        pattern,
                        dataset: None,
                        ..
                    } = &mut parsed
                    else {
                        return None;
                    };
                    Index::build(self, text, ctx, tx, Plan::parse(pattern)?)
                })())
            })
        })??;
        let ok = index.is_some();
        self.page_index.replace(index);
        Ok(ok)
    }

    /// Number of indexed evaluations since the current view was installed.
    pub fn historical_page_hits(&self) -> u64 {
        self.page_index.borrow().as_ref().map_or(0, |i| i.hits)
    }
}

pub(crate) fn rewrite(store: &Store, text: &str, ctx: &TemporalContext, parsed: &mut Query) {
    let (
        Some(tx),
        Query::Select {
            pattern,
            dataset: None,
            ..
        },
    ) = (ctx.as_of_tx, parsed)
    else {
        return;
    };
    if ctx.graph != super::super::GraphScope::default()
        || ctx.named_dataset.is_some()
        || ctx.graph_candidates.is_some()
        || ctx.row_limit.is_some()
        || ctx.order_limit.is_some()
        || ctx.string_narrows.is_some()
        || ctx.entails_rdfs
        || ctx.valid_at.is_some()
        || ctx.materialization_cap.is_some()
        || store.has_attachments()
    {
        return;
    }
    let Ok(mut slot) = store.page_index.try_borrow_mut() else {
        return;
    };
    if tx <= 0 || text.len() > 65536 {
        return;
    }
    // Other requests cannot evict a working projection, including one
    // selected explicitly at startup.
    let plan = match slot.as_ref() {
        Some(i) if i.text.trim_end() != text.trim_end() || i.row_cap != ctx.row_cap => return,
        Some(_) => None,
        None => {
            let Some(plan) = Plan::parse(pattern) else {
                return;
            };
            Some(plan)
        }
    };
    // Pin SQLite before checking transaction state. Caller-owned writes
    // might roll back and reuse the transaction ID.
    let Ok(head) = store.latest_tx_id() else {
        return;
    };
    if tx > head
        || !matches!(
            store.conn.transaction_state(Some(rusqlite::MAIN_DB)),
            Ok(rusqlite::TransactionState::Read)
        )
    {
        return;
    }
    if let Some(plan) = plan {
        // Build at the requested cut under the original query budget.
        *slot = Index::build(store, text, ctx, tx, plan);
    }
    let Some(index) = slot.as_mut() else { return };
    if index.tx > head {
        *slot = None;
        return;
    }
    let mut candidate = pattern.clone();
    if index.advance(store, ctx, tx).is_none() {
        *slot = None;
    } else if index.apply(store, ctx, &mut candidate).is_some() {
        *pattern = candidate;
        index.hits += 1;
    }
}
