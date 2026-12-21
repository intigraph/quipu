//! `pilot retire` (aegis-4qv.4): wraps `quipu::store::retire_pilot_owner`.
//!
//! Retires the reversed pilot owner's witness authority to the legacy ROOT
//! placement: witness reserve, journal Retiring, witness retire, journal
//! Retired. No activation. Dry run (the default) reports the planned request
//! and writes nothing. The retirement is unsigned; the report says so.
//! `--root-principal` and `--operator` are checked against the
//! infrastructure-identity scoped registry when one is enabled, before any
//! catalog, witness or database is read.
use super::{Flags, Out, identity, parse, receipt};
use quipu::graph_catalog::{Catalog, GraphSetCatalog};
use serde_json::json;
use std::path::Path;

fn catalog(flags: &Flags, name: &str) -> Result<Catalog, String> {
    Catalog::load_file(Path::new(flags.get(name)?)).map_err(|e| format!("{name}: {e}"))
}

pub(super) fn retire(verb: &str, rest: &[String]) -> Out {
    let mut allowed = vec![
        "--journal",
        "--legacy-db",
        "--root-principal",
        "--operator",
        "--owner-file",
        "--catalog",
        "--next-catalog",
        "--witness-config",
        "--identity-registry",
    ];
    let successor = matches!(verb, "set-activate" | "set-write");
    if successor {
        allowed.push("--legacy-witness-config");
    }
    if verb == "set-write" {
        allowed.extend([
            "--authority",
            "--graph",
            "--subject",
            "--predicate",
            "--value",
        ]);
    }
    let flags: Flags = parse(rest, &allowed, &["--execute"])?;
    let absolute = |name: &str| {
        std::path::absolute(flags.get(name)?).map_err(|_| format!("{name} is not a usable path"))
    };
    let (journal, legacy) = (absolute("--journal")?, absolute("--legacy-db")?);
    let owner = absolute("--owner-file")?;
    let (config, configured) =
        super::enroll::load_witness(Path::new(flags.get("--witness-config")?))?;
    let registry = super::principal::registry_path(configured, flags.opt("--identity-registry"))?;
    let (legacy_config, registry) = if successor {
        let (legacy, configured) =
            super::enroll::load_witness(Path::new(flags.get("--legacy-witness-config")?))?;
        if registry.is_some() && configured.is_some() && registry != configured {
            return Err("witness configurations name different identity registries".into());
        }
        (Some(legacy), registry.or(configured))
    } else {
        (None, registry)
    };
    let verification = super::principal::verify(
        registry.as_deref(),
        &[
            ("--root-principal", flags.get("--root-principal")?),
            ("--operator", flags.get("--operator")?),
        ],
    )?;
    let execute = flags.on("--execute");
    let identities = || json!({"journal": identity(&journal), "legacy": identity(&legacy), "owner": identity(&owner)});
    let before = identities();
    let root_principal = flags.get("--root-principal")?;
    let operator = flags.get("--operator")?;
    let retire = |current: &Catalog, next: &Catalog, evidence| {
        let request = quipu::store::PilotRetire {
            journal: &journal,
            legacy_db: &legacy,
            root_principal,
            operator,
            owner_db: &owner,
            current,
            next,
            execute,
        };
        match evidence {
            Some(set) if successor => {
                let legacy = legacy_config.as_ref().ok_or("missing legacy witness")?;
                let authority;
                let write = if verb == "set-write" {
                    authority =
                        serde_json::from_slice(&super::set::catalog(flags.get("--authority")?)?)
                            .map_err(|_| "invalid authority document")?;
                    Some((
                        &authority,
                        flags.get("--graph")?,
                        flags.get("--subject")?,
                        flags.get("--predicate")?,
                        flags.get("--value")?,
                    ))
                } else {
                    None
                };
                request.successor(&config, legacy, set, write)
            }
            Some(set) => quipu::store::retire_pilot_set_owner(&config, &request, set),
            None => quipu::store::retire_pilot_owner(&config, &request),
        }
        .map_err(|e| e.to_string())
    };
    let report = if verb == "set-retire" || successor {
        let current = super::set::catalog(flags.get("--catalog")?)?;
        let next = super::set::catalog(flags.get("--next-catalog")?)?;
        retire(
            GraphSetCatalog::from_json(&current)
                .map_err(|e| e.to_string())?
                .physical(),
            GraphSetCatalog::from_json(&next)
                .map_err(|e| e.to_string())?
                .physical(),
            Some(quipu::store::SetRetirement {
                current: &current,
                next: &next,
            }),
        )?
    } else {
        retire(
            &catalog(&flags, "--catalog")?,
            &catalog(&flags, "--next-catalog")?,
            None,
        )?
    };
    Ok(receipt(
        verb,
        execute,
        before,
        identities(),
        json!({(if successor { "successor" } else { "retirement" }): report, "principal_verification": verification}),
    ))
}
