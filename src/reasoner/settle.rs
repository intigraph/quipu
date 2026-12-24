//! Bring derived facts in line after the stored rules change.
//!
//! The reactive reasoner answers "a FACT changed, which rules care?". This
//! answers the other question: a RULE changed, which facts care? A new rule
//! derives from the facts already there, a removed rule's derivations go, and
//! the rules reading either are evaluated again.
//!
//! # How long the writer is held
//!
//! Never for the evaluation. Each graph is evaluated on [`StoreAccess::read`]
//! and only the difference is written, at most [`BATCH`] facts per
//! [`StoreAccess::write`], so other writers get their turn in between. Before
//! each batch the premises are checked against the evaluation: if somebody
//! changed one, the graph is evaluated again rather than given stale results.
//!
//! In that time the companion graph is incomplete, so it says so: it carries
//! `quipu:derivationPending "<rule id>"` from before the first batch until
//! after the last one, and an entailment answer over it reports its freshness
//! as unknown. If the work stops halfway the mark stays, and
//! [`RuleChange::pending`] finds what is left.

use std::collections::BTreeSet;

use rusqlite::params;

use super::ast::{Atom, Rule, Term};
use super::evaluate::{World, derive, write_rule_batch};
use super::parse::RuleSet;
use crate::error::Result;
use crate::store::inferred::PLANE_SOURCE;
use crate::store::{Datum, Store};
use crate::types::{Op, Value};

/// Most facts written per writer turn.
pub const BATCH: usize = 1_000;

/// Evaluations of one graph before giving up on premises that keep moving.
const ATTEMPTS: usize = 8;

/// On a companion graph: a rule whose derivations there are incomplete.
pub const DERIVATION_PENDING: &str = "http://quipu.local/graph#derivationPending";

/// How [`settle`] reaches the store. A server lends a pooled reader and takes
/// its writer lock per call; the owner of a store lends the store itself.
pub trait StoreAccess {
    /// Read. Must see every write this value made before.
    fn read<T>(&mut self, f: impl FnOnce(&Store) -> T) -> T;
    /// One turn as the writer, with the rules in force during that turn. They
    /// may change again while a settlement runs, and the later change wins.
    fn write<T>(&mut self, f: impl FnOnce(&mut Store, &RuleSet) -> T) -> T;
}

/// A store nobody else is using.
pub struct Exclusive<'a> {
    /// The store.
    pub store: &'a mut Store,
    /// The rules in force.
    pub rules: &'a RuleSet,
}

impl StoreAccess for Exclusive<'_> {
    fn read<T>(&mut self, f: impl FnOnce(&Store) -> T) -> T {
        f(self.store)
    }
    fn write<T>(&mut self, f: impl FnOnce(&mut Store, &RuleSet) -> T) -> T {
        f(self.store, self.rules)
    }
}

/// What one rule writes: facts of one predicate under one source.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Output {
    rule: String,
    predicate: String,
}

impl Output {
    fn of(rule: &Rule) -> Self {
        Self {
            rule: rule.id.clone(),
            predicate: rule.head.predicate.clone(),
        }
    }

    fn is_in(&self, rules: &RuleSet) -> bool {
        rules.rules.iter().any(|rule| Self::of(rule) == *self)
    }
}

/// The derivations a change of rules leaves to do.
#[derive(Debug)]
pub struct RuleChange {
    /// The rules in force after the change.
    rules: RuleSet,
    /// Rules to evaluate: new, changed, or reading something that changed.
    derive: BTreeSet<usize>,
    /// What no rule writes any more.
    withdraw: BTreeSet<Output>,
}

impl RuleChange {
    /// From one set of rules to the next.
    #[must_use]
    pub fn between(before: &RuleSet, after: RuleSet) -> Self {
        let kept: BTreeSet<Output> = after.rules.iter().map(Output::of).collect();
        let withdraw = before
            .rules
            .iter()
            .map(Output::of)
            .filter(|output| !kept.contains(output))
            .collect();
        let changed = (0..after.rules.len())
            .filter(|&i| !before.rules.contains(&after.rules[i]))
            .collect();
        Self::new(after, changed, withdraw)
    }

