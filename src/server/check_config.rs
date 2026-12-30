//! Read-only startup preflight. Never construct a Store, listener or worker.
use std::path::Path;

use super::super::{auth, process_pool, scoped_reads};

pub(super) fn handle(args: &[String]) -> bool {
    if !args
        .iter()
        .skip(1)
        .any(|arg| arg == "--check-config" || arg.starts_with("--check-config="))
    {
        return false;
    }
    // Do not silently ignore extra serving/identity flags or a missing path.
    if args.len() != 3 || args[1] != "--check-config" || args[2].starts_with('-') {
        eprintln!("usage: quipu-server --check-config <path> (no other options)");
        std::process::exit(2);
    }
    let config =
        quipu::QuipuConfig::load_file_strict(Path::new(&args[2])).unwrap_or_else(|error| {
            eprintln!("error: {error}");
            std::process::exit(2);
        });
    // Reuse the serving code's actual validators, including credential registry
    // reads and cross-registry separation. Diagnostics never include key values.
    validate_listener(&config.server);
    scoped_reads::validate(&config, args);
    let _allocation = process_pool::startup_allocation(&config, args);
    let _session_policy = auth::session_key_policy(&config.server);
    let _bearer_policy = auth::bearer_policy(&config.server);
    println!("configuration valid (store and listener not opened)");
    true
}

pub(super) fn validate_listener(server: &quipu::config::ServerConfig) {
    // Only a numeric socket address proves loopback without a second DNS lookup
    // at bind time. Treat even local-looking names as unverified.
    if server
        .bind
        .parse::<std::net::SocketAddr>()
        .is_ok_and(|addr| addr.ip().is_loopback())
        || server
            .auth_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
    {
        return;
    }

    if server.allow_unauthenticated_non_loopback {
        eprintln!(
            "warning: allow_unauthenticated_non_loopback enabled without a write token. Remote clients may write without authentication."
        );
    } else {
        eprintln!(
            "error: non-loopback or unverified listener requires a non-empty [quipu.server] auth_token. Bind to loopback or explicitly set allow_unauthenticated_non_loopback = true to allow unauthenticated writes."
        );
        std::process::exit(2);
    }
}

pub(super) fn print_usage() {
    println!(
        "quipu-server {} -- REST API for the Quipu knowledge graph

USAGE:
    quipu-server [--db <path>] [--bind <addr>] [--embed-backfill]

OPTIONS:
    --check-config <path>  Validate candidate config and exit without opening a store
    --local-endpoint <path>  Serve only the local profile from that config (Unix socket)
    --db <path>       Store file (default: from .bobbin/config.toml)
    --bind <addr>     Listen address (default: from .bobbin/config.toml)
        Outside numeric loopback, set [quipu.server] auth_token or allow_unauthenticated_non_loopback = true
    --read-only       Serve a SQLite read-only replica (never a writer fallback)
    --primary-url URL Primary named by replica write refusals and metadata polls
    --max-tx N        Follow a configured relay for N committed transactions
    --max-duration D  Stop following after D (ms, s, m, h; default seconds)
    --exit-on-refusal Stop following on the first refused frame
    --embed-backfill  Backfill embeddings for all entities on startup
    --mcp-stdio       Serve MCP on stdin/stdout instead of binding HTTP
    --mcp-token-file <path>  Private bearer file for stdio tool writes
    -V, --version     Print version and exit
    -h, --help        Print this help and exit",
        env!("CARGO_PKG_VERSION")
    );
}
