//! The settlement seen from outside its writer turns: how much each one
//! writes, what readers are told in between, and what happens when somebody
//! else writes or changes the rules between two of them.
use super::*;
use crate::reasoner::{RULE_NS, parse_rules};
use crate::store::inferred::ROOT_INFERRED_GRAPH_IRI;

const EX: &str = "http://ex/";
const TS: &str = "2026-01-01T00:00:00Z";

fn rules(rules: &[(&str, &str, &str)]) -> RuleSet {
    let mut ttl = format!("@prefix rule: <{RULE_NS}> .\n");
    for (id, head, body) in rules {
        ttl += &format!(
            "<{EX}rules/{id}> a rule:Rule ; rule:id \"{id}\" ; rule:head '{head}' ; rule:body '{body}' .\n"
        );
    }
    parse_rules(&ttl, Some(EX)).unwrap()
}

fn none() -> RuleSet {
    RuleSet::empty(EX)
}

/// `n` facts `<s{i}> <predicate> <o>`, as one outside write.
fn write_facts(store: &mut Store, predicate: &str, range: std::ops::Range<usize>, op: Op) {
    let attribute = store.intern(&format!("{EX}{predicate}")).unwrap();
    let object = store.intern(&format!("{EX}o")).unwrap();
    let datums: Vec<Datum> = range
        .map(|i| Datum {
            entity: store.intern(&format!("{EX}s{i}")).unwrap(),
            attribute,
            value: Value::Ref(object),
            valid_from: TS.into(),
            valid_to: None,
            op,
        })
        .collect();
    store
        .transact(&datums, TS, Some("test"), Some("test"))
        .unwrap();
}

/// Current derived facts of one predicate in ROOT's companion.
fn derived(store: &Store, predicate: &str) -> usize {
    let companion = store.lookup(ROOT_INFERRED_GRAPH_IRI).unwrap();
    let attribute = store.lookup(&format!("{EX}{predicate}")).unwrap();
    let (Some(companion), Some(attribute)) = (companion, attribute) else {
        return 0;
    };
    let facts = store.current_facts_in_graph(companion).unwrap();
    facts.iter().filter(|f| f.attribute == attribute).count()
}

type Between = Box<dyn FnMut(usize, &mut Store, &mut RuleSet)>;

/// Runs `between` after every writer turn, where a server's other writers go.
struct Shared {
    store: Store,
    rules: RuleSet,
    turns: usize,
    largest: i64,
    between: Between,
}

impl Shared {
    fn new(store: Store, rules: RuleSet, between: Between) -> Self {
        Self {
            store,
            rules,
            turns: 0,
            largest: 0,
            between,
        }
    }

    /// Fact rows written by the reasoner after transaction `since`.
    fn rows_since(store: &Store, since: i64) -> i64 {
        let sql = "SELECT COUNT(*) FROM facts f JOIN transactions t ON t.id = f.tx \
                   WHERE f.tx > ?1 AND t.source LIKE 'reasoner:%'";
        store
            .conn
            .query_row(sql, params![since], |row| row.get(0))
            .unwrap()
    }
}

impl StoreAccess for Shared {
    fn read<T>(&mut self, f: impl FnOnce(&Store) -> T) -> T {
        f(&self.store)
    }
    fn write<T>(&mut self, f: impl FnOnce(&mut Store, &RuleSet) -> T) -> T {
        let since = self.store.transaction_head().unwrap();
        let out = f(&mut self.store, &self.rules);
        self.largest = self.largest.max(Self::rows_since(&self.store, since));
        self.turns += 1;
        (self.between)(self.turns, &mut self.store, &mut self.rules);
        out
    }
}

/// What a reader composing the closure is told about its freshness.
fn marker(store: &Store) -> serde_json::Value {
    let input = serde_json::json!({
        "query": "SELECT ?s WHERE { ?s <http://ex/h> ?o } LIMIT 1", "entailment": "rdfs"
    });
    crate::tool_query(store, &input).unwrap()["entailment"].clone()
}