    /// Withdraw everything `ids` derived, for rules not in `rules`.
    ///
    /// # Errors
    ///
    /// When an id is still in force, or the store cannot be read.
    pub fn withdrawing(store: &Store, rules: RuleSet, ids: &[String]) -> Result<Self> {
        if let Some(id) = ids
            .iter()
            .find(|id| rules.rules.iter().any(|r| r.id == **id))
        {
            return Err(crate::Error::InvalidValue(format!(
                "rule {id:?} is still stored; remove it through /shapes, which withdraws its facts"
            )));
        }
        let mut withdraw = BTreeSet::new();
        for id in ids {
            for (_, predicate) in derived_places(store, id)? {
                withdraw.insert(Output {
                    rule: id.clone(),
                    predicate: store.resolve(predicate)?,
                });
            }
        }
        Ok(Self::new(rules, BTreeSet::new(), withdraw))
    }

    /// What an interrupted settlement left undone, by its marks.
    ///
    /// # Errors
    ///
    /// When the store cannot be read.
    pub fn pending(store: &Store, rules: RuleSet) -> Result<Self> {
        let ids: BTreeSet<String> = pending_places(store)?
            .into_iter()
            .map(|(_, id)| id)
            .collect();
        let live = |id: &String| rules.rules.iter().any(|r| r.id == *id);
        let (live, gone): (Vec<String>, Vec<String>) = ids.into_iter().partition(live);
        let mut change = Self::withdrawing(store, rules, &gone)?;
        change.derive.extend(
            (0..change.rules.rules.len()).filter(|&i| live.contains(&change.rules.rules[i].id)),
        );
        Ok(change)
    }

    fn new(rules: RuleSet, mut derive: BTreeSet<usize>, withdraw: BTreeSet<Output>) -> Self {
        // Whatever reads a changed output is evaluated again, and so on.
        let mut moved: BTreeSet<&str> = withdraw.iter().map(|o| o.predicate.as_str()).collect();
        loop {
            moved.extend(
                derive
                    .iter()
                    .map(|&i| rules.rules[i].head.predicate.as_str()),
            );
            let before = derive.len();
            derive.extend((0..rules.rules.len()).filter(|&i| {
                let body = &rules.rules[i].body;
                body.iter()
                    .any(|b| moved.contains(b.atom().predicate.as_str()))
            }));
            if derive.len() == before {
                break;
            }
        }
        Self {
            rules,
            derive,
            withdraw,
        }
    }

    /// Nothing to derive and nothing to withdraw?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.derive.is_empty() && self.withdraw.is_empty()
    }

    /// The ids with work to do under the rules now in force. What a later
    /// change superseded is the business of that change's own settlement.
    fn ids(&self, in_force: &RuleSet) -> BTreeSet<&str> {
        let derive = self.derive.iter().map(|&i| &self.rules.rules[i]);
        let withdraw = self.withdraw.iter().filter(|o| !o.is_in(in_force));
        derive
            .filter(|rule| in_force.rules.contains(rule))
            .map(|rule| rule.id.as_str())
            .chain(withdraw.map(|o| o.rule.as_str()))
            .collect()
    }

    /// The premise graphs with something to do: those holding a premise of a
    /// rule to evaluate, a fact one of these rules derived earlier, or a mark
    /// that a superseded settlement left for this one.
    fn graphs(&self, store: &Store) -> Result<BTreeSet<i64>> {
        let mut found = BTreeSet::new();
        let marks = pending_places(store)?;
        for id in self.ids(&self.rules) {
            found.extend(derived_places(store, id)?.into_iter().map(|(g, _)| g));
            found.extend(marks.iter().filter(|(_, m)| m == id).map(|(g, _)| *g));
        }
        let premises: BTreeSet<&str> = self
            .derive
            .iter()
            .flat_map(|&i| self.rules.rules[i].positive_body_predicates())
            .collect();
        let mut stmt = store
            .conn
            .prepare("SELECT DISTINCT g FROM facts WHERE a = ?1 AND op = 1 AND valid_to IS NULL")?;
        for predicate in premises {
            if let Some(attribute) = store.lookup(predicate)? {
                let graphs = stmt.query_map(params![attribute], |row| row.get(0))?;
                for graph in graphs {
                    found.insert(graph?);
                }
            }
        }
        // A graph that takes no writes (frozen, or attached from another
        // store) is out of reach here, as it is for the reactive reasoner.
        Ok(found
            .into_iter()
            .filter(|&graph| store.assert_graph_is_writable(graph).is_ok())
            .filter_map(|graph| store.premise_graph_of(graph).ok())
            .collect())
    }
}

