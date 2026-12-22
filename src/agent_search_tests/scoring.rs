use super::{DEV, Value, json};

pub(super) fn string(v: &Value) -> &str {
    v.as_str().unwrap()
}
pub(super) fn number(v: &Value) -> u64 {
    v.as_u64().unwrap()
}

pub(super) struct Limits {
    pub readers: usize,
    calls: u64,
    tokens: u64,
    us: u64,
    per_call: bool,
    p95_us: u64,
}

const FREEZE: &str = include_str!("../../tests/fixtures/agent-search/limits-v2.json");

impl Limits {
    pub fn frozen() -> Self {
        let v: Value = serde_json::from_str(FREEZE).unwrap();
        assert_eq!(
            v,
            json!({
              "version": 2,
              "concurrency": 2,
              "max_calls_per_task": 2,
              "tokens_per_call": 2000,
              "include_proofs": true,
              "tokenizer": "compact-json-utf8-byte/v1",
              "warm_p95_ms": 1000,
              "call_deadline_ms": 1000,
              "consumers": ["quipu_search MCP", "st context", "cy context"],
              "synthetic_baseline_p95_ms": {"keyword": 1.925, "semantic": 2.696, "hybrid": 4.033},
              "certification": "deferred until first live warm measurement after flag enablement"
            }),
            "limits drift"
        );
        Self {
            readers: number(&v["concurrency"]) as usize,
            calls: number(&v["max_calls_per_task"]),
            tokens: number(&v["tokens_per_call"]),
            us: number(&v["call_deadline_ms"]) * 1000,
            p95_us: number(&v["warm_p95_ms"]) * 1000,
            per_call: true,
        }
    }

    fn within_tokens(&self, calls: &[Value]) -> bool {
        if self.per_call {
            calls.iter().all(|c| number(&c["tokens"]) <= self.tokens)
        } else {
            calls.iter().map(|c| number(&c["tokens"])).sum::<u64>() <= self.tokens
        }
    }

    pub fn from_trace(workload: &Value) -> Self {
        let sessions = workload["sessions"].as_array().unwrap();
        assert!(!sessions.is_empty());
        for row in sessions {
            assert!(number(&row["start_ms"]) < number(&row["end_ms"]));
            for field in ["calls", "tokens", "deadline_ms"] {
                assert!(number(&row[field]) > 0);
            }
        }
        let min = |key: &str| sessions.iter().map(|s| number(&s[key])).min().unwrap();
        let readers = sessions
            .iter()
            .map(|s| {
                let at = number(&s["start_ms"]);
                sessions
                    .iter()
                    .filter(|r| number(&r["start_ms"]) <= at && at < number(&r["end_ms"]))
                    .count()
            })
            .max()
            .unwrap();
        Self {
            readers,
            per_call: false,
            p95_us: min("deadline_ms").min(1000) * 1000,
            calls: min("calls").min(2),
            tokens: min("tokens").min(2000),
            us: min("deadline_ms").min(1000) * 1000,
        }
    }
}

pub(super) fn snapshot(day: &str) -> Vec<Value> {
    let suite: Value = serde_json::from_str(DEV).unwrap();
    slice(&suite, day)
}

pub(super) fn slice(suite: &Value, day: &str) -> Vec<Value> {
    assert!(day <= string(&suite["snapshot"]));
    suite["facts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| {
            f[4].as_str().is_none_or(|start| start <= day)
                && f[5].as_str().is_none_or(|end| day < end)
        })
        .cloned()
        .collect()
}

fn received(calls: &[Value], id: &Value) -> bool {
    calls
        .iter()
        .any(|c| c["proof"].as_array().unwrap().contains(id))
}

