//! The book's tutorials and recipes teach by example, so an example that the
//! current CLI refuses, or Rust that does not compile against the current API,
//! teaches the wrong thing. These tests pin the examples that drifted:
//!
//! - CLI invocations in `docs/book/src/{tutorials,recipes}` use the argument
//!   shapes the dispatcher accepts (positional `shapes load NAME FILE`, a real
//!   file for `knot`).
//! - The rule-builder's counterfactual example runs as written: `speculate`
//!   hands its callback a read-only `&Store`, so the example reads the
//!   hypothetical state instead of calling `evaluate` inside it.

use std::path::{Path, PathBuf};

fn book_pages() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/book/src");
    let mut pages = Vec::new();
    for dir in ["tutorials", "recipes"] {
        for entry in std::fs::read_dir(root.join(dir)).expect("book directory") {
            let path = entry.expect("dir entry").path();
            if path.extension().is_some_and(|e| e == "md") {
                pages.push(path);
            }
        }
    }
    pages.sort();
    assert!(!pages.is_empty(), "no tutorial or recipe pages found");
    pages
}

/// Every `quipu ...` command line inside a fenced `bash` block.
fn quipu_command_lines(page: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut in_bash = false;
    for (idx, line) in page.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(info) = trimmed.strip_prefix("```") {
            in_bash = !in_bash && info.trim() == "bash";
            continue;
        }
        if in_bash && trimmed.starts_with("quipu ") {
            out.push((idx + 1, trimmed.to_string()));
        }
    }
    out
}

#[test]
fn tutorial_and_recipe_cli_examples_use_accepted_argument_shapes() {
    let mut problems = Vec::new();
    for path in book_pages() {
        let page = std::fs::read_to_string(&path).expect("read page");
        for (line_no, cmd) in quipu_command_lines(&page) {
            let words: Vec<&str> = cmd.split_whitespace().collect();
            let at = format!("{}:{line_no}: {cmd}", path.display());
            if words.get(1) == Some(&"shapes")
                && matches!(words.get(2), Some(&"load" | &"remove"))
                && (words.contains(&"--name") || words.contains(&"--file"))
            {
                problems.push(format!(
                    "{at}\n  shapes load/remove take positional NAME [FILE]"
                ));
            }
            if words.get(1) == Some(&"knot") && words.get(2) == Some(&"-") {
                problems.push(format!("{at}\n  knot reads a file path; '-' is not stdin"));
            }
            if words.get(1) == Some(&"reason") && words.contains(&"--reactive") {
                // Allowed only where the page says the observer lives in the
                // process that registered it; a separate CLI process sees nothing.
                let window = page
                    .lines()
                    .skip(line_no)
                    .take(12)
                    .collect::<Vec<_>>()
                    .join("\n");
                if !window.contains("process") {
                    problems.push(format!(
                        "{at}\n  --reactive must be explained as process-local"
                    ));
                }
            }
        }
    }
    assert!(
        problems.is_empty(),
        "stale book CLI examples:\n{}",
        problems.join("\n")
    );
}

#[cfg(feature = "reactive-reasoner")]
const LAB: &str = r#"
@prefix hw: <http://example.org/homelab/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
hw:korimako a hw:Host ; rdfs:label "korimako" .
hw:webproxy a hw:Container ; rdfs:label "webproxy" ; hw:runsOn hw:korimako .
hw:traefik a hw:WebApp ; rdfs:label "traefik" ; hw:runsOn hw:webproxy .
hw:grafana a hw:WebApp ; rdfs:label "grafana" ; hw:runsOn hw:webproxy .
hw:pihole a hw:Service ; rdfs:label "pihole" ; hw:runsOn hw:korimako .
"#;

#[cfg(feature = "reactive-reasoner")]
const RULES: &str = r#"
@prefix rule: <http://quipu.local/rule#> .
@prefix ex:   <http://example.org/rules/> .
ex:homelab a rule:RuleSet ; rule:defaultPrefix "http://example.org/homelab/" .
ex:runs_on_transitive a rule:Rule ;
    rule:id "runs_on_transitive" ;
    rule:head "runsOn(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?mid), runsOn(?mid, ?host)" .
"#;

/// The body of the rule-builder's Step 7 example, kept in lockstep with the
/// page. Returns (services on korimako now, services on korimako in the
/// hypothetical, services on korimako after speculate returns).
#[cfg(feature = "reactive-reasoner")]
fn rule_builder_speculate(store: &mut quipu::Store) -> quipu::error::Result<(usize, usize, usize)> {
    use quipu::reasoner::{evaluate, parse_rules};
    use quipu::{Datum, Op, Value};
    use std::sync::Arc;

    let ruleset = parse_rules(RULES, None).expect("rules parse");
    let now = "2026-04-04T00:00:00Z";

    // Materialise the closure once, then keep it current in THIS process:
    // speculate() commits its hypothetical write through transact(), which
    // runs registered observers inside the savepoint.
    evaluate(store, &ruleset, now).expect("evaluate");
    store.add_observer(Arc::new(quipu::ReactiveReasoner::new(ruleset)));

    // Hypothetical: retract every asserted runsOn edge into korimako.
    let korimako = store
        .lookup("http://example.org/homelab/korimako")?
        .expect("korimako");
    let runs_on = store
        .lookup("http://example.org/homelab/runsOn")?
        .expect("runsOn");
    let retractions: Vec<Datum> = store
        .current_facts()?
        .iter()
        .filter(|f| f.attribute == runs_on && f.value == Value::Ref(korimako))
        .map(|f| Datum {
            entity: f.entity,
            attribute: f.attribute,
            value: f.value.clone(),
            valid_from: now.into(),
            valid_to: None,
            op: Op::Retract,
        })
        .collect();

    // Base facts plus the companion inferred graph that holds derivations.
    let on_korimako = "PREFIX hw: <http://example.org/homelab/>
        SELECT DISTINCT ?svc
        FROM <urn:quipu:graph:root> FROM <urn:quipu:graph:root#inferred>
        WHERE { ?svc hw:runsOn hw:korimako }";

    let before = quipu::sparql_query(store, on_korimako)?.rows().len();
    // The callback receives &Store: read the hypothetical state, don't write.
    let during = store.speculate(&retractions, now, |s| {
        Ok(quipu::sparql_query(s, on_korimako)?.rows().len())
    })?;
    let after = quipu::sparql_query(store, on_korimako)?.rows().len();
    Ok((before, during, after))
}

#[cfg(feature = "reactive-reasoner")]
#[test]
fn rule_builder_speculate_example_runs_and_leaves_the_store_unchanged() {
    let mut store = quipu::Store::open_in_memory().unwrap();
    quipu::ingest_rdf(
        &mut store,
        LAB.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-04-01T00:00:00Z",
        None,
        None,
    )
    .expect("load lab data");
    let (before, during, after) = rule_builder_speculate(&mut store).unwrap();
    // webproxy and pihole directly, traefik and grafana derived via webproxy.
    assert_eq!(before, 4);
    // With the direct edges gone the derived ones are withdrawn too.
    assert_eq!(during, 0);
    assert_eq!(after, before, "speculate must roll back");
}