#[test]
fn a_large_backfill_gives_up_the_writer_and_says_it_is_incomplete() {
    let mut store = Store::open_in_memory().unwrap();
    let facts = BATCH * 2 + 500;
    write_facts(&mut store, "p", 0..facts, Op::Assert);
    let after = rules(&[("R", "h(?x, ?y)", "p(?x, ?y)")]);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = seen.clone();
    let mut shared = Shared::new(
        store,
        after.clone(),
        Box::new(move |_, store, _| {
            log.borrow_mut().push((derived(store, "h"), marker(store)));
        }),
    );
    let done = settle(&mut shared, &RuleChange::between(&none(), after)).unwrap();
    assert_eq!((done.asserted, done.unfinished.len()), (facts, 0));
    assert_eq!(shared.largest, BATCH as i64);

    let seen = seen.borrow();
    let counts: Vec<usize> = seen.iter().map(|(n, _)| *n).collect();
    assert_eq!(counts, [0, BATCH, BATCH * 2, facts, facts]);
    for (_, marker) in &seen[..4] {
        assert!(marker["worstLagSeconds"].is_null(), "{marker}");
        assert_eq!(marker["graphs"][0]["pendingRules"][0], "R", "{marker}");
    }
    assert!(!seen[4].1["worstLagSeconds"].is_null(), "{}", seen[4].1);
}

#[test]
fn a_premise_retracted_between_two_batches_is_not_derived_from() {
    let mut store = Store::open_in_memory().unwrap();
    let facts = BATCH + 500;
    write_facts(&mut store, "p", 0..facts, Op::Assert);
    let after = rules(&[("R", "h(?x, ?y)", "p(?x, ?y)")]);
    let mut shared = Shared::new(
        store,
        after.clone(),
        Box::new(move |turn, store, _| {
            // Turn 1 sets the mark, turn 2 writes the first batch.
            if turn == 2 {
                write_facts(store, "p", 0..facts, Op::Retract);
                write_facts(store, "p", 0..3, Op::Assert);
            }
        }),
    );
    let done = settle(&mut shared, &RuleChange::between(&none(), after)).unwrap();
    assert!(done.unfinished.is_empty());
    assert_eq!(derived(&shared.store, "h"), 3);
}

#[test]
fn premises_that_never_rest_leave_the_mark_and_a_report() {
    let mut store = Store::open_in_memory().unwrap();
    write_facts(&mut store, "p", 0..BATCH + 1, Op::Assert);
    let after = rules(&[("R", "h(?x, ?y)", "p(?x, ?y)")]);
    let mut next = BATCH + 1;
    let mut shared = Shared::new(
        store,
        after.clone(),
        Box::new(move |_, store, _| {
            write_facts(store, "p", next..next + BATCH + 1, Op::Assert);
            next += BATCH + 1;
        }),
    );
    let done = settle(&mut shared, &RuleChange::between(&none(), after.clone())).unwrap();
    assert_eq!(done.unfinished.len(), 1);
    assert_eq!(done.unfinished[0].0, "urn:quipu:graph:root");
    assert!(marker(&shared.store)["worstLagSeconds"].is_null());

    // A later process finds the mark and finishes.
    let mut store = shared.store;
    let change = RuleChange::pending(&store, after.clone()).unwrap();
    let mut alone = Exclusive {
        store: &mut store,
        rules: &after,
    };
    assert!(settle(&mut alone, &change).unwrap().unfinished.is_empty());
    assert_eq!(derived(&store, "h"), derived_expected(&store));
    assert!(RuleChange::pending(&store, after).unwrap().is_empty());
}

/// One `h` per current `p` in ROOT.
fn derived_expected(store: &Store) -> usize {
    let p = store.lookup(&format!("{EX}p")).unwrap().unwrap();
    let facts = store.current_facts().unwrap();
    facts.iter().filter(|f| f.attribute == p).count()
}

