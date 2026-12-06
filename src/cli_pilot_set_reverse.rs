//! Complete-set retained-state reverse, offline and dry-run by default.
use super::{Out, identity, parse, receipt};
use std::path::Path;

pub(super) fn reverse(rest: &[String]) -> Out {
    let flags = parse(
        rest,
        &[
            "--db",
            "--owner-file",
            "--graph-set",
            "--next-catalog",
            "--journal",
            "--graph",
            "--witness-config",
        ],
        &["--execute"],
    )?;
    let absolute = |flag| std::path::absolute(flags.get(flag)?).map_err(|e| e.to_string());
    let legacy = absolute("--db")?;
    let owner = absolute("--owner-file")?;
    let catalog = absolute("--graph-set")?;
    let journal = absolute("--journal")?;
    let next = super::set::catalog(flags.get("--next-catalog")?)?;
    let config = super::enroll::load_config(Path::new(flags.get("--witness-config")?))?;
    let before = serde_json::json!({"legacy":identity(&legacy),"owner":identity(&owner),
        "catalog":identity(&catalog),"journal":identity(&journal)});
    let execute = flags.on("--execute");
    let result = quipu::store::set_reverse::reverse_graph_set(
        &config,
        &quipu::store::set_reverse::SetReverse {
            legacy: &legacy,
            owner: &owner,
            catalog: &catalog,
            next_catalog: &next,
            journal: &journal,
            graph: flags.get("--graph")?,
            execute,
        },
    )
    .map_err(|e| e.to_string())?;
    let after = serde_json::json!({"legacy":identity(&legacy),"owner":identity(&owner),
        "catalog":identity(&catalog),"journal":identity(&journal)});
    Ok(receipt("set-reverse", execute, before, after, result))
}
