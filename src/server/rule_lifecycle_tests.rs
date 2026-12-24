//! What loading, breaking and removing a rule does, through the real handlers
//! over a file-backed store with a read pool and a registered reasoner.
use super::*;
use quipu::store::inferred::ROOT_INFERRED_GRAPH_IRI;
use quipu::{Datum, Op, Value};

const TS: &str = "2026-01-01T00:00:00Z";
const EX: &str = "https://example.org/";

/// Rule Turtle: `(id, head, body)` with bare names under [`EX`].
fn rules(rules: &[(&str, &str, &str)]) -> String {
    let mut ttl = String::from("@prefix rule: <http://quipu.local/rule#> .\n");
    for (id, head, body) in rules {
        ttl += &format!(
            "<{EX}rules/{id}> a rule:Rule ; rule:id \"{id}\" ; rule:prefix \"{EX}\" ;\n  \
             rule:head '{head}' ; rule:body '{body}' .\n"
        );
    }
    ttl
}

/// A refusal as the caller reads it: always HTTP 400, with its message.
async fn refusal(out: Result<JsonValue, AppError>) -> Result<JsonValue, String> {
    use axum::response::IntoResponse;
    let error = match out {
        Ok(value) => return Ok(value),
        Err(error) => error.into_response(),
    };
    assert_eq!(error.status(), 400);
    let body = axum::body::to_bytes(error.into_body(), 1 << 20)
        .await
        .unwrap();
    let body: JsonValue = serde_json::from_slice(&body).unwrap();
    Err(body["error"].as_str().unwrap().to_owned())
}

struct Lab {
    _dir: tempfile::TempDir,
    store: SharedStore,
}

impl Lab {
    /// A server over a store that already holds `stored` as shape sets, put
    /// there without the checks of the load route.
    fn new(stored: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let mut store = quipu::Store::open(path.to_str().unwrap()).unwrap();
        for (name, turtle) in stored {
            store.load_shapes(name, turtle, TS).unwrap();
        }
        let reasoner = register_reasoner(&mut store);
        let readers = crate::ReadPool::open(path.to_str().unwrap(), &store, 2);
        let mut handle = crate::StoreHandle::writer_only(store);
        handle.readers = readers;
        let store = std::sync::Arc::new(handle.with_reasoner(Some(reasoner)));
        Self { _dir: dir, store }
    }

    async fn shapes(&self, body: JsonValue) -> Result<JsonValue, String> {
        let out = shapes(State(self.store.clone()), axum::Json(body))
            .await
            .map(|out| out.0);
        refusal(out).await
    }

    async fn load(&self, name: &str, turtle: &str) -> Result<JsonValue, String> {
        self.shapes(json!({"action": "load", "name": name, "turtle": turtle}))
            .await
    }

    async fn remove(&self, name: &str) -> JsonValue {
        self.shapes(json!({"action": "remove", "name": name}))
            .await
            .unwrap()
    }

    async fn reason(&self, body: JsonValue) -> Result<JsonValue, String> {
        let out = reason(State(self.store.clone()), axum::Json(body))
            .await
            .map(|out| out.0);
        refusal(out).await
    }

    fn write(&self, graph: &str, op: Op, s: &str, p: &str, o: &str) {
        let mut st = self.store.lock();
        let g = if graph.is_empty() {
            0
        } else {
            st.intern(graph).unwrap()
        };
        let datum = Datum {
            entity: st.intern(&format!("{EX}{s}")).unwrap(),
            attribute: st.intern(&format!("{EX}{p}")).unwrap(),
            value: Value::Ref(st.intern(&format!("{EX}{o}")).unwrap()),
            valid_from: TS.into(),
            valid_to: None,
            op,
        };
        st.transact_to_graph(&[datum], TS, Some("test"), Some("test"), g)
            .unwrap();
    }

    fn fact(&self, s: &str, p: &str, o: &str) {
        self.write("", Op::Assert, s, p, o);
    }

