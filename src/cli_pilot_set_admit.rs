//! Thin offline admission adapter. No server, environment or secret argv.
use super::{Out, identity, parse, receipt};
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
            "--witness-config",
            "--owner-witness-config",
        ],
        &["--execute"],
    )?;
    let absolute = |flag| std::path::absolute(f.get(flag)?).map_err(|e| e.to_string());
    let legacy = absolute("--db")?;
    let owner = absolute("--owner-file")?;
    let catalog = absolute("--graph-set")?;
    let journal = absolute("--journal")?;
    let members: Vec<String> = serde_json::from_str(f.get("--members")?)
        .map_err(|_| "--members must be a JSON array of exact graph IRIs")?;
    let legacy_witness = super::enroll::load_config(Path::new(f.get("--witness-config")?))?;
    let owner_witness = super::enroll::load_config(Path::new(f.get("--owner-witness-config")?))?;
    let before = serde_json::json!({"legacy":identity(&legacy),"owner":identity(&owner),"journal":identity(&journal)});
    let body = quipu::store::set_admission::admit(&quipu::store::set_admission::Admit {
        legacy: &legacy,
        owner: &owner,
        catalog: &catalog,
        journal: &journal,
        graph: f.get("--graph")?,
        members: &members,
        legacy_witness: &legacy_witness,
        owner_witness: &owner_witness,
        execute: f.on("--execute"),
    })
    .map_err(|e| e.to_string())?;
    Ok(receipt(
        "set-admit",
        f.on("--execute"),
        before,
        serde_json::json!({"legacy":identity(&legacy),"owner":identity(&owner),"journal":identity(&journal)}),
        body,
    ))
}