// Extractive reader. It sees only delivered facts and the question class.
pub(super) fn reader(kind: &str, calls: &[Value], facts: &[Value]) -> (Value, Vec<Value>) {
    let mut refs = vec![];
    let mut get = |s: &str, p: &str| {
        let f = facts
            .iter()
            .find(|f| f[1] == s && f[2] == p && received(calls, &f[0]))?;
        refs.push(f[0].clone());
        Some(string(&f[3]))
    };
    let mut extract = || -> Option<&str> {
        match kind {
            "why" | "intent" => {
                let choice = facts
                    .iter()
                    .find(|f| f[2] == "replaces" && received(calls, &f[0]))?;
                let s = string(&choice[1]);
                get(s, "replaces")?;
                let class = get(s, "type")?.strip_prefix('@')?;
                if get(class, "subClassOf")? != "@Decision"
                    || get("replaces", "subPropertyOf")? != "@affects"
                {
                    return None;
                }
                get(s, "comment")
            }
            "policy" => {
                get("Deployment", "ran")?;
                get("Policy", "version")
            }
            "handoff" => {
                let d = get("Handoff", "latest")?.strip_prefix('@')?;
                get(d, "open")?;
                let dependency = get(d, "dependsOn")?.strip_prefix('@')?;
                get(dependency, "unresolved")
            }
            "cost" => get("EmbeddingEngine", "measuredCostChange"),
            _ => return None,
        }
    };
    match extract() {
        Some(answer) => (json!(answer), refs),
        None => (Value::Null, vec![]),
    }
}

pub(super) fn score(
    task: &Value,
    answer: &Value,
    citations: &[Value],
    calls: &[Value],
    limits: &Limits,
) -> bool {
    let valid = snapshot(string(&task[2]));
    score_slice(task, answer, citations, calls, limits, &valid)
}

pub(super) fn score_slice(
    task: &Value,
    answer: &Value,
    citations: &[Value],
    calls: &[Value],
    limits: &Limits,
    valid: &[Value],
) -> bool {
    if calls.is_empty()
        || calls.len() as u64 > limits.calls
        || !limits.within_tokens(calls)
        || calls
            .iter()
            .any(|c| c["partial"] != false || number(&c["us"]) > limits.us)
        || *answer != task[3]
    {
        return false;
    }
    let gold = task[4].as_array().unwrap();
    calls
        .iter()
        .flat_map(|c| c["proof"].as_array().unwrap())
        .all(|id| valid.iter().any(|f| f[0] == *id))
        && gold
            .iter()
            .all(|id| citations.contains(id) && received(calls, id))
        && citations.iter().all(|id| gold.contains(id))
}

pub(super) fn aggregate(runs: &[Value], mode: &str, limits: &Limits) -> Value {
    let paired: Vec<_> = runs.iter().filter(|r| r["mode"] == mode).collect();
    let mut times = vec![];
    let mut max_calls = 0;
    let mut max_tokens = 0;
    let mut max_call_tokens = 0;
    let mut total_tokens = 0;
    let mut tokens_ok = true;
    let mut counts = [0; 2];
    let mut wins = [0; 2];
    for run in paired {
        let calls = run["calls"].as_array().unwrap();
        let i = usize::from(run["negative"] == true);
        counts[i] += 1;
        wins[i] += i32::from(run["success"] == true);
        times.extend(calls.iter().map(|c| number(&c["us"])));
        tokens_ok &= limits.within_tokens(calls);
        let task_tokens = calls.iter().map(|c| number(&c["tokens"])).sum::<u64>();
        total_tokens += task_tokens;
        max_tokens = max_tokens.max(task_tokens);
        for c in calls {
            max_call_tokens = max_call_tokens.max(number(&c["tokens"]));
        }
        max_calls = max_calls.max(calls.len());
    }
    times.sort_unstable();
    let p95 = times[(95 * times.len()).div_ceil(100) - 1];
    let max_us = *times.last().unwrap();
    json!({"baseline":mode,"token_scope":if limits.per_call {"call"} else {"task"},
        "max_call_tokens":max_call_tokens,"total_tokens":total_tokens,"warm_p95_met":p95<=limits.p95_us,
        "limits":[limits.calls,limits.tokens,limits.us],"readers":limits.readers,"warm_calls":times.len(),"p95_us":p95,"max_us":max_us,
        "max_task_calls":max_calls,"max_task_tokens":max_tokens,"answerable":[wins[0],counts[0]],
        "abstention":[wins[1],counts[1]],"within_budget":max_us<=limits.us && max_calls as u64<=limits.calls && tokens_ok && p95<=limits.p95_us})
}

