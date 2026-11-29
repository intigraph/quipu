//! Operator packet only; no secret is accepted or printed by this command.
#[cfg(unix)]
use std::io::Read;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    grant: quipu::attest_gateway::Grant,
    #[serde(default)]
    proposal: Option<quipu::store::attested_write::Proposal>,
}

#[cfg(unix)]
fn read_packet(path: &std::path::Path) -> Result<Packet, &'static str> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|_| "packet directory unavailable")?
            .join(path)
    };
    if std::fs::canonicalize(&absolute).map_err(|_| "packet path unavailable")? != absolute {
        return Err("packet path must have no symlink or ambiguous components");
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "packet file unavailable")?;
    let meta = file.metadata().map_err(|_| "packet metadata unavailable")?;
    // Only the invoker or root may supply the owner-policy packet. It is not a
    // bearer, but group/other writers must not change it before enrollment.
    let uid = rustix::process::geteuid().as_raw();
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.mode() & 0o022 != 0
        || (meta.uid() != 0 && meta.uid() != uid)
        || meta.len() > 262144
    {
        return Err("packet ownership, mode, type or size refused");
    }
    let mut bytes = Vec::new();
    file.take(262145)
        .read_to_end(&mut bytes)
        .map_err(|_| "packet read unavailable")?;
    if bytes.len() > 262144 {
        return Err("packet byte budget exceeded");
    }
    serde_json::from_slice(&bytes).map_err(|_| "malformed gateway packet")
}

#[cfg(not(unix))]
fn read_packet(_: &std::path::Path) -> Result<Packet, &'static str> {
    Err("gateway owner packet requires qualified Unix file custody")
}

pub(super) fn status(args: &[String], db_path: &str) {
    let store = crate::cli_open::open_store(db_path);
    let grant = store
        .attest_gateway_grant_status(&args[3])
        .unwrap_or_else(|e| super::fail(e));
    println!(
        "{}",
        serde_json::json!({"found":grant.is_some(),"grant":grant})
    );
}

pub(super) fn apply(args: &[String], db_path: &str) {
    let packet = read_packet(std::path::Path::new(&args[3])).unwrap_or_else(|e| super::fail(e));
    packet.grant.validate().unwrap_or_else(|e| super::fail(e));
    if !packet.grant.revoked && packet.proposal.is_none() {
        super::fail("active gateway grant requires its complete exact proposal");
    }
    let mut store = crate::cli_open::open_store(db_path);
    store
        .attest_gateway_grant_apply(&packet.grant, packet.proposal.as_ref())
        .unwrap_or_else(|e| super::fail(e));
    if store
        .attest_gateway_grant_status(&packet.grant.id)
        .unwrap_or_else(|e| super::fail(e))
        .as_ref()
        != Some(&packet.grant)
    {
        super::fail("gateway grant read-back UNKNOWN; inspect before any retry");
    }
    println!(
        "{}",
        serde_json::json!({"id":packet.grant.id,"revision":packet.grant.revision,"revoked":packet.grant.revoked})
    );
}
