use super::*;

#[derive(Clone, Copy)]
pub(super) struct Variant {
    pub mode: &'static str,
    pub alpha: f64,
    pub fusion: &'static str,
    pub k: usize,
    pub depth: usize,
    pub limit: usize,
    pub calls: usize,
}

impl Variant {
    pub fn baseline(mode: &'static str) -> Self {
        Self {
            mode,
            alpha: 0.5,
            fusion: "rrf",
            k: 60,
            depth: crate::config::DEFAULT_OVERSAMPLE_FACTOR,
            limit: 20,
            calls: 2,
        }
    }

    pub fn label(self) -> String {
        if self.mode != "hybrid"
            || (self.alpha == 0.5
                && self.k == 60
                && self.depth == crate::config::DEFAULT_OVERSAMPLE_FACTOR
                && self.limit == 20
                && self.calls == 2)
        {
            return self.mode.into();
        }
        format!(
            "{}-{}-a{}-d{}-top{}-c{}",
            self.fusion, self.k, self.alpha, self.depth, self.limit, self.calls
        )
    }
}

fn grid() -> Vec<Variant> {
    let mut variants = MODES.map(Variant::baseline).to_vec();
    for alpha in [0.25, 0.5, 0.75] {
        for (fusion, k) in [("rrf", 10), ("rrf", 30), ("rrf", 60), ("weighted", 60)] {
            for depth in [2, 4, 8] {
                for limit in [5, 10, 20] {
                    for calls in [1, 2] {
                        variants.push(Variant {
                            mode: "hybrid",
                            alpha,
                            fusion,
                            k,
                            depth,
                            limit,
                            calls,
                        });
                    }
                }
            }
        }
    }
    variants
}

// Binary relevance over unique required subjects. Schema attachments are
// delivered proofs, but are never indexed as retrieval candidates.
pub(super) fn retrieval(task: &Value, calls: &[Value], facts: &[Value]) -> (f64, f64) {
    let gold = task[4].as_array().unwrap();
    let subjects: std::collections::BTreeSet<_> = facts
        .iter()
        .filter(|f| {
            gold.contains(&f[0]) && !matches!(string(&f[2]), "subClassOf" | "subPropertyOf")
        })
        .map(|f| string(&f[1]))
        .collect();
    assert!(!subjects.is_empty());
    let mut seen = std::collections::BTreeSet::new();
    let ranked = calls
        .iter()
        .flat_map(|c| c["ranked"].as_array().unwrap())
        .map(string)
        .filter(|id| seen.insert(*id));
    let discount = |i: usize| 1.0 / ((i + 2) as f64).log2();
    let dcg: f64 = ranked
        .enumerate()
        .filter(|(_, id)| subjects.contains(id))
        .map(|(i, _)| discount(i))
        .sum();
    let admitted = calls
        .iter()
        .flat_map(|c| c["admitted"].as_array().unwrap())
        .map(string)
        .collect::<std::collections::BTreeSet<_>>();
    (
        dcg / (0..subjects.len()).map(discount).sum::<f64>(),
        subjects.intersection(&admitted).count() as f64 / subjects.len() as f64,
    )
}

#[test]
#[ignore = "offline development grid"]
fn development_grid() {
    verify_fixture("dev", DEV, FROZEN_DEV);
    verify_fixture(
        "workload",
        WORKLOAD,
        include_bytes!("../../tests/fixtures/agent-search/frozen-v1/workload.json"),
    );
    let workload = serde_json::from_str(WORKLOAD).unwrap();
    let limits = Limits::frozen();
    let variants = grid();
    let runs = paired_runs(&workload, &limits, &variants, false);
    for variant in variants {
        let label = variant.label();
        let mut summary = aggregate(&runs, &label, &limits);
        let mut count = 0;
        let mut ndcg = 0.0;
        let mut recall = 0.0;
        for run in runs
            .iter()
            .filter(|r| r["mode"] == label && r["negative"] == false)
        {
            count += 1;
            ndcg += run["retrieval"][0].as_f64().unwrap();
            recall += run["retrieval"][1].as_f64().unwrap();
        }
        summary["ndcg"] = json!(ndcg / f64::from(count));
        summary["admitted_recall"] = json!(recall / f64::from(count));
        println!("{summary}");
    }
}

#[test]
fn grid_covers_distinct_controls_and_counts_each_subject_once() {
    let labels = grid()
        .into_iter()
        .map(Variant::label)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(labels.len(), 219);
    let task = json!(["why", "q", "date", "answer", ["1", "2", "3", "4"]]);
    let facts = json!([
        ["1", "A", "label"],
        ["2", "A", "comment"],
        ["3", "B", "label"],
        ["4", "C", "subClassOf"]
    ]);
    let calls = [
        json!({"ranked":["A","A"],"admitted":["A"]}),
        json!({"ranked":["A","B"],"admitted":["A"]}),
    ];
    assert_eq!(
        retrieval(&task, &calls, facts.as_array().unwrap()),
        (1.0, 0.5)
    );
}
