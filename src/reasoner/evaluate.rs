//! Reasoner evaluation engine built on datafrog.
//!
//! For each stratum, allocate one datafrog [`Iteration`], seed base-fact
//! variables from the current EAVT snapshot, compile every rule into a
//! [`Plan`], and run the iteration to a fixed point. Derived tuples are
//! then diffed against previously-stored reasoner output and written back
//! via [`Store::transact`] — one transaction per rule so the `source`
//! tag ends up `reasoner:<rule-id>` for provenance tracking.
//!
//! See `docs/design/reasoner.md` for the broader rollout plan.

use std::collections::{BTreeMap, BTreeSet};

use datafrog::{Iteration, Relation, Variable};
use rusqlite::params;

use super::Result;
use super::compile::{Plan, compile_rule};
use super::parse::RuleSet;
use super::project::project_rule_body;
use super::stratify::stratify;
use crate::store::{Datum, Store};
use crate::types::{Op, Value};

/// Summary of a single `evaluate` call.
#[derive(Debug, Clone, Default)]
pub struct EvalReport {
    /// Newly asserted derived facts across all rules.
    pub asserted: usize,
    /// Derived facts whose support disappeared and were retracted.
    pub retracted: usize,
    /// Number of strata actually executed (non-empty).
    pub strata_run: usize,
    /// `(rule_id, new_assertions)` pairs for the per-rule delta.
    pub per_rule: Vec<(String, usize)>,
}

/// Run the ruleset to a fixed point and persist the derived facts.
///
/// Full re-derivation: for each rule the complete set of tuples matching
/// its body is computed, then diffed against the currently-stored
/// derivations tagged `reasoner:<rule-id>`. New tuples are asserted; tuples
/// that disappeared are retracted. Within a single call this looks like a
/// normal bitemporal write — unchanged facts stay untouched.
pub fn evaluate(store: &mut Store, ruleset: &RuleSet, timestamp: &str) -> Result<EvalReport> {
    evaluate_in_graph(store, ruleset, timestamp, crate::schema::ROOT_GRAPH)
}

/// Run the ruleset against one graph, writing every derivation into the
/// graph's companion inferred graph (quipu-0b6).
///
/// Premises are the graph plus its companion (closure feeds further
/// derivation); derivations and prior `reasoner:<rule-id>` output live in the
/// companion only. Scoping is preserved: an overlay's companion is its own,
/// so it cannot derive facts into its parent or retract a sibling's output.
pub fn evaluate_in_graph(
    store: &mut Store,
    ruleset: &RuleSet,
    timestamp: &str,
    graph: i64,
) -> Result<EvalReport> {
    if ruleset.is_empty() {
        return Ok(EvalReport::default());
    }

    // Placement (quipu-0b6): premises are read from the graph PLUS its
    // companion inferred graph (so closure can feed further derivation), and
    // every derivation is written to the companion — never beside its
    // premises. The freshness note records the premise-side head the closure
    // reflects, captured before our own writes move it.
    let companion = store.ensure_companion_inferred_graph(graph, timestamp)?;
    let premise_head = store.transaction_head()?;

    let indices: Vec<usize> = (0..ruleset.rules.len()).collect();
    let world = World::load(store, ruleset, &[graph, companion], &indices)?;
    let derived = derive(ruleset, &indices, world)?;

    // Write the delta back through the store, per rule, into the companion.
    let mut report = EvalReport {
        strata_run: derived.strata_run,
        ..EvalReport::default()
    };
    for (rule_idx, new_tuples) in &derived.by_rule {
        let rule = &ruleset.rules[*rule_idx];
        let (asserted, retracted) =
            write_rule_delta(store, rule, new_tuples, timestamp, graph, companion)?;
        report.asserted += asserted;
        report.retracted += retracted;
        report.per_rule.push((rule.id.clone(), asserted));
    }

    store.note_inferred_freshness(companion, premise_head, timestamp)?;
    Ok(report)
}

/// What some rules derive from one [`World`], not yet written.
pub(crate) struct Derived {
    /// Every tuple each evaluated rule derives, by rule index.
    pub(crate) by_rule: BTreeMap<usize, BTreeSet<(i64, i64)>>,
    strata_run: usize,
}

