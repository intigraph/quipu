use super::*;

fn shard(name: &str, mode: &str, rows: Vec<Value>) -> (Shard, Value) {
    (
        Shard {
            graph: name.into(),
            source: "main".into(),
            path: "shared.db".into(),
        },
        json!({"ranking":mode,"results":Value::Array(rows)}),
    )
}

fn merge(shards: Vec<(Shard, Value)>, alpha: f64) -> Value {
    responses(
        &Store::open_in_memory().unwrap(),
        &json!({"query":"blue whale","alpha":alpha,"verbose":true,"limit":5,"rrf_k":60}),
        shards,
    )
    .unwrap()
}

#[test]
fn strong_graph_can_fill_the_page_in_every_mode_under_renaming() {
    for mode in ["semantic", "keyword", "hybrid"] {
        for reverse in [false, true] {
            let mut shards = Vec::new();
            for g in 0..5 {
                let name = if reverse { g } else { 4 - g };
                let mut rows = Vec::new();
                for i in 0..if g == 0 { 5 } else { 1 } {
                    let strength = if g == 0 { 9 - i } else { 5 - g };
                    let mut row = json!({"entity":format!("urn:{name}:{}",if reverse {9-i} else {i}),
                        "text":strength,"score":strength});
                    if mode != "keyword" {
                        row["similarity"] = json!(strength as f64 / 10.);
                    }
                    if mode != "semantic" {
                        row["bm25"] = json!(-strength);
                    }
                    if mode == "hybrid" {
                        row["score"] = json!(1. / (61 + i) as f64);
                    }
                    rows.push(row);
                }
                shards.push(shard(&format!("urn:g{name}"), mode, rows));
            }
            if reverse {
                shards.reverse();
            }
            let out = merge(shards, 0.5);
            let strengths: Vec<_> = out["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["text"].as_i64().unwrap())
                .collect();
            assert_eq!(strengths, [9, 8, 7, 6, 5], "{mode}");
        }
    }
}

#[test]
fn hybrid_fuses_global_ranks_with_ties_and_missing_legs() {
    let run = |alpha| {
        merge(
            vec![
                shard(
                    "a",
                    "hybrid",
                    vec![
                        json!({"entity":"a","similarity":0.9,"score":0.01}),
                        json!({"entity":"b","bm25":-5,"score":0.009}),
                    ],
                ),
                shard(
                    "z",
                    "hybrid",
                    vec![json!({"entity":"z","similarity":0.9,"bm25":-4,"score":0.008})],
                ),
            ],
            alpha,
        )
    };
    let out = run(0.75);
    let top = &out["results"][0];
    assert_eq!(top["entity"], "z");
    assert!((top["score"].as_f64().unwrap() - (0.75 / 61. + 0.25 / 62.)).abs() < 1e-12);
    assert_eq!(top["evidence_score"], 0.008);
    assert_eq!(top["provenance"][0]["rank"], 1);
    assert_eq!(out["results"][1]["entity"], "a");
    assert_eq!(run(0.25)["results"][1]["entity"], "b");
}

#[test]
fn separate_indexes_ignore_bm25_scale() {
    let mut weak = shard(
        "a",
        "keyword",
        vec![json!({"entity":"a","bm25":-999,"score":999,"text":"blue ocean"})],
    );
    weak.0.path = "other.db".into();
    let strong = shard(
        "z",
        "keyword",
        vec![json!({"entity":"z","bm25":-0.01,"score":0.01,"text":"blue whale"})],
    );
    let out = merge(vec![weak, strong], 0.5);
    assert_eq!(out["results"][0]["entity"], "z");
}

#[test]
fn single_response_keeps_local_order_and_rrf_even_if_cosine_disagrees() {
    for mode in ["semantic", "keyword", "hybrid"] {
        let out = merge(
            vec![shard(
                "g",
                mode,
                vec![
                    json!({"entity":"z","similarity":0.1,"bm25":-1,"score":0.9}),
                    json!({"entity":"a","similarity":0.9,"bm25":-9,"score":0.1}),
                ],
            )],
            0.5,
        );
        assert_eq!(out["results"][0]["entity"], "z");
        assert_eq!(out["results"][1]["score"], json!(1. / 62.));
    }
}
