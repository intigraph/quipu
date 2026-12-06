//! Offline authenticated set cutover receipts. No server or environment lookup.
use super::{Out, identity, parse, receipt};
use quipu::store::set_cutover::{Cutover, CutoverFile, cutover_pilot_set};
use serde_json::json;
use std::path::Path;

pub(super) fn run(verb: &str, rest: &[String]) -> Out {
    let flags = parse(
        rest,
        &[
            "--db",
            "--owner-file",
            "--graph-set",
            "--journal",
            "--publish-catalog",
            "--legacy-inventory",
            "--owner-inventory",
            "--legacy-witness-config",
            "--owner-witness-config",
        ],
        &["--execute"],
    )?;
    if verb == "set-cutover-status" && flags.on("--execute") {
        return Err("set-cutover-status is read-only".into());
    }
    let (legacy, owner) = (
        Path::new(flags.get("--db")?),
        Path::new(flags.get("--owner-file")?),
    );
    let (journal, published) = (
        Path::new(flags.get("--journal")?),
        Path::new(flags.get("--publish-catalog")?),
    );
    let catalog = super::set::catalog(flags.get("--graph-set")?)?;
    let lc = super::enroll::load_config(Path::new(flags.get("--legacy-witness-config")?))?;
    let oc = super::enroll::load_config(Path::new(flags.get("--owner-witness-config")?))?;
    let before = json!({"legacy":identity(legacy),"owner":identity(owner),
        "journal":identity(journal),"catalog":identity(published)});
    let execute = flags.on("--execute");
    let status = cutover_pilot_set(
        &CutoverFile {
            db: legacy,
            inventory: Path::new(flags.get("--legacy-inventory")?),
            witness: &lc,
        },
        &CutoverFile {
            db: owner,
            inventory: Path::new(flags.get("--owner-inventory")?),
            witness: &oc,
        },
        &Cutover {
            catalog: &catalog,
            journal,
            publish_catalog: published,
            execute,
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(receipt(
        verb,
        execute,
        before,
        json!({"legacy":identity(legacy),"owner":identity(owner),
            "journal":identity(journal),"catalog":identity(published)}),
        json!({"cutover":status,"history":"retained-at-source",
            "next_barrier":"configure the published catalog before restarting the stopped writers"}),
    ))
}
