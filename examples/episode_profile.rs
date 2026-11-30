//! Offline synthetic episode localization; source packet, execution needs admission.
//! No file-backed store, model, network, production configuration, or HTTP path.
//! Run only under the separately admitted HOME/resource/serial wrapper.
use std::collections::BTreeSet;
use std::time::Instant;

use quipu::episode::{Episode, IngestOutcome, ingest_episode_outcome};
use quipu::write_observation::{Observation, Path};
use quipu::{Datum, Op, Store};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const NS: &str = "https://example.invalid/profile/";
const TS: &str = "2026-01-01T00:00:00Z";
const SHAPES: [&str; 4] = ["fresh", "same_description", "revised_description", "noop"];

fn episode_json(shape: &str, old: bool) -> Value {
    let description = match (shape, old) {
        ("fresh", _) => None,
        ("revised_description", true) => Some("old synthetic description"),
        _ => Some("fixed synthetic description"),
    };
    let mut node = json!({"name":"target","type":"SyntheticType"});
    if let Some(description) = description {
        node["description"] = json!(description);
    }
    json!({
        "name":"measured", "source":"synthetic-profile", "group_id":"synthetic",
        "episode_body": if old && shape != "noop" { "old body" } else { "fixed body" },
        "nodes":[node], "edges":[]
    })
}

fn episode(shape: &str, old: bool) -> Episode {
    serde_json::from_value(episode_json(shape, old)).expect("fixed synthetic episode schema")
}

fn fixture(n: usize, shape: &str) -> quipu::Result<Store> {
    let mut store = Store::open_in_memory()?;
    store.set_base_ns(NS);
    // Defaults remain intact. This baseline installs no embedding provider,
    // reactive observer or loaded shapes; it cannot certify their production cost.
    if n > 0 {
        let attribute = store.intern(&format!("{NS}value"))?;
        let mut datums = Vec::with_capacity(n);
        for i in 0..n {
            datums.push(Datum {
                entity: store.intern(&format!("{NS}background-{i}"))?,
                attribute,
                value: quipu::Value::Str("fixed".into()),
                valid_from: TS.into(),
                valid_to: None,
                op: Op::Assert,
            });
        }
        store.transact(&datums, TS, None, Some("synthetic-setup"))?;
    }
    // Warm unrelated ingest machinery without turning the measured fresh write
    // into a no-op. Exactly the same warmup/prestate in both parity stores.
    let mut warm = episode("fresh", false);
    warm.name = "warmup".into();
    warm.nodes[0].name = "warmup-node".into();
    ingest_episode_outcome(&mut store, &warm, TS, NS)?;
    if shape != "fresh" {
        ingest_episode_outcome(&mut store, &episode(shape, true), TS, NS)?;
    }
    // Finish setup's post-state profile before the measured call.
    let _ = store.take_poststate_profile();
    Ok(store)
}

// Stable full current-state and subject-history comparison for this ROOT-only
// fixture. All synthetic subjects remain present; measured episode and target
// are included explicitly so their retractions cannot vanish from parity.
fn snapshot(store: &Store) -> quipu::Result<Value> {
    let current = store.current_facts()?;
    let mut entities: BTreeSet<i64> = current.iter().map(|f| f.entity).collect();
    for local in [
        "target",
        "episode_measured",
        "warmup-node",
        "episode_warmup",
    ] {
        if let Some(id) = store.lookup(&format!("{NS}{local}"))? {
            entities.insert(id);
        }
    }
    let mut current: Vec<String> = current.iter().map(|f| format!("{f:?}")).collect();
    current.sort();
    let mut history = Vec::new();
    for entity in entities {
        history.extend(
            store
                .entity_history(entity)?
                .iter()
                .map(|f| format!("{f:?}")),
        );
    }
    history.sort();
    Ok(json!({"current":current,"history":history,"graphs":store.graph_counts()?}))
}