#[test]
fn one_late_call_exceeds_budget_even_when_p95_passes() {
    let limits = Limits::from_trace(&serde_json::from_str(super::WORKLOAD).unwrap());
    let mut runs = vec![json!({"mode":"hybrid","calls":[{"us":10,"tokens":1}]}); 60];
    runs[0]["calls"][0]["us"] = json!(limits.us);
    assert_eq!(aggregate(&runs, "hybrid", &limits)["within_budget"], true);

    runs[0]["calls"][0]["us"] = json!(limits.us + 1);
    let summary = aggregate(&runs, "hybrid", &limits);
    assert_eq!(summary["p95_us"], 10);
    assert_eq!(summary["max_us"], limits.us + 1);
    assert_eq!(summary["within_budget"], false);
}

#[test]
fn frozen_proof_and_limits() {
    let limits = Limits::from_trace(&serde_json::from_str(super::WORKLOAD).unwrap());
    assert_eq!(
        (limits.readers, limits.calls, limits.tokens, limits.us),
        (2, 2, 2000, 1_000_000)
    );
    let limits = Limits::frozen();
    let suite: Value = serde_json::from_str(DEV).unwrap();
    for task in suite["tasks"].as_array().unwrap() {
        let gold = task[4].as_array().unwrap();
        let mut call = json!({"us":1_000_000,"tokens":2000,"proof":gold,"partial":false});
        let calls = vec![call.clone(); 2];
        let (answer, refs) = reader(string(&task[0]), &calls, &snapshot(string(&task[2])));
        assert!(score(task, &answer, &refs, &calls, &limits));
        assert!(!score(
            task,
            &json!("Reduce inference costs"),
            gold,
            &calls,
            &limits
        ));
        assert!(!score(task, &answer, gold, &vec![call.clone(); 3], &limits));
        if !gold.is_empty() {
            assert!(!score(task, &answer, &gold[1..], &calls, &limits));
            call["proof"] = json!([]);
            assert!(!score(task, &answer, gold, &[call.clone()], &limits));
        }
        let mut stale = calls[0].clone();
        let expired = if task[0] == "policy" { "p3" } else { "p2" };
        stale["proof"].as_array_mut().unwrap().push(json!(expired));
        assert!(!score(task, &answer, gold, &[stale], &limits));
        for (key, value) in [
            ("us", json!(1_000_001)),
            ("partial", json!(true)),
            ("tokens", json!(2001)),
            ("proof", json!(["unknown"])),
        ] {
            let mut bad = calls[0].clone();
            bad[key] = value;
            assert!(!score(task, &answer, gold, &[bad], &limits));
        }
    }
}

#[test]
fn two_full_packets_pass_only_the_per_call_freeze() {
    let old = Limits::from_trace(&serde_json::from_str(super::WORKLOAD).unwrap());
    let current = Limits::frozen();
    let task = json!(["cost", "Measured savings?", "2026-04-01", null, []]);
    for (a, b, expected) in [(2000, 2000, true), (2001, 1, false), (1, 2001, false)] {
        let calls = [a, b].map(|tokens| json!({"tokens":tokens,"us":1,"partial":false,"proof":[]}));
        let runs = [json!({"mode":"hybrid","calls":calls})];
        for (limits, ok) in [(&old, false), (&current, expected)] {
            assert_eq!(score(&task, &Value::Null, &[], &calls, limits), ok);
            let result = aggregate(&runs, "hybrid", limits);
            assert_eq!(result["within_budget"], ok);
            assert_eq!(result["max_task_tokens"], a + b);
            assert_eq!(result["max_call_tokens"], a.max(b));
        }
    }
}
