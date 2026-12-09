//! Post-state SHACL context cost of one hot repository node.
//!
//! Every GitHub delivery names one repository: the repository carries one
//! `prov:wasGeneratedBy` value per delivery and receives incoming
//! `inGitHubRepository` edges from every activity and run. A write that names
//! it loads both sets as incremental validation context, so the context size
//! grows with the delivery history. This measures what the gate loads, the
//! time per write, and the process resident-set peak during writes.
use super::github_scaling_tests::{GRAPH, NS, episode, fixture};
use crate::{Store, Value};
use std::time::Instant;

const TS: &str = "2026-12-01T00:00:00Z";
/// The original global plan loaded every fact of this object target.
/// A sequence path leaves that plan unbounded; per-focus loading can now
/// narrow the context without adding a value-set constraint.
const OBJECT_TARGET: &str = "@prefix github: <https://example.org/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
github:RepositoryEdgeTargetShape a sh:NodeShape ;
    sh:targetObjectsOf github:inGitHubRepository ;
    sh:nodeKind sh:IRI .
github:RepositoryUnboundedShape a sh:NodeShape ;
    sh:targetClass github:GitHubRepository ;
    sh:property [ sh:path ( github:hotNodeA github:hotNodeB ) ; sh:nodeKind sh:IRI ] .";

/// A repository with `outgoing` distinct provenance values and `incoming`
/// distinct repository edges, inserted below the write path.
fn hot_node(outgoing: usize, incoming: usize) -> (tempfile::TempDir, Store) {
    let (dir, mut store) = fixture(0);
    store.load_shapes("hot-node", OBJECT_TARGET, TS).unwrap();
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let repo = store
        .lookup(&format!("{NS}github.R_repo"))
        .unwrap()
        .unwrap();
    let provenance = store
        .intern("http://www.w3.org/ns/prov#wasGeneratedBy")
        .unwrap();
    let edge = store.intern(&format!("{NS}inGitHubRepository")).unwrap();
    let tx = store.latest_tx_id().unwrap();
    store.conn.execute_batch("BEGIN").unwrap();
    let mut insert = store
        .conn
        .prepare("INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,?6,1)")
        .unwrap();
    for i in 0..outgoing {
        let source = store.intern(&format!("{NS}source-{i}")).unwrap();
        insert
            .execute(rusqlite::params![
                repo,
                provenance,
                Value::Ref(source).to_bytes(),
                graph,
                tx,
                TS
            ])
            .unwrap();
    }
    for i in 0..incoming {
        let member = store.intern(&format!("{NS}member-{i}")).unwrap();
        insert
            .execute(rusqlite::params![
                member,
                edge,
                Value::Ref(repo).to_bytes(),
                graph,
                tx,
                TS
            ])
            .unwrap();
    }
    drop(insert);
    store.conn.execute_batch("COMMIT").unwrap();
    (dir, store)
}

/// `VmRSS` and `VmHWM` of this process, in KiB.
fn rss_kib() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse().ok())
            .unwrap_or(0)
    };
    (field("VmRSS:"), field("VmHWM:"))
}

/// Reset `VmHWM` to the current resident set so the peak covers writes only.
fn reset_peak() {
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

fn env(name: &str, default: usize) -> usize {
    std::env::var(name).map_or(default, |s| s.parse().unwrap())
}

#[test]
#[ignore = "explicit hot repository node context benchmark"]
fn github_hot_node_context_bench() {
    let outgoing = env("HOT_NODE_OUTGOING", 100_000);
    let incoming = env("HOT_NODE_INCOMING", 175_000);
    let samples = env("HOT_NODE_SAMPLES", 10);
    assert!(samples > 0);
    let (_dir, mut store) = hot_node(outgoing, incoming);
    let (before, _) = rss_kib();
    reset_peak();
    let mut seconds = Vec::new();
    let mut facts = Vec::new();
    for n in 0..=samples {
        store.take_poststate_profile();
        let started = Instant::now();
        let result = crate::tool_episode(&mut store, &episode(1_000_000 + n));
        let elapsed = started.elapsed().as_secs_f64();
        let profile = store.take_poststate_profile();
        match result {
            Ok(value) => assert_eq!(value["outcome"], "created"),
            Err(error) => {
                println!(
                    "hot_node outgoing={outgoing} incoming={incoming} refused={error} check_facts={}",
                    profile.check_facts
                );
                return;
            }
        }
        if n > 0 {
            seconds.push(elapsed);
            facts.push(profile.check_facts);
        }
        eprintln!(
            "hot_node sample={n} total_s={elapsed:.4} check_s={:.4} validate_s={:.4} check_facts={}",
            profile.check.as_secs_f64(),
            profile.check_validate.as_secs_f64(),
            profile.check_facts
        );
    }
    let (after, peak) = rss_kib();
    seconds.sort_by(f64::total_cmp);
    println!(
        "hot_node outgoing={outgoing} incoming={incoming} samples={samples} \
         check_facts_max={} median_s={:.4} max_s={:.4} rss_before_mib={} \
         rss_after_mib={} rss_peak_mib={} peak_over_before_mib={}",
        facts.iter().max().unwrap(),
        seconds[seconds.len() / 2],
        seconds[seconds.len() - 1],
        before / 1024,
        after / 1024,
        peak / 1024,
        peak.saturating_sub(before) / 1024
    );
}

#[test]
fn a_hot_repository_above_the_former_budget_is_admitted() {
    // 50k outgoing + 60k incoming loads about 110k facts, over the former
    // 100,000-fact budget, which refused this delivery with `cannot verify`.
    let (_dir, mut store) = hot_node(50_000, 60_000);
    store.take_poststate_profile();
    use crate::store::shacl_focus_context::{FocusMode, with_focus_mode};
    // Preserve the budget regression even when the default loader narrows.
    let result = with_focus_mode(FocusMode::Full, || {
        crate::tool_episode(&mut store, &episode(1_000_000))
    })
    .unwrap();
    assert_eq!(result["outcome"], "created");
    assert!(store.take_poststate_profile().check_facts > 110_000);
    let result = crate::tool_episode(&mut store, &episode(1_000_001)).unwrap();
    assert_eq!(result["outcome"], "created");
    assert!(store.take_poststate_profile().check_facts < 100_000);
}
