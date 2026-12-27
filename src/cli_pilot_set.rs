//! Offline P1 only: never enrolls, fences legacy or publishes a catalog.
use super::{Out, identity, open_ro, open_rw, parse, receipt};
use quipu::store::set_prepare::{Phase, Status};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

pub(super) fn run(verb: &str, rest: &[String]) -> Out {
    match verb {
        "set-prepare" => prepare(rest),
        "set-status" => status(rest),
        "set-recover" => recover(rest),
        _ => unreachable!(),
    }
}

pub(super) fn catalog(path: &str) -> Result<Vec<u8>, String> {
    // Read and hash the SAME protected bytes that the library validates.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.permissions().mode() & 0o022 != 0 || meta.len() > 1024 * 1024 {
        return Err(
            "planning catalog must be a protected regular file within the byte bound".into(),
        );
    }
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("planning catalog exceeds byte bound".into());
    }
    Ok(bytes)
}

fn details(status: &Status, owner: &str, catalog: Option<&str>) -> Json {
    let next = match status.phase {
        Phase::Intent => catalog.map(|c| {
            json!([
                "quipu",
                "pilot",
                "set-recover",
                "--owner-file",
                owner,
                "--graph-set",
                c,
                "--execute",
            ])
        }),
        // There is deliberately no invented enrollment or retirement command:
        // those barriers need a separate, witnessed lifecycle implementation.
        Phase::AwaitingAdmission | Phase::Abandoned => None,
    };
    json!({"journal":status, "journal_location":"destination:graph_set_prepare",
    "legacy_authoritative":true, "history":"retained-at-source",
    "next_command":next,
    "next_barrier":match status.phase {
        Phase::Intent => "recover offline preparation",
        Phase::AwaitingAdmission => "separate witnessed admission (P2); do not publish the planning catalog",
        Phase::Abandoned => "retain legacy; discard only the unadmitted candidate through an operator-approved cleanup",
    }})
}

/// What the receipt says about the substring index. `source` is known only to
/// `set-prepare`; the other verbs never open the source file.
fn substring_index(owner: &str, source: Option<bool>, phase: Phase) -> Result<Json, String> {
    // Intent may already have an index covering zero facts. Only a finished
    // import can establish coverage of the sealed cut.
    let complete = phase == Phase::AwaitingAdmission
        && open_ro(owner)?
            .substring_index_ready()
            .map_err(|e| e.to_string())?;
    let mut out = json!({"owner_complete":complete});
    if let Some(source) = source {
        out["source_complete"] = json!(source);
    }
    out["note"] = json!(match (complete, source, phase) {
        (true, ..) => "the owner file has a complete substring index",
        (_, _, Phase::Abandoned) => "preparation abandoned; do not enroll this owner file",
        (false, None, Phase::Intent) =>
            "the import is unfinished; complete it with set-recover --execute before checking the index",
        (false, Some(true), Phase::Intent) => "--execute builds it in the owner file",
        (false, Some(false), _) =>
            "the source file has no complete substring index, so the owner file gets none; \
             a composed query that requires it will refuse this file. Before enrollment, \
             `quipu search-index backfill --kind substring --db OWNER` can still add it",
        _ =>
            "the owner file has no complete substring index; a composed query that requires it \
             will refuse this file. Before enrollment, \
             `quipu search-index backfill --kind substring --db OWNER` can still add it",
    });
    Ok(out)
}

fn prepare(rest: &[String]) -> Out {
    let f = parse(
        rest,
        &["--db", "--owner-file", "--graph-set", "--graph"],
        &["--execute"],
    )?;
    let (source, owner, cat, graph) = (
        f.get("--db")?,
        f.get("--owner-file")?,
        f.get("--graph-set")?,
        f.get("--graph")?,
    );
    let bytes = catalog(cat)?;
    let before = json!({"legacy":identity(Path::new(source)), "owner":identity(Path::new(owner))});
    let legacy = open_ro(source)?;
    let candidate = open_ro(owner)?;
    let plan = candidate
        .plan_graph_set_prepare(&legacy, &bytes, graph)
        .map_err(|e| e.to_string())?;
    drop(candidate);
    drop(legacy);
    let execute = f.on("--execute");
    let state = if execute {
        let mut candidate = open_rw(owner)?;
        candidate
            .begin_graph_set_prepare(&plan)
            .map_err(|e| e.to_string())?;
        candidate
            .recover_graph_set_prepare(&bytes, false)
            .map_err(|e| e.to_string())?
    } else {
        plan.status().clone()
    };
    let mut body = details(&state, owner, Some(cat));
    body["substring_index"] =
        substring_index(owner, Some(plan.source_has_substring_index()), state.phase)?;
    if !execute {
        body["next_command"] = json!([
            "quipu",
            "pilot",
            "set-prepare",
            "--db",
            source,
            "--owner-file",
            owner,
            "--graph-set",
            cat,
            "--graph",
            graph,
            "--execute"
        ]);
    }
    Ok(receipt(
        "set-prepare",
        execute,
        before,
        json!({"legacy":identity(Path::new(source)), "owner":identity(Path::new(owner))}),
        body,
    ))
}

fn status(rest: &[String]) -> Out {
    let f = parse(rest, &["--owner-file", "--graph-set"], &[])?;
    let owner = f.get("--owner-file")?;
    let before = identity(Path::new(owner));
    let candidate = open_ro(owner)?;
    let state = candidate
        .graph_set_prepare_status()
        .map_err(|e| e.to_string())?
        .ok_or("no set intent in this destination")?;
    if let Some(cat) = f.opt("--graph-set")
        && state.catalog_sha256 != hex::encode(Sha256::digest(catalog(cat)?))
    {
        return Err("planning catalog changed".into());
    }
    drop(candidate);
    let mut body = details(&state, owner, f.opt("--graph-set"));
    body["substring_index"] = substring_index(owner, None, state.phase)?;
    Ok(receipt(
        "set-status",
        false,
        before,
        identity(Path::new(owner)),
        body,
    ))
}

fn recover(rest: &[String]) -> Out {
    let f = parse(
        rest,
        &["--owner-file", "--graph-set"],
        &["--abort", "--execute"],
    )?;
    let (owner, cat) = (f.get("--owner-file")?, f.get("--graph-set")?);
    let bytes = catalog(cat)?;
    let before = identity(Path::new(owner));
    let candidate = open_ro(owner)?;
    let state = candidate
        .preview_graph_set_prepare_recovery(&bytes, f.on("--abort"))
        .map_err(|e| e.to_string())?;
    drop(candidate);
    let execute = f.on("--execute");
    let state = if execute {
        open_rw(owner)?
            .recover_graph_set_prepare(&bytes, f.on("--abort"))
            .map_err(|e| e.to_string())?
    } else {
        state
    };
    let mut body = details(&state, owner, Some(cat));
    body["substring_index"] = substring_index(owner, None, state.phase)?;
    Ok(receipt(
        "set-recover",
        execute,
        before,
        identity(Path::new(owner)),
        body,
    ))
}
