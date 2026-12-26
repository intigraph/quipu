//! Thin offline set admission adapter; secrets remain in protected files.
use super::{Out, enroll, identity, parse, receipt};
use quipu::store::set_lifecycle::{Admit, admit, check_compact_vectors};
use serde_json::json;
use std::path::Path;

/// The declared complete membership: a JSON array of exact graph IRIs.
pub(super) fn members(path: &Path) -> Result<Vec<String>, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return Err("members must be a bounded regular JSON file".into());
    }
    serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|_| "members must be a JSON array of exact graph IRIs".into())
}

pub(super) fn run(rest: &[String]) -> Out {
    let f = parse(
        rest,
        &[
            "--db",
            "--owner-file",
            "--graph-set",
            "--graph",
            "--members",
            "--journal",
            "--legacy-inventory",
            "--owner-inventory",
            "--legacy-witness-config",
            "--owner-witness-config",
        ],
        &["--compact-vectors", "--execute"],
    )?;
    let members = members(Path::new(f.get("--members")?))?;
    let absolute = |flag| std::path::absolute(f.get(flag)?).map_err(|e| e.to_string());
    let legacy = absolute("--db")?;
    let owner = absolute("--owner-file")?;
    let catalog = absolute("--graph-set")?;
    let journal = absolute("--journal")?;
    let legacy_inventory = absolute("--legacy-inventory")?;
    let owner_inventory = absolute("--owner-inventory")?;
    let mirror =
        check_compact_vectors(&owner, f.on("--compact-vectors")).map_err(|e| e.to_string())?;
    let legacy_config = enroll::load_config(Path::new(f.get("--legacy-witness-config")?))?;
    let owner_config = enroll::load_config(Path::new(f.get("--owner-witness-config")?))?;
    let before =
        json!({"legacy":identity(&legacy),"owner":identity(&owner),"journal":identity(&journal)});
    let execute = f.on("--execute");
    let mut result = admit(
        &legacy_config,
        &owner_config,
        &Admit {
            legacy: &legacy,
            owner: &owner,
            catalog: &catalog,
            journal: &journal,
            legacy_inventory: &legacy_inventory,
            owner_inventory: &owner_inventory,
            graph: f.get("--graph")?,
            members: &members,
            execute,
        },
    )
    .map_err(|e| e.to_string())?;
    result["owner_compact_vectors"] = json!(mirror);
    Ok(receipt(
        "set-admit",
        execute,
        before,
        json!({"legacy":identity(&legacy),"owner":identity(&owner),"journal":identity(&journal)}),
        result,
    ))
}
