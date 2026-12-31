//! `quipu follow` — keep this database a read-only follower of a primary
//! (aegis-tnh). The contract lives on `quipu::follow`; this is the run loop.

use std::time::Duration;

use crate::cli::flag_value;
use quipu::follow::{Follower, Halt, Pace};
use quipu::follow_start::{self, StartError};

/// Longest wait between reconnect attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(60);

fn count(args: &[String], name: &str, default: u64) -> u64 {
    flag_value(args, name).map_or(default, |s| {
        s.parse().unwrap_or_else(|_| {
            eprintln!("{name} must be a non-negative integer, got {s:?}");
            std::process::exit(2);
        })
    })
}

/// `quipu follow --primary <url> [--page-txs N] [--page-gap-ms N]
/// [--from-backup <file> --receipt <file>] [--bootstrap-only] [--db <path>]`.
/// `--page-txs` is at most 250 and `--page-gap-ms` at least 1000.
///
/// `--from-backup` first creates this database from a verified backup of the
/// primary ([`quipu::follow_start`]). It refuses a database that exists.
///
/// Pages the primary's change feed from this database's cursor until it is
/// current, then tails the change stream for as long as it runs. Exit 0 after
/// `--bootstrap-only`; 1 on a local store error; 3 when the follower must be
/// rebuilt (another source, a digest mismatch, a refused record), when the
/// primary can never serve the cursor, or when a start is refused: running it
/// again after 3 cannot help.
pub fn cmd_follow(args: &[String], db_path: &str) {
    let Some(primary) = flag_value(args, "--primary") else {
        eprintln!("follow needs --primary <url>");
        std::process::exit(2);
    };
    // The quipu steward's ceiling (aegis-tnh): at most 250 transactions a
    // page and one page a second, so a bootstrap cannot push the primary
    // toward its memory recycle.
    let pace = Pace {
        page_txs: usize::try_from(count(args, "--page-txs", 200).clamp(1, 250)).unwrap_or(200),
        page_gap_ms: count(args, "--page-gap-ms", 1_000).max(1_000),
    };
    let mut feed = quipu::follow_http::Http::new(primary);
    start_from_backup(args, db_path, &mut feed);
    let mut store = quipu::Store::open(db_path).unwrap_or_else(|e| {
        eprintln!("error opening follower {db_path}: {e}");
        std::process::exit(1);
    });
    match feed.frozen_graphs() {
        Ok(frozen) if frozen.is_empty() => eprintln!("follow: the primary has no frozen graphs"),
        Ok(frozen) => eprintln!(
            "follow: {} graph(s) frozen into packs are NOT followed: {}",
            frozen.len(),
            frozen.join(" ")
        ),
        Err(error) => eprintln!("follow: frozen-graph count UNKNOWN: {error}"),
    }
    let mut follower = Follower::open(&mut store, feed).unwrap_or_else(|e| {
        eprintln!("error opening follower progress: {e}");
        std::process::exit(1);
    });
    let mut backoff = Duration::from_secs(1);
    let mut sleep = |ms: u64| std::thread::sleep(Duration::from_millis(ms));
    loop {
        match follower.bootstrap(pace, &mut sleep) {
            Ok(pages) => {
                eprintln!(
                    "follow: current at source tx {} ({pages} pages)",
                    follower.cursor()
                );
                break;
            }
            Err(halt) => backoff = handle(halt, follower.cursor(), backoff),
        }
    }
    if args.iter().any(|a| a == "--bootstrap-only") {
        return;
    }
    loop {
        match follower.tail_once(None) {
            Ok(()) => backoff = Duration::from_secs(1),
            Err(halt) => backoff = handle(halt, follower.cursor(), backoff),
        }
    }
}

/// Create the follower from the named backup, if one is named. Without one, an
/// unfinished start for this database stops the run: following from nothing in
/// its place is not what the operator began.
fn start_from_backup(args: &[String], db_path: &str, feed: &mut quipu::follow_http::Http) {
    let (backup, receipt) = match (
        flag_value(args, "--from-backup"),
        flag_value(args, "--receipt"),
    ) {
        (Some(backup), Some(receipt)) => (backup, receipt),
        (None, None) => {
            if let Some(staging) = follow_start::interrupted(db_path) {
                eprintln!(
                    "follow: a start from a backup for {db_path} was interrupted or is still \
                     running: {} exists. If no start is running, remove it and start again",
                    staging.display()
                );
                std::process::exit(3);
            }
            return;
        }
        _ => {
            eprintln!("follow needs --from-backup <file> and --receipt <file> together");
            std::process::exit(2);
        }
    };
    match follow_start::start(db_path, backup, receipt, feed) {
        Ok(started) => {
            eprintln!(
                "follow: started from the backup at source tx {}",
                started.source_tx
            );
            if !started.graphs_elsewhere.is_empty() {
                eprintln!(
                    "follow: {} graph(s) are in other files and are NOT in this follower: {}",
                    started.graphs_elsewhere.len(),
                    started.graphs_elsewhere.join(" ")
                );
            }
        }
        Err(error) => {
            eprintln!("follow: not started from {backup}: {error}");
            std::process::exit(if matches!(error, StartError::Refused(_)) {
                3
            } else {
                1
            });
        }
    }
}

/// Exit on a store error or a refusal; otherwise wait and return the next wait.
fn handle(halt: Halt, cursor: i64, backoff: Duration) -> Duration {
    match halt {
        Halt::Transport(error) => {
            eprintln!("follow: primary unavailable at tx {cursor}: {error}; retry in {backoff:?}");
            std::thread::sleep(backoff);
            (backoff * 2).min(MAX_BACKOFF)
        }
        Halt::Store(error) => {
            eprintln!("follow: local store error at tx {cursor}: {error}");
            std::process::exit(1);
        }
        Halt::Rebuild(reason) => {
            eprintln!("follow: STOPPED at tx {cursor}, rebuild the follower: {reason}");
            std::process::exit(3);
        }
        Halt::Budget => backoff,
        Halt::TooLarge(reason) | Halt::Refused(reason) => {
            eprintln!("follow: STOPPED at tx {cursor}: {reason}");
            std::process::exit(3);
        }
    }
}