    fn holds(&self, graph: &str, s: &str, p: &str, o: &str) -> bool {
        let ask = format!("ASK FROM <{graph}> {{ <{EX}{s}> <{EX}{p}> <{EX}{o}> }}");
        matches!(
            quipu::sparql::query(&self.store.lock(), &ask).unwrap(),
            quipu::sparql::QueryResult::Ask(true)
        )
    }

    /// Does ROOT's companion hold this derived fact?
    fn derived(&self, s: &str, p: &str, o: &str) -> bool {
        self.holds(ROOT_INFERRED_GRAPH_IRI, s, p, o)
    }
}

// ── 1. A load refuses what the reasoner cannot run ──────────────

#[tokio::test]
async fn a_load_refuses_an_unusable_rule_and_keeps_the_stored_set() {
    let lab = Lab::new(&[]);
    let good = rules(&[("GOOD", "h(?x, ?y)", "p(?x, ?y)")]);
    lab.load("set", &good).await.unwrap();
    for (head, body, why) in [
        ("h(?x, ?y)", "p(?x, ?y", "expected trailing `)`"),
        ("h(?x, ?y)", "p(?x ?y)", "not a valid variable"),
        ("h(?x, ?y)", "p(?x, ?y), q(?x, \"on\")", "string constant"),
        ("h(?x, \"on\")", "p(?x, ?y)", "string constant"),
        ("h(?x, ?y)", "p(?x, ?y), q(?x)", "non-binary body atom"),
        ("h(?x, ?y)", "p(?x, ?y), q(?x, ?y, ?x)", "non-binary body"),
        ("h(?x, ?y)", "p(?x, ?y), not q(?x, ?z)", "unsafe negation"),
        ("h(?x, ?y)", "p(?x, ?y), not h(?x, ?y)", "negation cycle"),
    ] {
        // Beside a usable rule: one bad rule refuses the whole set.
        let bad = rules(&[("BAD", head, body), ("FINE", "k(?x, ?y)", "p(?x, ?y)")]);
        let error = lab.load("set", &bad).await.expect_err(body);
        assert!(error.contains("BAD") && error.contains(why), "{error}");
        assert!(!error.contains("FINE"), "{error}");
        let stored = lab.shapes(json!({"action": "get", "name": "set"})).await;
        assert_eq!(stored.unwrap()["turtle"], good, "{body}");
    }
    // The set in force still derives.
    lab.fact("a", "p", "b");
    assert!(lab.derived("a", "h", "b"));
}

#[tokio::test]
async fn a_load_is_refused_for_the_cycle_it_closes_with_a_stored_set() {
    let lab = Lab::new(&[]);
    lab.load(
        "one",
        &rules(&[("ONE", "h(?x, ?y)", "p(?x, ?y), not k(?x, ?y)")]),
    )
    .await
    .unwrap();
    let error = lab
        .load(
            "two",
            &rules(&[("TWO", "k(?x, ?y)", "p(?x, ?y), not h(?x, ?y)")]),
        )
        .await
        .unwrap_err();
    assert!(error.contains("negation cycle"), "{error}");
    let list = lab.shapes(json!({"action": "list"})).await.unwrap();
    assert_eq!(list["count"], 1);
}

// ── 2. and 3. A stored bad rule stops only itself ───────────────

#[tokio::test]
async fn a_broken_stored_rule_is_named_and_the_others_stay_live() {
    let broken = rules(&[("BROKEN", "h(?x, ?y", "p(?x, ?y)")]);
    let good = rules(&[("GOOD", "h(?x, ?y)", "p(?x, ?y)")]);
    let lab = Lab::new(&[("broken", &broken), ("good", &good)]);
    lab.fact("a", "p", "b");
    assert!(
        lab.derived("a", "h", "b"),
        "the server starts with GOOD live"
    );

    let out = lab
        .load("more", &rules(&[("MORE", "k(?x, ?y)", "p(?x, ?y)")]))
        .await
        .expect("an older bad rule does not block a good one");
    assert_eq!(out["rules"]["live"], 2, "{out}");
    assert_eq!(out["rules"]["rejected"][0]["rule"], "BROKEN", "{out}");
    lab.fact("c", "p", "d");
    assert!(lab.derived("c", "k", "d"));
}