/// Run the selected rules to a fixed point, without the store. The world must
/// have been loaded for the same selection.
pub(crate) fn derive(
    ruleset: &RuleSet,
    rule_indices: &[usize],
    mut world: World,
) -> Result<Derived> {
    let mut derived = Derived {
        by_rule: BTreeMap::new(),
        strata_run: 0,
    };
    for level in stratify(ruleset)?.levels {
        let selected: Vec<usize> = level
            .into_iter()
            .filter(|idx| rule_indices.contains(idx))
            .collect();
        if !selected.is_empty() {
            derived.strata_run += 1;
            run_stratum(ruleset, &selected, &mut world, &mut derived.by_rule)?;
        }
    }
    Ok(derived)
}

// ── Stratum evaluation ─────────────────────────────────────────

fn run_stratum(
    ruleset: &RuleSet,
    rule_indices: &[usize],
    world: &mut World,
    derived_by_rule: &mut BTreeMap<usize, BTreeSet<(i64, i64)>>,
) -> Result<()> {
    // Collect every predicate that will be touched by this stratum's rules
    // (head + body). Each gets a datafrog Variable pre-seeded with anything
    // already in `world` (extensional facts or lower-stratum derivations).
    let mut preds: BTreeSet<String> = BTreeSet::new();
    for &idx in rule_indices {
        let rule = &ruleset.rules[idx];
        preds.insert(rule.head.predicate.clone());
        for body in &rule.body {
            preds.insert(body.atom().predicate.clone());
        }
    }

    let mut iteration = Iteration::new();
    let mut vars: BTreeMap<String, Variable<(i64, i64)>> = BTreeMap::new();
    for pred in &preds {
        let var = iteration.variable::<(i64, i64)>(pred);
        if let Some(tuples) = world.tuples.get(pred) {
            var.extend(tuples.iter().copied());
        }
        vars.insert(pred.clone(), var);
    }

    // Compile every rule; this may allocate helper variables on `iteration`.
    // `world.tuples` is what negated atoms antijoin against — lower strata
    // are complete by the time this stratum compiles.
    let mut plans: Vec<Plan> = Vec::with_capacity(rule_indices.len());
    for &idx in rule_indices {
        let rule = &ruleset.rules[idx];
        plans.push(compile_rule(
            &mut iteration,
            rule,
            &world.const_ids,
            &vars,
            &world.tuples,
        )?);
    }

    // Main fixpoint loop.
    while iteration.changed() {
        for plan in &plans {
            plan.step(&vars);
        }
    }

    // Drain variables for predicates derived in this stratum back into
    // `world` so later strata can read them. Non-derived predicates are
    // left alone — datafrog's complete() is consuming so we only call it
    // on variables we actually need.
    let stratum_heads: BTreeSet<&str> = rule_indices
        .iter()
        .map(|i| ruleset.rules[*i].head.predicate.as_str())
        .collect();

    for (pred, var) in vars {
        if !stratum_heads.contains(pred.as_str()) {
            continue;
        }
        let relation: Relation<(i64, i64)> = var.complete();
        let entry = world.tuples.entry(pred).or_default();
        for tuple in relation.iter() {
            entry.insert(*tuple);
        }
    }

    // Per-rule book-keeping: record each rule's projection against the
    // final world. For stratum-local rules this is the final fixpoint;
    // for later strata this information stays valid because lower strata
    // are already fully computed and never change.
    for &idx in rule_indices {
        let rule = &ruleset.rules[idx];
        let entry = derived_by_rule.entry(idx).or_default();
        project_rule_body(rule, world, entry);
    }

    Ok(())
}

/// Everything some rules of ONE stratum derive from the world, by rule.
///
/// Used by the reactive reasoner. `world` holds none of these rules' prior
/// output, so a rule that reads a predicate derived here needs the same
/// fixpoint as a batch run: one projection would miss every tuple more than
/// one step from the premises, and the caller would then retract it. Without
/// such a dependency one projection is already complete.
///
/// The caller's write is durable by now, so a rule that cannot run derives
/// nothing here instead of failing the write.
#[cfg(feature = "reactive-reasoner")]
pub(crate) fn derive_stratum(
    ruleset: &RuleSet,
    rule_indices: &[usize],
    world: &mut World,
) -> Result<BTreeMap<usize, BTreeSet<(i64, i64)>>> {
    let mut by_rule: BTreeMap<_, _> = rule_indices.iter().map(|&i| (i, BTreeSet::new())).collect();
    let rule = |i: &usize| &ruleset.rules[*i];
    let usable: Vec<usize> = rule_indices
        .iter()
        .copied()
        .filter(|i| !super::wake::cannot_derive(rule(i), world))
        .collect();
    let heads: BTreeSet<&str> = usable
        .iter()
        .map(|i| rule(i).head.predicate.as_str())
        .collect();
    let recursive = usable.iter().any(|i| {
        let mut body = rule(i).body.iter();
        body.any(|b| heads.contains(b.atom().predicate.as_str()))
    });
    if recursive {
        run_stratum(ruleset, &usable, world, &mut by_rule)?;
    } else {
        for i in usable {
            project_rule_body(rule(&i), world, by_rule.entry(i).or_default());
        }
    }
    Ok(by_rule)
}

