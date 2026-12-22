//! Offline controls with replayable ROOT documents in both arms.
use super::*;
mod grid;

#[derive(Clone, Copy)]
struct Strict {
    alias: bool,
    seed_count: usize,
    hops: usize,
    direction: &'static str,
    broad: bool,
    inference: u8,
    expanded: bool,
}

const ON: Strict = Strict {
    alias: false,
    seed_count: 3,
    hops: 2,
    direction: "both",
    broad: false,
    inference: 3,
    expanded: false,
};

type Arm = (String, Variant, Option<Strict>);

fn prepare_store(facts: &[Value], at: &str) -> Store {
    let mut store = indexed_store(facts, at, |s, id, _| {
        crate::embedding::root_text_at(s, id, Some(at)).unwrap()
    });
    store.search_config_mut().neighborhood = true;
    store.search_config_mut().anchored = true;
    let mut ttl = String::new();
    for f in facts {
        let p = string(&f[2]);
        if matches!(p, "subClassOf" | "subPropertyOf") {
            let s = string(&f[1]);
            let o = string(&f[3]).strip_prefix('@').unwrap();
            ttl.push_str(&format!(
                "<{NS}{s}> <http://www.w3.org/2000/01/rdf-schema#{p}> <{NS}{o}> .\n"
            ));
        }
    }
    if ttl.is_empty() {
        ttl.push_str("<urn:fixture> a <http://www.w3.org/2002/07/owl#Ontology> .");
    }
    store.load_ontology("fixture", &ttl, at).unwrap();
    store
}

fn strict_call(
    store: &Store,
    arm: &Arm,
    seed: &str,
    query: &str,
    at: &str,
    facts: &[Value],
) -> Value {
    let start = Instant::now();
    let (_, v, Some(s)) = arm else { unreachable!() };
    let seed = if s.alias {
        grid::alias(seed, facts)
    } else {
        seed
    };
    let mut via = vec!["affects"];
    if s.broad {
        via.extend(["latest", "dependsOn"]);
    }
    let input = json!({
        "graph":crate::schema::ROOT_GRAPH_IRI, "mode":"hybrid", "query":query,
        "valid_at":at, "embedding":vector(query),"limit":v.limit,"alpha":v.alpha,
        "fusion":v.fusion,"rrf_k":v.k,"explain":s.expanded,
        "neighborhood":{"scope":"strict","seed_query":seed,"seed_limit":s.seed_count,
            "max_hops":s.hops,"direction":s.direction,
            "via":via.iter().map(|p|format!("{NS}{p}")).collect::<Vec<_>>()},
        "ontology":{"names":["fixture"],"types":[format!("{NS}Decision")],
            "include_subclasses":s.inference & 1 != 0,
            "include_subproperties":s.inference & 2 != 0,
            "include_inverse_properties":s.inference & 4 != 0}
    });
    let out = tool_search(store, &input).unwrap();
    let n = &out["neighborhood"];
    assert_eq!(out["ranking"], "hybrid");
    assert_eq!(out["context"]["contract"], "quipu-context/v1");
    assert_eq!(n["contract"], "quipu-neighborhood/v1");
    assert_eq!(n["candidate_limit"], 4 * v.limit);
    assert_eq!(n["unsupported_count"], 0, "{out}");
    for row in out["context_results"].as_array().unwrap() {
        assert!(!row["support"].as_array().unwrap().is_empty());
    }
    let mut result = scored_call(&out, facts, start);
    assert_eq!(n["truncated"], false);
    if s.expanded {
        // Charge the expanded map only for keys reachable from admitted rows.
        let mut evidence = serde_json::Map::new();
        for row in out["context_results"].as_array().unwrap() {
            let ex = &row["explain"];
            let mut include = |key: &Value| {
                let key = string(key);
                let entry = &out["evidence"][key];
                assert_eq!(crate::neighborhood::evidence_key(entry), key);
                evidence.insert(key.to_owned(), entry.clone());
            };
            include(&ex["seed_fact"]);
            for key in row["support"].as_array().unwrap() {
                include(key);
            }
            for step in ex["path"]
                .as_array()
                .unwrap()
                .iter()
                .chain(ex.get("type_proof"))
            {
                include(&step["fact"]);
                for key in step["axioms"].as_array().unwrap() {
                    include(key);
                }
            }
        }
        result["tokens"] =
            json!(number(&result["tokens"]) + serde_json::to_vec(&evidence).unwrap().len() as u64);
        result["us"] = json!(start.elapsed().as_micros());
    }
    result["walk"] = n.clone();
    result
}