#[tokio::test]
async fn reason_runs_the_valid_rules_and_names_the_others() {
    let lab = Lab::new(&[]);
    lab.fact("a", "p", "b");
    let mixed = rules(&[
        ("GOOD", "h(?x, ?y)", "p(?x, ?y)"),
        ("UNARY", "k(?x, ?y)", "p(?x, ?y), q(?x)"),
        // Reads what UNARY failed to derive: running it would derive too much.
        ("AFTER", "m(?x, ?y)", "p(?x, ?y), not k(?x, ?y)"),
    ]);
    let out = lab.reason(json!({"rules": mixed})).await.unwrap();
    assert_eq!((&out["rules"], &out["asserted"]), (&json!(1), &json!(1)));
    let rejected: Vec<_> = out["rejected"].as_array().unwrap().iter().collect();
    assert_eq!(rejected.len(), 2, "{out}");
    assert_eq!(rejected[0]["rule"], "AFTER");
    assert_eq!(rejected[1]["rule"], "UNARY");
    assert!(lab.derived("a", "h", "b") && !lab.derived("a", "m", "b"));

    let only_bad = rules(&[("UNARY", "k(?x, ?y)", "p(?x, ?y), q(?x)")]);
    let error = lab.reason(json!({"rules": only_bad})).await.unwrap_err();
    assert!(
        error.contains("UNARY") && error.contains("non-binary"),
        "{error}"
    );
}

// ── 4. A head constant nobody has written yet ───────────────────

#[tokio::test]
async fn a_rule_with_a_new_head_constant_derives_on_the_next_write() {
    let turtle = rules(&[("NEW", "kind(?x, Widget)", "p(?x, ?y)")]);
    let loaded = Lab::new(&[]);
    loaded.load("set", &turtle).await.unwrap();
    // The same rule, stored before the server started.
    let started = Lab::new(&[("set", &turtle)]);
    for lab in [loaded, started] {
        lab.fact("a", "p", "b");
        assert!(lab.derived("a", "kind", "Widget"));
    }
}

// ── 5. Loading a rule derives from the facts already there ──────

#[tokio::test]
async fn loading_a_rule_derives_from_existing_facts_in_every_graph() {
    let lab = Lab::new(&[]);
    let project = "https://example.org/project";
    lab.fact("a", "p", "b");
    lab.write(project, Op::Assert, "c", "p", "d");
    let chain = rules(&[
        ("FIRST", "h(?x, ?y)", "p(?x, ?y)"),
        ("SECOND", "k(?x, ?y)", "h(?x, ?y)"),
    ]);
    let out = lab.load("set", &chain).await.unwrap();
    assert!(lab.derived("a", "h", "b") && lab.derived("a", "k", "b"));
    let companion = format!("{project}#inferred");
    assert!(lab.holds(&companion, "c", "k", "d"));
    assert!(
        !lab.derived("c", "h", "d"),
        "each graph keeps its own closure"
    );
    assert_eq!(out["rules"]["asserted"], 4, "{out}");
    assert_eq!(out["rules"]["unfinished"], json!([]), "{out}");

    // A changed body replaces what the old one derived.
    let changed = rules(&[("FIRST", "h(?x, ?y)", "q(?x, ?y)")]);
    lab.load("set", &changed).await.unwrap();
    assert!(!lab.derived("a", "h", "b") && !lab.derived("a", "k", "b"));
    assert!(!lab.holds(&companion, "c", "k", "d"));
}

/// The write after the load must not undo it: a wake reaches the same fixed
/// point as the backfill did.
#[tokio::test]
async fn a_recursive_rule_keeps_its_closure_through_later_writes() {
    let lab = Lab::new(&[]);
    for (from, to) in [("a", "b"), ("b", "c"), ("c", "d")] {
        lab.fact(from, "p", to);
    }
    let closure = rules(&[
        ("BASE", "h(?x, ?y)", "p(?x, ?y)"),
        ("STEP", "h(?x, ?z)", "h(?x, ?y), h(?y, ?z)"),
    ]);
    lab.load("set", &closure).await.unwrap();
    assert!(lab.derived("a", "h", "d"));
    lab.fact("d", "p", "e");
    assert!(lab.derived("a", "h", "d"), "derived by the load");
    assert!(lab.derived("a", "h", "e"), "derived by the write");
    lab.write("", Op::Retract, "b", "p", "c");
    assert!(!lab.derived("a", "h", "c") && !lab.derived("a", "h", "e"));
    assert!(lab.derived("a", "h", "b") && lab.derived("c", "h", "e"));
}