// ── World: term-id cache + per-predicate tuples ───────────────

pub(crate) struct World {
    /// Predicate IRI → set of `(entity, value_ref)` tuples currently known
    /// to hold (base facts + derivations from lower strata).
    pub(crate) tuples: BTreeMap<String, BTreeSet<(i64, i64)>>,
    /// IRI → term id for constants referenced in rule heads.
    pub(crate) const_ids: BTreeMap<String, i64>,
}

impl World {
    /// Load only predicates and constants referenced by selected rules.
    ///
    /// Reactive evaluation calls this after its dependency analysis has
    /// already isolated the affected rules. Keeping that scope through the
    /// SQL read avoids loading the entire fact table and then throwing nearly
    /// all of it away in `attr_to_pred`.
    pub(crate) fn load(
        store: &Store,
        ruleset: &RuleSet,
        graphs: &[i64],
        rule_indices: &[usize],
    ) -> Result<Self> {
        let mut preds: BTreeSet<String> = BTreeSet::new();
        // Per predicate, the set of BOUND object constants every atom using it
        // carries — or None the moment one atom leaves the object unbound
        // (aegis-svtdyn).
        //
        // A bound object is a filter the store can apply: `rdf:type(?x,
        // <aegis:Commit>)` is satisfied only by facts whose value is that
        // constant. Collecting predicates alone made every write load the whole
        // predicate and discard the rest in memory — measured on the production
        // corpus as 241,700 current `rdf:type` facts loaded to reach 4,634.
        //
        // None is the widening case and MUST win: one unbound atom means the
        // predicate has to be read in full, so `or_insert` cannot be used to
        // "add" to an existing None.
        let mut bound_objects: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();
        // Scoped so the borrow of `bound_objects` ends at the block, rather than
        // with a `drop()` of a closure — which does not implement Drop.
        {
            let mut note = |atom: &crate::reasoner::ast::Atom| {
                let slot = bound_objects
                    .entry(atom.predicate.clone())
                    .or_insert(Some(BTreeSet::new()));
                match atom.args.get(1) {
                    Some(crate::reasoner::ast::Term::Iri(iri)) => {
                        if let Some(set) = slot.as_mut() {
                            set.insert(iri.clone());
                        }
                    }
                    // A variable object, a literal, or a unary atom: unrestricted.
                    _ => *slot = None,
                }
            };
            for &rule_idx in rule_indices {
                let rule = &ruleset.rules[rule_idx];
                preds.insert(rule.head.predicate.clone());
                note(&rule.head);
                for body in &rule.body {
                    preds.insert(body.atom().predicate.clone());
                    note(body.atom());
                }
            }
        }

        // Look up (don't intern) — a predicate with no existing facts is
        // fine, it just starts empty and may get written into later.
        let mut attr_to_pred: BTreeMap<i64, String> = BTreeMap::new();
        for pred in &preds {
            if let Some(id) = store.lookup(pred)? {
                attr_to_pred.insert(id, pred.clone());
            }
        }

        let mut tuples: BTreeMap<String, BTreeSet<(i64, i64)>> = BTreeMap::new();
        for pred in &preds {
            tuples.insert(pred.clone(), BTreeSet::new());
        }

        // Load only facts for predicates referenced by these rules. The old
        // path loaded the full current table once per affected stratum and
        // discarded every attribute absent from `attr_to_pred` afterwards.
        //
        // The evaluated rules' OWN prior derivations are excluded (quipu-923):
        // they are diff targets in `write_rule_delta`, never premises. Feeding
        // them back in let mutually supporting rules hold each other up after
        // their base support was retracted — the stable non-converging
        // fixpoint `probe_mutual_class_equivalence_under_retraction` used to
        // pin. Chaining is unaffected in both regimes: within one evaluation,
        // a lower stratum's output reaches later strata through
        // `world.tuples` in memory; across reactive wakes, a rule NOT being
        // re-derived here keeps its stored output readable as a premise.
        let excluded_sources: Vec<String> = rule_indices
            .iter()
            .map(|&i| format!("reasoner:{}", ruleset.rules[i].id))
            .chain(std::iter::once(
                crate::store::inferred::PLANE_SOURCE.to_string(),
            ))
            .collect();
        // Carry each attribute's bound-object restriction into the query. An
        // IRI that is not interned yields an EMPTY set, which matches nothing —
        // correct, and distinct from None, which matches everything.
        let attr_values: Vec<(i64, Option<Vec<Vec<u8>>>)> = attr_to_pred
            .iter()
            .map(|(&attr_id, pred)| {
                let restriction = bound_objects
                    .get(pred)
                    .and_then(|o| o.as_ref())
                    .map(|iris| {
                        iris.iter()
                            .filter_map(|iri| store.lookup(iri).ok().flatten())
                            .map(|id| Value::Ref(id).to_bytes())
                            .collect::<Vec<Vec<u8>>>()
                    });
                (attr_id, restriction)
            })
            .collect();
        let facts = store.current_facts_for_attribute_values_in_graphs_excluding_sources(
            &attr_values,
            graphs,
            &excluded_sources,
        )?;
        for fact in facts {
            if let Some(pred) = attr_to_pred.get(&fact.attribute)
                && let Value::Ref(target) = fact.value
            {
                tuples
                    .get_mut(pred)
                    .expect("predicate seeded above")
                    .insert((fact.entity, target));
            }
        }

        // Resolve constants used in rule heads so we can emit `Value::Ref`
        // for them, and in rule BODIES so a constant column can be matched
        // against stored facts. Constants that don't exist yet are simply
        // absent: in the head that is a compile-time rejection
        // (`head_slot`), in the body it makes the rule derive nothing
        // (`unsatisfiable`) — see `compile.rs`.
        //
        // Body constants were omitted here until aegis-jgxas. Without them
        // `project_rule_body` had no term id to compare against and silently
        // ignored the constant, matching every tuple of the predicate.
        let mut const_ids: BTreeMap<String, i64> = BTreeMap::new();
        for &rule_idx in rule_indices {
            let rule = &ruleset.rules[rule_idx];
            let head_terms = rule.head.args.iter();
            let body_terms = rule.body.iter().flat_map(|b| b.atom().args.iter());
            for term in head_terms.chain(body_terms) {
                if let super::ast::Term::Iri(iri) = term
                    && !const_ids.contains_key(iri)
                    && let Some(id) = store.lookup(iri)?
                {
                    const_ids.insert(iri.clone(), id);
                }
            }
        }

        Ok(Self { tuples, const_ids })
    }
}

