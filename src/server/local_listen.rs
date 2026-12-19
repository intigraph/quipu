//! `quipu-server --local-endpoint <config>`: serve only the local profile.
//!
//! Absent by default. The flag must be the only argument besides its path,
//! and nothing is served unless the whole configuration validates. This mode
//! never opens the main store or binds the main HTTP listener.
use std::path::Path;

use quipu::local_endpoint::serve::{ListenConfig, start};

pub(crate) async fn handle(args: &[String]) -> bool {
    if !args
        .iter()
        .skip(1)
        .any(|arg| arg == "--local-endpoint" || arg.starts_with("--local-endpoint="))
    {
        return false;
    }
    if args.len() != 3 || args[1] != "--local-endpoint" || args[2].starts_with('-') {
        eprintln!("usage: quipu-server --local-endpoint <config.toml> (no other options)");
        std::process::exit(2);
    }
    let fail = |error: &dyn std::fmt::Display| -> ! {
        eprintln!("error: {error}");
        std::process::exit(1);
    };
    let config = ListenConfig::load(Path::new(&args[2])).unwrap_or_else(|e| fail(&e));
    let listening = start(&config).await.unwrap_or_else(|e| fail(&e));
    eprintln!(
        "local endpoint listening on {}{}",
        listening.socket().display(),
        listening
            .loopback()
            .map_or_else(String::new, |a| format!(" and http://{a}"))
    );
    if let Err(e) = listening.serve().await {
        fail(&e);
    }
    true
}