fn digest(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

// Linux thread accounting, with no unsafe code or hardcoded tick rate.
// CPU resolution is emitted. This is whole-call CPU, NEVER stage CPU.
fn ticks() -> Result<(u64, u64), Box<dyn std::error::Error>> {
    let raw = std::fs::read_to_string("/proc/thread-self/stat")?;
    let (_, fields) = raw.rsplit_once(')').ok_or("malformed task stat")?;
    let fields: Vec<_> = fields.split_whitespace().collect();
    Ok((
        fields.get(11).ok_or("missing utime")?.parse()?,
        fields.get(12).ok_or("missing stime")?.parse()?,
    ))
}

fn sample(
    n: usize,
    shape: &str,
    repetition: usize,
    hz: f64,
) -> Result<(), Box<dyn std::error::Error>> {
    let payload = episode(shape, false);
    let payload_json = episode_json(shape, false);
    let mut ordinary = fixture(n, shape)?;
    let mut observed = fixture(n, shape)?;
    if snapshot(&ordinary)? != snapshot(&observed)? {
        return Err("fixture parity failed before measurement".into());
    }
    let control = ingest_episode_outcome(&mut ordinary, &payload, TS, NS)?;
    let observation = Observation::new(Path::Episode, None);
    let before = ticks()?;
    let started = Instant::now();
    // Exclusive mutable Store ownership models the synchronous engine portion
    // of the writer-held region; no server lock wait or admission is measured.
    let (result, poststate) = observed.observe_poststate(|store| {
        observation.run(|| ingest_episode_outcome(store, &payload, TS, NS))
    });
    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    let after = ticks()?;
    // Errors are emitted as errors and stop this matrix; never reported success.
    let outcome = result?;
    if control != outcome || snapshot(&ordinary)? != snapshot(&observed)? {
        return Err("observed/unobserved output or temporal-state parity failed".into());
    }
    let expected = match shape {
        "fresh" => IngestOutcome::Created,
        "noop" => IngestOutcome::Unchanged,
        _ => IngestOutcome::Updated,
    };
    if outcome.2 != expected {
        return Err("request shape did not exercise intended outcome".into());
    }
    let stages = observation.durations_ms();
    // These intervals are disjoint in this no-reasoner, single episode fixture.
    // Guards/release/hooks and poststate are nested in transaction, not added.
    let covered: f64 = [
        "episode_hash",
        "episode_presence",
        "episode_descriptions",
        "episode_labels",
        "transaction",
    ]
    .iter()
    .map(|stage| stages.get(stage).copied().unwrap_or(0.0))
    .sum();
    if covered > wall_ms {
        return Err("stage overlap or clock accounting exceeded outer wall".into());
    }
    let user_ms = (after.0.checked_sub(before.0).ok_or("CPU counter reset")? as f64) * 1000.0 / hz;
    let system_ms =
        (after.1.checked_sub(before.1).ok_or("CPU counter reset")? as f64) * 1000.0 / hz;
    let end = snapshot(&observed)?;
    println!(
        "{}",
        json!({
            "event":"episode_profile_sample", "background_facts_requested":n,
            "shape":shape, "repetition":repetition, "payload_sha256":digest(&payload_json),
            "timestamp":TS, "base_ns":NS, "outcome":outcome.2.as_str(),
            "tx":outcome.0, "reported_count":outcome.1,
            "engine_exclusive_wall_ms":wall_ms, "engine_thread_user_ms":user_ms,
            "engine_thread_system_ms":system_ms, "cpu_tick_ms":1000.0/hz,
            "stage_wall_ms":stages, "stage_cpu_ms":null,
            "uncovered_engine_wall_ms":wall_ms-covered,
            "unattributed_stage_cpu_ms":user_ms+system_ms,
            "poststate_nested_wall_ms":{"runs":poststate.runs,
                "load":poststate.load.as_secs_f64()*1000.0,
                "split":poststate.split.as_secs_f64()*1000.0,
                "plan":poststate.plan.as_secs_f64()*1000.0,
                "check":poststate.check.as_secs_f64()*1000.0},
            "parity_current_and_temporal":true, "state_sha256":digest(&end),
            "coverage":"ROOT/library engine; no HTTP/auth/resolution/provider/reasoner/loaded-shape equivalence",
            "cpu_scope":"current thread, includes accounting/observer overhead; stage CPU UNKNOWN"
        })
    );
    Ok(())
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().len() != 1 {
        return Err("no arguments accepted; fixture matrix is fixed".into());
    }
    let clock = std::process::Command::new("getconf")
        .arg("CLK_TCK")
        .output()?;
    if !clock.status.success() {
        return Err("getconf CLK_TCK failed".into());
    }
    let hz: f64 = std::str::from_utf8(&clock.stdout)?.trim().parse()?;
    if !hz.is_finite() || hz <= 0.0 {
        return Err("invalid clock tick rate".into());
    }
    for n in [0, 1000, 10000] {
        for shape in SHAPES {
            for repetition in 0..3 {
                if let Err(error) = sample(n, shape, repetition, hz) {
                    eprintln!(
                        "{}",
                        json!({"event":"episode_profile_cell_error",
                        "background_facts_requested":n,"shape":shape,"repetition":repetition,
                        "complete":false})
                    );
                    return Err(error);
                }
            }
        }
    }
    println!(
        "{}",
        json!({"event":"episode_profile_complete","samples":36})
    );
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            // Synthetic fixtures only; this executable never accepts user input.
            eprintln!(
                "{}",
                json!({"event":"episode_profile_error","error":error.to_string(),
                "complete":false})
            );
            std::process::ExitCode::FAILURE
        }
    }
}