#[test]
fn a_rule_removed_during_its_own_backfill_leaves_nothing() {
    let mut store = Store::open_in_memory().unwrap();
    write_facts(&mut store, "p", 0..BATCH * 2, Op::Assert);
    let loaded = rules(&[
        ("R", "h(?x, ?y)", "p(?x, ?y)"),
        ("STAYS", "k(?x, ?y)", "p(?x, ?y)"),
    ]);
    let kept = rules(&[("STAYS", "k(?x, ?y)", "p(?x, ?y)")]);
    let (before, after) = (loaded.clone(), kept.clone());
    let mut shared = Shared::new(
        store,
        loaded.clone(),
        Box::new(move |turn, store, rules| {
            if turn == 2 {
                assert_eq!(derived(store, "h"), BATCH);
                *rules = after.clone();
                let mut alone = Exclusive {
                    store,
                    rules: &after,
                };
                let removal = RuleChange::between(&before, after.clone());
                assert!(settle(&mut alone, &removal).unwrap().unfinished.is_empty());
            }
        }),
    );
    let done = settle(&mut shared, &RuleChange::between(&none(), loaded)).unwrap();
    assert!(done.unfinished.is_empty());
    assert_eq!(derived(&shared.store, "h"), 0, "the removal wins");
    assert_eq!(derived(&shared.store, "k"), BATCH * 2, "the other finishes");
    let left = RuleChange::pending(&shared.store, kept).unwrap();
    assert!(left.is_empty(), "{left:?}");
}

/// The interrupted change was a removal: the mark names a rule nobody stores.
#[test]
fn an_interrupted_removal_is_finished_from_its_mark() {
    let mut store = Store::open_in_memory().unwrap();
    write_facts(&mut store, "p", 0..5, Op::Assert);
    let gone = rules(&[("GONE", "h(?x, ?y)", "p(?x, ?y)")]);
    crate::reasoner::evaluate(&mut store, &gone, TS).unwrap();
    mark(&mut store, 0, ["GONE"], Op::Assert).unwrap();
    let change = RuleChange::pending(&store, none()).unwrap();
    let mut alone = Exclusive {
        store: &mut store,
        rules: &none(),
    };
    assert_eq!(settle(&mut alone, &change).unwrap().retracted, 5);
    assert_eq!(derived(&store, "h"), 0);
}

/// A fact OWL derived too is not this rule's to take away.
#[test]
fn withdrawing_a_rule_keeps_what_owl_also_derived() {
    let mut store = Store::open_in_memory().unwrap();
    write_facts(&mut store, "p", 0..2, Op::Assert);
    let gone = rules(&[("GONE", "h(?x, ?y)", "p(?x, ?y)")]);
    crate::reasoner::evaluate(&mut store, &gone, TS).unwrap();
    let companion = store.ensure_companion_inferred_graph(0, TS).unwrap();
    let datum = Datum {
        entity: store.lookup(&format!("{EX}s0")).unwrap().unwrap(),
        attribute: store.lookup(&format!("{EX}h")).unwrap().unwrap(),
        value: Value::Ref(store.lookup(&format!("{EX}o")).unwrap().unwrap()),
        valid_from: TS.into(),
        valid_to: None,
        op: Op::Assert,
    };
    store
        .transact_to_graph(&[datum], TS, None, Some("owl:materialize"), companion)
        .unwrap();
    let change = RuleChange::between(&gone, none());
    let mut alone = Exclusive {
        store: &mut store,
        rules: &none(),
    };
    settle(&mut alone, &change).unwrap();
    assert_eq!(derived(&store, "h"), 1);
}

/// Bookkeeping and unrelated objects are not a moved premise.
#[test]
fn only_a_fact_the_rule_could_read_counts_as_a_moved_premise() {
    let mut store = Store::open_in_memory().unwrap();
    write_facts(&mut store, "p", 0..1, Op::Assert);
    store.intern(&format!("{EX}wanted")).unwrap();
    let ruleset = rules(&[("R", "h(?x, ?x)", "p(?x, wanted)")]);
    let nothing = BTreeSet::new();
    let derived = [(&ruleset.rules[0], &nothing)];
    let since = store.transaction_head().unwrap();
    write_facts(&mut store, "p", 1..2, Op::Assert);
    mark(&mut store, 0, ["R"], Op::Assert).unwrap();
    assert!(!premises_moved(&store, &derived, 0, since).unwrap());

    let open = rules(&[("R", "h(?x, ?x)", "p(?x, ?y)")]);
    let derived = [(&open.rules[0], &nothing)];
    assert!(premises_moved(&store, &derived, 0, since).unwrap());
}