// ── Write-back: diff against stored reasoner output, transact ──

/// Write all of a rule's difference: `(asserted, retracted)`.
pub(crate) fn write_rule_delta(
    store: &mut Store,
    rule: &super::ast::Rule,
    new_tuples: &BTreeSet<(i64, i64)>,
    timestamp: &str,
    premise: i64,
    graph: i64,
) -> Result<(usize, usize)> {
    let wrote = write_rule_batch(
        store,
        rule,
        new_tuples,
        timestamp,
        premise,
        graph,
        usize::MAX,
    )?;
    Ok((wrote.asserted, wrote.retracted))
}

/// What one [`write_rule_batch`] did.
pub(crate) struct Wrote {
    pub(crate) asserted: usize,
    pub(crate) retracted: usize,
    /// The limit cut the difference short; call again for the rest.
    pub(crate) more: bool,
}

/// Write at most `limit` facts of the difference between what the rule derived
/// before and `new_tuples`.
pub(crate) fn write_rule_batch(
    store: &mut Store,
    rule: &super::ast::Rule,
    new_tuples: &BTreeSet<(i64, i64)>,
    timestamp: &str,
    premise: i64,
    graph: i64,
    limit: usize,
) -> Result<Wrote> {
    let attr_id = store.intern(&rule.head.predicate)?;
    let source = format!("reasoner:{}", rule.id);
    let demoted = store
        .reconcile_promoted_derivations(attr_id, &source, premise, graph, new_tuples, timestamp)?;

    let old_tuples = load_existing_derivations_in_graph(store, attr_id, &source, graph)?;

    // PROMOTED derivations (aegis-f8efkn, entailment-regime.md §3).
    //
    // `old_tuples` is the companion's own state, so a derivation that has
    // been PROMOTED out of the companion into the premise graph is absent
    // from it while still present in `new_tuples` — and the assert loop
    // below would restate it into the companion on every evaluation,
    // recreating exactly the two-copies-at-two-trust-levels state the
    // quarantine decision exists to prevent. §3 names this as the reason the
    // promotion mechanism could not be built: "the Datalog `write_rule_delta`
    // ... must learn to skip tuples already current in the premise graph".
    //
    // The discriminator is the SOURCE, not mere presence. A base fact that
    // happens to duplicate an entailment carries its own source and must
    // still be restated into the companion — the companion holds the full
    // closure, base-duplicating entailments included, which
    // `mutual_class_equivalence_converges_under_retraction` pins. Only a
    // tuple standing in the premise graph under THIS RULE'S OWN
    // `reasoner:<id>` source is a promoted derivation.
    let promoted = load_existing_derivations_in_graph(store, attr_id, &source, premise)?;

    let mut datums: Vec<Datum> = Vec::new();
    // Retract anything that used to hold and no longer does.
    for tuple in old_tuples.difference(new_tuples) {
        datums.push(Datum {
            entity: tuple.0,
            attribute: attr_id,
            value: Value::Ref(tuple.1),
            valid_from: timestamp.to_string(),
            valid_to: None,
            op: Op::Retract,
        });
    }
    // Assert anything new, except what a promotion already made first-class.
    //
    // Deliberately the ASSERT side only. A companion copy that is ALREADY
    // doubled with a promoted one is left alone: repairing a store that is
    // in that state is a data-touching act with its own audit trail, not a
    // side effect of the next evaluation. Unsupported promoted tuples are
    // demoted to reified evidence by reconciliation above.
    for tuple in new_tuples.difference(&old_tuples) {
        if promoted.contains(tuple) {
            continue;
        }
        datums.push(Datum {
            entity: tuple.0,
            attribute: attr_id,
            value: Value::Ref(tuple.1),
            valid_from: timestamp.to_string(),
            valid_to: None,
            op: Op::Assert,
        });
    }

    let more = datums.len() > limit;
    datums.truncate(limit);
    let asserted = datums.iter().filter(|d| d.op == Op::Assert).count();
    let retracted = datums.len() - asserted;
    if !datums.is_empty() {
        // Retract this rule's claim only. The same tuple may stand on another
        // rule or on OWL, and an unscoped retraction would close theirs too.
        store.transact_snapshot(&datums, timestamp, Some("reasoner"), &source, graph)?;
    }
    Ok(Wrote {
        asserted,
        retracted: retracted + demoted,
        more,
    })
}