fn trial(suite: &Value, arms: &[Arm]) -> Vec<Value> {
    let limits = Limits::frozen();
    let workload: Value = serde_json::from_str(WORKLOAD).unwrap();
    let warm = number(&workload["warmups"]);
    let mut runs = vec![];
    for task in suite["tasks"].as_array().unwrap() {
        let facts = slice(suite, string(&task[2]));
        let at = format!("{}T00:00:00Z", string(&task[2]));
        let barrier = std::sync::Barrier::new(limits.readers);
        let run = |reader_id: usize| {
            let mut store = prepare_store(&facts, &at);
            let mut rows = vec![];
            barrier.wait();
            for round in 0..warm + number(&workload["repeats"]) {
                for i in 0..arms.len() {
                    let arm = &arms[if round % 2 == 0 {
                        i
                    } else {
                        arms.len() - 1 - i
                    }];
                    let (label, v, s) = arm;
                    store.search_config_mut().oversample_factor = v.depth;
                    let calls: Vec<_> = [1, 5]
                        .into_iter()
                        .filter_map(|k| task[k].as_str())
                        .take(v.calls)
                        .map(|q| {
                            if s.is_some() {
                                strict_call(&store, arm, string(&task[1]), q, &at, &facts)
                            } else {
                                call(&store, *v, q, &at, &facts)
                            }
                        })
                        .collect();
                    if round < warm {
                        continue;
                    }
                    let (answer, citations) = reader(string(&task[0]), &calls, &facts);
                    let success = score_slice(task, &answer, &citations, &calls, &limits, &facts);
                    let retrieval =
                        (!task[3].is_null()).then(|| tuning::retrieval(task, &calls, &facts));
                    rows.push(
                        json!({"project":suite["project"],"task":task[0],"reader":reader_id,
                        "round":round-warm,"mode":label,"calls":calls,"negative":task[3].is_null(),
                        "retrieval":retrieval,"success":success,"citations":citations}),
                    );
                }
            }
            rows
        };
        std::thread::scope(|scope| {
            let threads: Vec<_> = (0..limits.readers)
                .map(|i| scope.spawn(move || run(i)))
                .collect();
            for t in threads {
                runs.extend(t.join().unwrap());
            }
        });
    }
    runs
}

fn dev() -> Value {
    verify_fixture("dev", DEV, FROZEN_DEV);
    verify_fixture(
        "workload",
        WORKLOAD,
        include_bytes!("../../tests/fixtures/agent-search/frozen-v1/workload.json"),
    );
    serde_json::from_str(DEV).unwrap()
}

#[test]
#[ignore = "paired offline development comparison"]
fn paired_development() {
    let v = Variant::baseline("hybrid");
    let arms = [
        ("global".into(), v, None),
        ("off".into(), v, Some(Strict { inference: 0, ..ON })),
        ("on".into(), v, Some(ON)),
    ];
    let runs = trial(&dev(), &arms);
    for row in &runs {
        println!("{row}");
    }
    for (label, _, _) in arms {
        println!("{}", aggregate(&runs, &label, &Limits::frozen()));
    }
}

fn finalists() -> [Arm; 2] {
    [
        ("baseline".into(), Variant::baseline("keyword"), None),
        (
            "candidate".into(),
            Variant {
                fusion: "weighted",
                ..Variant::baseline("hybrid")
            },
            Some(Strict {
                alias: true,
                seed_count: 1,
                hops: 1,
                direction: "in",
                ..ON
            }),
        ),
    ]
}

#[test]
#[ignore = "offline comparison of frozen finalists"]
fn frozen_pair() {
    let suite = dev();
    let arms = finalists();
    let runs = trial(&suite, &arms);
    assert!(!runs.is_empty());
    for row in &runs {
        println!("{row}");
    }
    for (label, _, _) in arms {
        println!("{}", aggregate(&runs, &label, &Limits::frozen()));
    }
}

#[test]
fn strict_inference_reaches_the_decision_before_admission() {
    let task = &dev()["tasks"][1];
    assert_eq!(task[0], "intent");
    let facts = snapshot(string(&task[2]));
    let at = format!("{}T00:00:00Z", string(&task[2]));
    let store = prepare_store(&facts, &at);
    let seed = string(&task[1]);
    let v = Variant::baseline("hybrid");
    for inference in 0..4 {
        let arm = ("strict".into(), v, Some(Strict { inference, ..ON }));
        let first = strict_call(&store, &arm, seed, seed, &at, &facts);
        assert_eq!(first["admitted"], json!([]));
        if inference == 3 {
            assert_eq!(first["ranked"], json!(["ADR42"]));
            let second = strict_call(&store, &arm, seed, string(&task[5]), &at, &facts);
            assert_eq!(second["admitted"], json!(["ADR42"]));
            let calls = [first, second];
            let (answer, refs) = reader("intent", &calls, &facts);
            assert!(score(task, &answer, &refs, &calls, &Limits::frozen()));
        } else {
            assert_eq!(first["reason"], "no_eligible_entities");
            assert_eq!(first["ranked"], json!([]));
        }
    }
}
