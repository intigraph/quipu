use super::*;

fn measure(arms: Vec<Arm>) {
    let runs = trial(&dev(), &arms);
    for (label, _, _) in arms {
        let mut report = aggregate(&runs, &label, &Limits::frozen());
        let mut quality = [0.; 2];
        for row in runs
            .iter()
            .filter(|r| r["mode"] == label && r["negative"] == false)
        {
            for (i, sum) in quality.iter_mut().enumerate() {
                *sum += row["retrieval"][i].as_f64().unwrap();
            }
            for c in row["calls"].as_array().unwrap() {
                let w = &c["walk"];
                assert!(number(&w["reached"]) < 500 && number(&w["scanned_edges"]) < 50);
                assert!(number(&w["eligible"]) < 10 && w["truncated"] == false);
            }
        }
        report["quality_sums"] = json!(quality);
        println!("{report}");
    }
}

#[test]
#[ignore = "development only"]
fn walk_grid() {
    let mut arms = vec![];
    let v = Variant::baseline("hybrid");
    for seed_count in [1, 3, 5, 10] {
        for hops in 1..=4 {
            arms.push((
                format!("s{seed_count}h{hops}"),
                v,
                Some(Strict {
                    seed_count,
                    hops,
                    alias: true,
                    ..ON
                }),
            ));
        }
    }
    for seed_count in [1, 3] {
        for hops in 1..=4 {
            for direction in ["both", "in", "out"] {
                for broad in [false, true] {
                    for inference in 0..8 {
                        arms.push((
                            format!("s{seed_count}h{hops}-{direction}-{broad}-{inference}"),
                            v,
                            Some(Strict {
                                seed_count,
                                hops,
                                direction,
                                broad,
                                inference,
                                alias: true,
                                ..ON
                            }),
                        ));
                    }
                }
            }
        }
    }
    measure(arms);
}

#[test]
#[ignore = "development only"]
fn fusion_grid() {
    let mut arms = vec![];
    for direction in ["in", "both"] {
        let strict = Strict {
            seed_count: 1,
            hops: 1,
            direction,
            alias: true,
            ..ON
        };
        for alpha in [0.25, 0.5, 0.75] {
            for (fusion, k) in [("rrf", 10), ("rrf", 30), ("rrf", 60), ("weighted", 60)] {
                let v = Variant {
                    alpha,
                    k,
                    fusion,
                    ..Variant::baseline("hybrid")
                };
                arms.push((format!("{direction}-{alpha}-{fusion}-{k}"), v, Some(strict)));
            }
        }
    }
    measure(arms);
}

#[test]
#[ignore = "development only"]
fn agent_grid() {
    let mut arms = vec![];
    for direction in ["in", "both"] {
        for limit in [5, 10, 20] {
            for calls in [1, 2] {
                for expanded in [false, true] {
                    let strict = Strict {
                        seed_count: 1,
                        hops: 1,
                        direction,
                        expanded,
                        alias: true,
                        ..ON
                    };
                    for fusion in ["rrf", "weighted"] {
                        let v = Variant {
                            fusion,
                            limit,
                            calls,
                            ..Variant::baseline("hybrid")
                        };
                        arms.push((
                            format!("{direction}-{limit}-{calls}-{expanded}-{fusion}"),
                            v,
                            Some(strict),
                        ));
                    }
                }
            }
        }
    }
    measure(arms);
}

// Offline alias index. Require an unambiguous title token and keep ranking
// text unchanged. This adapter never adds a fact to the retrieval corpus.
pub(super) fn alias<'a>(query: &'a str, facts: &'a [Value]) -> &'a str {
    let mut labels = facts
        .iter()
        .filter(|f| f[2] == "label")
        .map(|f| string(&f[3]))
        .filter(|label| {
            label.split_whitespace().any(|word| {
                query
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|token| word.eq_ignore_ascii_case(token))
            })
        });
    match (labels.next(), labels.next()) {
        (Some(title), None) => title,
        _ => query,
    }
}

#[test]
#[ignore = "development only"]
fn seed_grid() {
    let suite = dev();
    for limit in [1, 3, 5, 10] {
        for use_alias in [false, true] {
            let mut hits = vec![];
            for task in suite["tasks"].as_array().unwrap() {
                let facts = snapshot(string(&task[2]));
                let at = format!("{}T00:00:00Z", string(&task[2]));
                let store = prepare_store(&facts, &at);
                let q = string(&task[1]);
                let query = if use_alias { alias(q, &facts) } else { q };
                let (rows, guard) = store.title_seed_hits(query, limit, Some(&at)).unwrap();
                assert!(!guard);
                hits.push(rows.len());
            }
            println!("seed_count={limit} alias={use_alias} hits={hits:?}");
        }
    }
}

#[test]
#[ignore = "development only"]
fn global_finalists() {
    let v = Variant::baseline("hybrid");
    let arms = [
        ("global".into(), v, None),
        (
            "weighted".into(),
            Variant {
                fusion: "weighted",
                depth: 2,
                limit: 10,
                ..v
            },
            None,
        ),
        ("semantic".into(), Variant::baseline("semantic"), None),
        ("keyword".into(), Variant::baseline("keyword"), None),
    ];
    let runs = trial(&dev(), &arms);
    for (label, _, _) in arms {
        println!("{}", aggregate(&runs, &label, &Limits::frozen()));
    }
}
