//! Offline complete-set reverse, with explicit S1 witness configuration.
use super::{Out, identity, parse, receipt};
use quipu::store::set_reverse::{Request, reverse_pilot_set};
use serde_json::json;
use std::path::Path;

pub(super) fn run(rest: &[String]) -> Out {
    let flags = parse(
        rest,
        &[
            "--db",
            "--owner-file",
            "--graph",
            "--graph-set",
            "--next-catalog",
            "--catalog",
            "--set-journal",
            "--witness-config",
            "--legacy-witness-config",
        ],
        &["--execute"],
    )?;
    let legacy = Path::new(flags.get("--db")?);
    let owner = Path::new(flags.get("--owner-file")?);
    let catalog = std::path::absolute(flags.get("--catalog")?).map_err(|e| e.to_string())?;
    let catalog = catalog.as_path();
    let journal = std::path::absolute(flags.get("--set-journal")?).map_err(|e| e.to_string())?;
    let journal = journal.as_path();
    let current_bytes = super::set::catalog(flags.get("--graph-set")?)?;
    let next_bytes = super::set::catalog(flags.get("--next-catalog")?)?;
    let config = super::enroll::load_config(Path::new(flags.get("--witness-config")?))?;
    let legacy_config = flags
        .opt("--legacy-witness-config")
        .map(|p| super::enroll::load_config(Path::new(p)))
        .transpose()?;
    let execute = flags.on("--execute");
    let before = json!({"legacy":identity(legacy), "owner":identity(owner),
        "catalog":identity(catalog), "set_journal":identity(journal)});
    let result = reverse_pilot_set(
        &config,
        legacy_config.as_ref(),
        legacy,
        owner,
        &Request {
            graph_set: &current_bytes,
            next_catalog: &next_bytes,
            graph: flags.get("--graph")?,
            journal,
            catalog,
            execute,
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(receipt(
        "set-reverse",
        execute,
        before,
        json!({"legacy":identity(legacy), "owner":identity(owner),
            "catalog":identity(catalog), "set_journal":identity(journal)}),
        json!({"reverse":result}),
    ))
}