/// `(graph, predicate)` pairs holding a current fact this rule derived.
fn derived_places(store: &Store, rule: &str) -> Result<BTreeSet<(i64, i64)>> {
    // Unary `+` for the same reason as SOURCE_RETRACTION_SQL: drive the join
    // from the source, not from every current fact.
    let mut stmt = store.conn.prepare(
        "SELECT DISTINCT +f.g, +f.a FROM facts f JOIN transactions t ON f.tx = t.id \
         WHERE t.source = ?1 AND f.op = 1 AND f.valid_to IS NULL",
    )?;
    let rows = stmt.query_map(params![format!("reasoner:{rule}")], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// `(companion graph, rule id)` for every [`DERIVATION_PENDING`] mark.
fn pending_places(store: &Store) -> Result<BTreeSet<(i64, String)>> {
    let mut marks = BTreeSet::new();
    let Some(attribute) = store.lookup(DERIVATION_PENDING)? else {
        return Ok(marks);
    };
    let mut stmt = store
        .conn
        .prepare("SELECT g, v FROM facts WHERE a = ?1 AND op = 1 AND valid_to IS NULL")?;
    let mut rows = stmt.query(params![attribute])?;
    while let Some(row) = rows.next()? {
        if let Value::Str(id) = Value::from_bytes(&row.get::<_, Vec<u8>>(1)?)? {
            marks.insert((row.get(0)?, id));
        }
    }
    Ok(marks)
}

impl Store {
    /// The rules whose derivations in this companion graph are incomplete.
    ///
    /// # Errors
    ///
    /// When the store cannot be read.
    pub fn pending_derivations(&self, companion: i64) -> Result<Vec<String>> {
        let marks = pending_places(self)?.into_iter();
        Ok(marks
            .filter(|(graph, _)| *graph == companion)
            .map(|(_, id)| id)
            .collect())
    }

    /// Clear this graph's marks after a full evaluation of the stored rules.
    ///
    /// # Errors
    ///
    /// When the store cannot be written.
    pub fn clear_pending_derivations(&mut self, graph: i64) -> Result<()> {
        let Some(companion) = self.lookup(&self.companion_inferred_iri(graph)?)? else {
            return Ok(());
        };
        let ids = self.pending_derivations(companion)?;
        mark(self, graph, ids.iter().map(String::as_str), Op::Retract)
    }
}

/// Set or clear the marks of `ids` on this graph's companion.
fn mark<'a>(
    store: &mut Store,
    graph: i64,
    ids: impl IntoIterator<Item = &'a str>,
    op: Op,
) -> Result<()> {
    let now = crate::time::now_iso();
    let mut datums = Vec::new();
    for id in ids {
        datums.push(Datum {
            entity: 0,
            attribute: 0,
            value: Value::Str(id.to_owned()),
            valid_from: now.clone(),
            valid_to: None,
            op,
        });
    }
    if datums.is_empty() {
        return Ok(());
    }
    let companion = store.ensure_companion_inferred_graph(graph, &now)?;
    let attribute = store.intern(DERIVATION_PENDING)?;
    for datum in &mut datums {
        (datum.entity, datum.attribute) = (companion, attribute);
    }
    store.transact_to_graph(&datums, &now, Some("quipu"), Some(PLANE_SOURCE), companion)?;
    Ok(())
}

/// What a settlement did.
#[derive(Debug, Default)]
pub struct Settled {
    /// Derived facts asserted.
    pub asserted: usize,
    /// Derived facts retracted.
    pub retracted: usize,
    /// `(graph IRI, reason)` for each graph that is not finished. It keeps its
    /// [`DERIVATION_PENDING`] mark.
    pub unfinished: Vec<(String, String)>,
}

/// Carry out a [`RuleChange`] in every graph it concerns.
///
/// A graph that fails does not stop the others: it is reported in
/// [`Settled::unfinished`].
///
/// # Errors
///
/// When the graphs concerned cannot be listed. Nothing is written then.
pub fn settle(access: &mut impl StoreAccess, change: &RuleChange) -> Result<Settled> {
    let mut done = Settled::default();
    if change.is_empty() {
        return Ok(done);
    }
    let graphs = access.read(|store| change.graphs(store))?;
    let mut marked = Vec::new();
    for graph in graphs {
        // Every mark goes up before any work starts: a graph waiting for its
        // turn is as incomplete as the one being worked on.
        match access.write(|store, rules| mark(store, graph, change.ids(rules), Op::Assert)) {
            Ok(()) => marked.push(graph),
            Err(e) => done.unfinished.push((name(access, graph), e.to_string())),
        }
    }
    for graph in marked {
        let result = withdraw_in(access, change, graph, &mut done)
            .and_then(|()| derive_in(access, change, graph, &mut done))
            .and_then(|()| {
                access.write(|store, rules| mark(store, graph, change.ids(rules), Op::Retract))
            });
        if let Err(e) = result {
            done.unfinished.push((name(access, graph), e.to_string()));
        }
    }
    Ok(done)
}

/// Settle after `store`'s own shape sets changed, for a caller that has the
/// store to itself. `before` holds the rules as they were.
///
/// # Errors
///
/// When the stored rules cannot be read or the graphs cannot be listed.
pub fn settle_stored(store: &mut Store, before: &RuleSet) -> Result<Settled> {
    let rules = store.stored_rules()?.ruleset;
    store.intern_rule_heads(&rules)?;
    let change = RuleChange::between(before, rules.clone());
    let rules = &rules;
    settle(&mut Exclusive { store, rules }, &change)
}

fn name(access: &mut impl StoreAccess, graph: i64) -> String {
    access.read(|store| store.graph_iri_of(graph))
}

/// How one writer turn ended.
enum Turn {
    /// Everything is written.
    Finished,
    /// The batch was full; there is more.
    Continue,
    /// The rules or the premises are no longer the ones evaluated.
    Outdated,
}

/// Write up to one batch of the difference between what the store holds and
/// what each rule derives now.
fn write_batch(
    store: &mut Store,
    derived: &[(&Rule, &BTreeSet<(i64, i64)>)],
    graph: i64,
    done: &mut Settled,
) -> Result<Turn> {
    let now = crate::time::now_iso();
    let companion = store.ensure_companion_inferred_graph(graph, &now)?;
    let mut room = BATCH;
    for (rule, tuples) in derived {
        let wrote = write_rule_batch(store, rule, tuples, &now, graph, companion, room)?;
        done.asserted += wrote.asserted;
        done.retracted += wrote.retracted;
        room = room.saturating_sub(wrote.asserted + wrote.retracted);
        if wrote.more {
            return Ok(Turn::Continue);
        }
    }
    Ok(Turn::Finished)
}

fn withdraw_in(
    access: &mut impl StoreAccess,
    change: &RuleChange,
    graph: i64,
    done: &mut Settled,
) -> Result<()> {
    for output in &change.withdraw {
        // Only its id and head matter: it derives nothing any more.
        let gone = Rule {
            id: output.rule.clone(),
            head: Atom {
                predicate: output.predicate.clone(),
                args: Vec::new(),
            },
            body: Vec::new(),
        };
        while let Turn::Continue = access.write(|store, rules| {
            if output.is_in(rules) {
                return Ok(Turn::Outdated);
            }
            write_batch(store, &[(&gone, &BTreeSet::new())], graph, done)
        })? {}
    }
    Ok(())
}

fn derive_in(
    access: &mut impl StoreAccess,
    change: &RuleChange,
    graph: i64,
    done: &mut Settled,
) -> Result<()> {
    let all = &change.rules.rules;
    let mut indices: Vec<usize> = change.derive.iter().copied().collect();
    for _ in 0..ATTEMPTS {
        if indices.is_empty() {
            return Ok(());
        }
        let (since, world) = access.read(|store| -> Result<_> {
            // The head first: a write landing while the premises load is then
            // later than `since`, and the check before each batch sees it.
            let since = store.transaction_head()?;
            let mut graphs = vec![graph];
            graphs.extend(store.lookup(&store.companion_inferred_iri(graph)?)?);
            let world = World::load(store, &change.rules, &graphs, &indices)?;
            Ok((since, world))
        })?;
        let derived = derive(&change.rules, &indices, world)?.by_rule;
        let derived: Vec<_> = derived.iter().map(|(&i, t)| (&all[i], t)).collect();
        loop {
            let turn = access.write(|store, rules| {
                let evaluated = indices.len();
                indices.retain(|&i| rules.rules.contains(&all[i]));
                if indices.len() != evaluated || premises_moved(store, &derived, graph, since)? {
                    return Ok(Turn::Outdated);
                }
                let turn = write_batch(store, &derived, graph, done)?;
                if matches!(turn, Turn::Finished) {
                    let now = crate::time::now_iso();
                    let companion = store.ensure_companion_inferred_graph(graph, &now)?;
                    store.note_inferred_freshness(companion, since, &now)?;
                }
                Ok::<_, crate::Error>(turn)
            })?;
            match turn {
                Turn::Finished => return Ok(()),
                Turn::Continue => {}
                Turn::Outdated => break,
            }
        }
    }
    Err(crate::Error::Store(format!(
        "its premises changed during each of {ATTEMPTS} evaluations; POST /reason finishes it"
    )))
}

/// Has anyone else written a fact these rules read, after transaction `since`?
///
/// The rules' own output does not count: it is what a settlement writes, and
/// an evaluation never reads the previous output of the rules it evaluates.
fn premises_moved(
    store: &Store,
    derived: &[(&Rule, &BTreeSet<(i64, i64)>)],
    graph: i64,
    since: i64,
) -> Result<bool> {
    let own: BTreeSet<String> = derived
        .iter()
        .map(|(rule, _)| format!("reasoner:{}", rule.id))
        .collect();
    let companion = store.lookup(&store.companion_inferred_iri(graph)?)?;
    // Unary `+` keeps the plan on the transaction range, which is short.
    let mut stmt = store.conn.prepare_cached(
        "SELECT DISTINCT t.source FROM facts f JOIN transactions t ON t.id = f.tx \
         WHERE f.tx > ?1 AND +f.a = ?2 AND (+f.g = ?3 OR +f.g = ?4) \
           AND (?5 IS NULL OR +f.e = ?5) AND (?6 IS NULL OR +f.v = ?6)",
    )?;
    for literal in derived.iter().flat_map(|(rule, _)| &rule.body) {
        let atom = literal.atom();
        let Some(attribute) = store.lookup(&atom.predicate)? else {
            continue;
        };
        let mut pinned = [None, None];
        let mut unknown = false;
        for (slot, term) in pinned.iter_mut().zip(&atom.args) {
            if let Term::Iri(iri) = term {
                *slot = store.lookup(iri)?;
                unknown |= slot.is_none();
            }
        }
        if unknown {
            continue; // No fact can name a constant the store has never seen.
        }
        let [subject, object] = pinned;
        let object = object.map(|id| Value::Ref(id).to_bytes());
        let mut rows = stmt.query(params![since, attribute, graph, companion, subject, object])?;
        while let Some(row) = rows.next()? {
            let source: Option<String> = row.get(0)?;
            if source.is_none_or(|source| !own.contains(&source)) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
#[path = "settle_tests.rs"]
mod tests;
