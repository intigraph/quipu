//! Trusted local read-policy construction; no HTTP route or credential issuance.
use super::{Out, identity, parse, receipt};
use quipu::read_authorization::{OwnerReadPolicy, ReadGrant};
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

const MAX_GRANT_BYTES: u64 = 64 * 1024;

fn protected(path: &Path) -> Result<fs::Metadata, String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "protected file unavailable")?;
    if !path.is_absolute()
        || !meta.file_type().is_file()
        || meta.nlink() != 1
        || meta.permissions().mode() & 0o077 != 0
    {
        return Err("protected regular file required".into());
    }
    Ok(meta)
}

fn grant(path: &Path) -> Result<ReadGrant, String> {
    if protected(path)?.len() > MAX_GRANT_BYTES {
        return Err("grant file exceeds size bound".into());
    }
    let file = fs::File::open(path).map_err(|_| "grant file unavailable")?;
    let mut bytes = Vec::new();
    file.take(MAX_GRANT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "grant file unreadable")?;
    if bytes.len() as u64 > MAX_GRANT_BYTES {
        return Err("grant file exceeds size bound".into());
    }
    // Deserialize directly, preserving duplicate-field and unknown-field refusal.
    serde_json::from_slice(&bytes).map_err(|_| "malformed read grant".into())
}

pub(super) fn apply(rest: &[String]) -> Out {
    let flags = parse(
        rest,
        &["--file", "--owner", "--grant-file", "--source"],
        &["--execute"],
    )?;
    let path = Path::new(flags.get("--file")?);
    let owner = flags.get("--owner")?;
    let input = Path::new(flags.get("--grant-file")?);
    let provenance = flags.get("--source")?;
    let execute = flags.on("--execute");
    let parent = path.parent().ok_or("policy parent unavailable")?;
    let directory = fs::symlink_metadata(parent).map_err(|_| "policy parent unavailable")?;
    if !path.is_absolute()
        || !directory.file_type().is_dir()
        || directory.permissions().mode() & 0o077 != 0
    {
        return Err("private policy directory required".into());
    }
    let proposed = grant(input)?;
    let exists = match fs::symlink_metadata(path) {
        Ok(meta) => {
            let policy = protected(path)?;
            let packet = protected(input)?;
            if meta.uid() != directory.uid()
                || (policy.dev(), policy.ino()) == (packet.dev(), packet.ino())
            {
                return Err("separate owner-controlled policy required".into());
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return Err("policy file unavailable".into()),
    };
    let file = path.to_str().ok_or("policy path is not UTF-8")?;
    // Existing files must already validate as dedicated read authority. Never
    // initialize a control graph in an arbitrary existing application store.
    let previous = if exists {
        OwnerReadPolicy::open_existing(file, owner)
    } else {
        OwnerReadPolicy::open(":memory:", owner)
    }
    .map_err(|_| "read policy unavailable")?;
    let before_generation = previous
        .preflight_apply(&proposed, provenance)
        .map_err(|_| "read grant preflight refused")?;
    drop(previous);
    let before = identity(path);
    let generation = if execute {
        if !exists {
            // Refuse a racing replacement; a partial initialization is retained
            // for inspection rather than silently overwriting it on retry.
            let created = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .map_err(|_| "new policy creation refused")?;
            if created
                .metadata()
                .map_err(|_| "new policy unavailable")?
                .uid()
                != directory.uid()
            {
                return Err("new policy must belong to its private directory owner".into());
            }
            drop(created);
        }
        let mut writer =
            OwnerReadPolicy::open(file, owner).map_err(|_| "policy writer unavailable")?;
        let committed = writer
            .apply(&proposed, provenance)
            .map_err(|_| "read grant apply refused")?;
        drop(writer);
        let served = OwnerReadPolicy::open_existing(file, owner)
            .and_then(|policy| policy.generation())
            .map_err(|_| "committed policy readback unavailable")?;
        if served != committed {
            return Err("committed policy generation changed; inspect before retry".into());
        }
        served
    } else {
        before_generation
    };
    Ok(receipt(
        "read-policy",
        execute,
        before,
        identity(path),
        json!({"grant_id": proposed.id, "revision": proposed.revision,
            "revoked": proposed.revoked, "before_generation": before_generation,
            "generation": generation}),
    ))
}