/// Load the currently-asserted tuples derived by `source` (typically
/// `reasoner:<rule-id>`) in one graph — since quipu-0b6, always a companion
/// inferred graph. Only reference-valued facts on the rule's head attribute
/// are considered — other shapes cannot be produced by Phase 2 and must not
/// exist under this source.
pub(crate) fn load_existing_derivations_in_graph(
    store: &Store,
    attr_id: i64,
    source: &str,
    graph: i64,
) -> Result<BTreeSet<(i64, i64)>> {
    let mut stmt = store
        .conn
        .prepare(
            "SELECT f.e, f.v FROM facts f \
             JOIN transactions t ON f.tx = t.id \
             WHERE f.op = 1 AND f.valid_to IS NULL \
               AND f.a = ?1 AND t.source = ?2 AND f.g = ?3",
        )
        .map_err(crate::Error::from)?;
    let mut rows = stmt
        .query(params![attr_id, source, graph])
        .map_err(crate::Error::from)?;
    let mut out: BTreeSet<(i64, i64)> = BTreeSet::new();
    while let Some(row) = rows.next().map_err(crate::Error::from)? {
        let e: i64 = row.get(0).map_err(crate::Error::from)?;
        let v_bytes: Vec<u8> = row.get(1).map_err(crate::Error::from)?;
        if let Value::Ref(target) = Value::from_bytes(&v_bytes)? {
            out.insert((e, target));
        }
    }
    Ok(out)
}
