//! One stop for the graph-set move: admission, fences and cutover together.
use super::{Out, enroll, identity, parse, receipt};
use quipu::store::set_cutover::{CutoverFile, Move, move_pilot_set};
use quipu::store::set_lifecycle::check_compact_vectors;
use serde_json::json;
use std::path::Path;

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
            "--publish-catalog",
            "--legacy-inventory",
            "--owner-inventory",
            "--legacy-witness-config",
            "--owner-witness-config",
        ],
        &["--compact-vectors", "--execute"],
    )?;
    let absolute = |flag| std::path::absolute(f.get(flag)?).map_err(|e| e.to_string());
    let legacy = absolute("--db")?;
    let owner = absolute("--owner-file")?;
    let catalog = absolute("--graph-set")?;
    let journal = absolute("--journal")?;
    let published = absolute("--publish-catalog")?;
    let legacy_inventory = absolute("--legacy-inventory")?;
    let owner_inventory = absolute("--owner-inventory")?;
    let members = super::set_admit::members(Path::new(f.get("--members")?))?;
    let mirror =
        check_compact_vectors(&owner, f.on("--compact-vectors")).map_err(|e| e.to_string())?;
    let legacy_config = enroll::load_config(Path::new(f.get("--legacy-witness-config")?))?;
    let owner_config = enroll::load_config(Path::new(f.get("--owner-witness-config")?))?;
    let files = || {
        json!({"legacy":identity(&legacy),"owner":identity(&owner),
            "journal":identity(&journal),"catalog":identity(&published)})
    };
    let before = files();
    let execute = f.on("--execute");
    let mut result = move_pilot_set(
        &CutoverFile {
            db: &legacy,
            inventory: &legacy_inventory,
            witness: &legacy_config,
        },
        &CutoverFile {
            db: &owner,
            inventory: &owner_inventory,
            witness: &owner_config,
        },
        &Move {
            catalog: &catalog,
            journal: &journal,
            publish_catalog: &published,
            graph: f.get("--graph")?,
            members: &members,
            execute,
        },
    )
    .map_err(|e| e.to_string())?;
    result["owner_compact_vectors"] = json!(mirror);
    if execute {
        result["next_barrier"] =
            json!("configure the published catalog before restarting the stopped writers");
    }
    Ok(receipt("set-move", execute, before, files(), result))
}
