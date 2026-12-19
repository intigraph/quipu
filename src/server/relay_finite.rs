//! Foreground follower. Only network waits and backoff are cancellable:
//! once a frame enters the blocking pool we must account for its commit.
use super::{Outcome, RECONNECT, Relay, SharedStore, SseParser, apply, random_nonce, request};
use futures::StreamExt;
use quipu::time::now_iso;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

#[derive(Default)]
pub(crate) struct Limits {
    max_tx: Option<u64>,
    duration: Option<Duration>,
    exit_on_refusal: bool,
}

fn positive(value: &str) -> Result<u64, &'static str> {
    value
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or("expected a positive integer")
}

fn duration(value: &str) -> Result<Duration, &'static str> {
    for (suffix, scale) in [
        ("ms", 1),
        ("s", 1000),
        ("m", 60000),
        ("h", 3600000),
        ("", 1000),
    ] {
        if let Some(n) = value.strip_suffix(suffix) {
            let ms = positive(n)?.checked_mul(scale).ok_or("duration overflow")?;
            return Ok(Duration::from_millis(ms));
        }
    }
    unreachable!()
}

pub(crate) fn parse_or_exit(args: &[String], relay: bool) -> Option<Limits> {
    parse(args, relay).unwrap_or_else(|reason| {
        eprintln!("error: {reason}");
        std::process::exit(2)
    })
}

pub(crate) fn parse(args: &[String], relay: bool) -> Result<Option<Limits>, &'static str> {
    let mut limits = Limits::default();
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg, None), |(f, v)| (f, Some(v)));
        match flag {
            "--max-tx" | "--max-duration" => {
                let value = inline
                    .or_else(|| args.next())
                    .ok_or("missing relay limit")?;
                if flag == "--max-tx" {
                    if limits.max_tx.replace(positive(value)?).is_some() {
                        return Err("duplicate --max-tx");
                    }
                } else if limits.duration.replace(duration(value)?).is_some() {
                    return Err("duplicate --max-duration");
                }
            }
            "--exit-on-refusal" if inline.is_none() => limits.exit_on_refusal = true,
            "--exit-on-refusal" => return Err("--exit-on-refusal takes no value"),
            _ => {}
        }
    }
    if limits.duration.is_none() && limits.max_tx.is_none() && !limits.exit_on_refusal {
        return Ok(None);
    }
    if !relay {
        return Err("follower flags require [quipu.server.relay] without replica mode");
    }
    Ok(Some(limits))
}

#[derive(serde::Serialize, Default)]
pub(crate) struct Summary {
    committed_tx: u64,
    first_source_tx: Option<i64>,
    last_source_tx: Option<i64>,
    refused_frames: u64,
    nonce: Option<String>,
    bounded: bool,
    started_at: String,
    ended_at: String,
    duration_ms: u128,
    stop_reason: &'static str,
    session_closed: bool,
}

impl Summary {
    pub(crate) fn success(&self) -> bool {
        self.bounded
            && self.refused_frames == 0
            && matches!(self.stop_reason, "max_tx" | "max_duration")
    }
}

pub(crate) async fn run_and_report(store: &SharedStore, relay: &Arc<Relay>, limits: Limits) {
    let summary = run(store, relay, limits).await;
    println!(
        "{}",
        serde_json::to_string(&summary).expect("serialize follower summary")
    );
    if !summary.success() {
        std::process::exit(1);
    }
}

pub(crate) async fn run(store: &SharedStore, relay: &Arc<Relay>, limits: Limits) -> Summary {
    let start = Instant::now();
    let mut summary = Summary {
        started_at: now_iso(),
        ..Summary::default()
    };
    let deadline = async {
        match limits.duration {
            Some(d) => tokio::time::sleep_until(start + d).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(deadline);
    summary.stop_reason = 'run: loop {
        macro_rules! wait {
            ($future:expr) => {
                tokio::select! {
                    biased;
                    () = &mut deadline => break 'run "max_duration",
                    value = $future => value,
                }
            };
        }
        if let Some(mut chunks) = wait!(relay.upstream.open(request(relay))) {
            let mut parser = SseParser::default();
            'session: while let Some(chunk) = wait!(chunks.next()) {
                for (event, data) in parser.push(&chunk) {
                    if limits.duration.is_some_and(|d| start.elapsed() >= d) {
                        break 'run "max_duration";
                    }
                    // Only signed stream frames may reach the applier. Legacy
                    // change pages can carry multiple transactions per frame.
                    let outcome = if event.starts_with("quipu.replicate.") {
                        let Some((outcome, _)) = apply(store, relay, event, data).await else {
                            break 'run "apply_error";
                        };
                        outcome
                    } else {
                        Outcome::Refused {
                            reason: "expected a replication stream frame".into(),
                        }
                    };
                    match outcome {
                        Outcome::SessionOpened { session } => {
                            let Some(nonce) = random_nonce() else {
                                break 'run "challenge_error";
                            };
                            if relay
                                .applier
                                .lock()
                                .challenge(&session, nonce, relay.now_ms())
                                .is_err()
                            {
                                break 'run "challenge_error";
                            }
                            summary.nonce = Some(hex::encode(nonce));
                            if !wait!(relay.upstream.challenge(session, nonce)) {
                                break 'run "challenge_error";
                            }
                        }
                        Outcome::Applied { source_txs } => {
                            for tx in source_txs {
                                summary.first_source_tx.get_or_insert(tx);
                                summary.last_source_tx = Some(tx);
                                summary.committed_tx += 1;
                            }
                            if limits.max_tx == Some(summary.committed_tx) {
                                break 'run "max_tx";
                            }
                        }
                        Outcome::Refused { .. } => {
                            summary.refused_frames += 1;
                            if limits.exit_on_refusal {
                                break 'run "refused";
                            }
                            break 'session;
                        }
                        Outcome::Resume { .. } => break 'session,
                        Outcome::Rebootstrap { .. }
                        | Outcome::Revoked { .. }
                        | Outcome::Stopped { .. } => break 'run "source_stopped",
                        _ => {}
                    }
                }
            }
        }
        relay.applier.lock().end_session();
        wait!(tokio::time::sleep(RECONNECT));
    };
    let mut applier = relay.applier.lock();
    summary.bounded = applier.freshness(relay.now_ms()).bounded;
    applier.end_session();
    summary.session_closed = applier.session().is_none();
    summary.ended_at = now_iso();
    summary.duration_ms = start.elapsed().as_millis();
    summary
}
