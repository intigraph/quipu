//! Coordinator recovery always goes through the original phase adapter.
use super::{Out, enroll, identity, parse, principal, receipt, set};
use quipu::graph_catalog::GraphSetCatalog;
use quipu::store::{PilotRetire, SetRetirement, set_cutover};
use serde_json::json;
use std::path::Path;

pub(super) fn recover(rest: &[String]) -> Out {
    let (phase, args) = rest.split_first().ok_or("missing recovery phase")?;
    match phase.as_str() {
        "set-admit" => super::set_admit::run(args),
        "set-cutover" => super::set_cutover::run(phase, args),
        "set-move" => super::set_move::run(args),
        "set-reverse" => super::set_reverse::run(args),
        "set-retire" => retire(args),
        _ => Err("expected set-admit, set-cutover, set-move, set-reverse or set-retire".into()),
    }
}

pub(super) fn status(rest: &[String]) -> Out {
    let f = parse(rest, &["--owner-file", "--graph-set", "--set-journal"], &[])?;
    let owner = Path::new(f.get("--owner-file")?);
    let path = Path::new(f.get("--set-journal")?);
    let plan = set::catalog(f.get("--graph-set")?)?;
    let files = || json!({"owner":identity(owner),"set_journal":identity(path)});
    let before = files();
    let status = set_cutover::coordinator_status(owner, &plan, path).map_err(|e| e.to_string())?;
    Ok(receipt("set-status", false, before, files(), status))
}

pub(super) fn retire(rest: &[String]) -> Out {
    let f = parse(
        rest,
        &[
            "--db",
            "--owner-file",
            "--graph-set",
            "--catalog",
            "--next-catalog",
            "--set-journal",
            "--journal",
            "--witness-config",
            "--root-principal",
            "--operator",
            "--identity-registry",
        ],
        &["--execute"],
    )?;
    let (config, configured) = enroll::load_witness(Path::new(f.get("--witness-config")?))?;
    let registry = principal::registry_path(configured, f.opt("--identity-registry"))?;
    let root_principal = f.get("--root-principal")?;
    let operator = f.get("--operator")?;
    let verification = principal::verify(
        registry.as_deref(),
        &[
            ("--root-principal", root_principal),
            ("--operator", operator),
        ],
    )?;
    let absolute = |name| std::path::absolute(f.get(name)?).map_err(|e| e.to_string());
    let journal = absolute("--journal")?;
    let coordinator = absolute("--set-journal")?;
    let legacy = absolute("--db")?;
    let owner = absolute("--owner-file")?;
    let live = absolute("--catalog")?;
    let current = set::catalog(f.get("--graph-set")?)?;
    let next = set::catalog(f.get("--next-catalog")?)?;
    let parse_catalog = |b: &[u8]| GraphSetCatalog::from_json(b).map_err(|e| e.to_string());
    let routed = parse_catalog(&current)?;
    let successor = parse_catalog(&next)?;
    let execute = f.on("--execute");
    let files = || {
        json!({"journal":identity(&journal),"set_journal":identity(&coordinator),
        "owner":identity(&owner),"legacy":identity(&legacy),"catalog":identity(&live)})
    };
    let before = files();
    let report = set_cutover::retire_reversed_set(
        &config,
        &PilotRetire {
            journal: &journal,
            legacy_db: &legacy,
            root_principal,
            operator,
            owner_db: &owner,
            current: routed.physical(),
            next: successor.physical(),
            execute,
        },
        SetRetirement {
            current: &current,
            next: &next,
        },
        &coordinator,
        &live,
    )
    .map_err(|e| e.to_string())?;
    Ok(receipt(
        "set-retire",
        execute,
        before,
        files(),
        json!({"retirement":report,"principal_verification":verification}),
    ))
}