// ── 6. Removing a rule withdraws what only it derived ───────────

#[tokio::test]
async fn removing_a_rule_keeps_a_fact_with_a_second_source() {
    let lab = Lab::new(&[]);
    lab.fact("a", "p", "b");
    lab.fact("a", "q", "b");
    lab.fact("c", "p", "d");
    lab.load("one", &rules(&[("ONE", "h(?x, ?y)", "p(?x, ?y)")]))
        .await
        .unwrap();
    lab.load(
        "two",
        &rules(&[
            ("TWO", "h(?x, ?y)", "q(?x, ?y)"),
            ("READS", "k(?x, ?y)", "h(?x, ?y)"),
        ]),
    )
    .await
    .unwrap();
    assert!(lab.derived("a", "h", "b") && lab.derived("c", "k", "d"));

    let out = lab.remove("one").await;
    assert!(lab.derived("a", "h", "b"), "TWO still derives it");
    assert!(lab.derived("a", "k", "b"));
    assert!(!lab.derived("c", "h", "d"), "only ONE derived it");
    assert!(!lab.derived("c", "k", "d"), "its reader follows");
    assert_eq!(out["rules"]["retracted"], 3, "{out}");

    // The last rules go too, with none left to run.
    lab.remove("two").await;
    assert!(!lab.derived("a", "h", "b") && !lab.derived("a", "k", "b"));
    assert!(lab.holds("urn:quipu:graph:root", "a", "p", "b"));
}

#[tokio::test]
async fn one_rule_losing_its_support_leaves_the_other_rules_fact() {
    let two = rules(&[
        ("ONE", "h(?x, ?y)", "p(?x, ?y)"),
        ("TWO", "h(?x, ?y)", "q(?x, ?y)"),
    ]);
    let lab = Lab::new(&[("set", &two)]);
    lab.fact("a", "p", "b");
    lab.fact("a", "q", "b");
    // Wakes ONE alone.
    lab.write("", Op::Retract, "a", "p", "b");
    assert!(lab.derived("a", "h", "b"));
    lab.write("", Op::Retract, "a", "q", "b");
    assert!(!lab.derived("a", "h", "b"));
}

#[tokio::test]
async fn reason_withdraws_a_rule_that_is_no_longer_stored() {
    let lab = Lab::new(&[]);
    lab.fact("a", "p", "b");
    let gone = rules(&[("GONE", "h(?x, ?y)", "p(?x, ?y)")]);
    lab.reason(json!({"rules": gone})).await.unwrap();
    assert!(lab.derived("a", "h", "b"));

    let out = lab.reason(json!({"withdraw": ["GONE"]})).await.unwrap();
    assert_eq!(out["retracted"], 1, "{out}");
    assert!(!lab.derived("a", "h", "b"));

    lab.load("set", &gone).await.unwrap();
    let error = lab.reason(json!({"withdraw": ["GONE"]})).await.unwrap_err();
    assert!(error.contains("still stored"), "{error}");
    assert!(lab.derived("a", "h", "b"));
}

// ── 7. The error says what is wrong ─────────────────────────────

#[tokio::test]
async fn an_aggregate_in_a_head_is_called_an_aggregate() {
    let lab = Lab::new(&[]);
    let count = rules(&[("COUNT", "total(?x, count(?y))", "p(?x, ?y)")]);
    for error in [
        lab.load("set", &count).await.unwrap_err(),
        lab.reason(json!({"rules": count})).await.unwrap_err(),
    ] {
        assert!(error.contains("count(?y)"), "{error}");
        assert!(
            error.contains("functions and aggregates are not supported"),
            "{error}"
        );
        assert!(!error.contains("interned"), "{error}");
    }
}
