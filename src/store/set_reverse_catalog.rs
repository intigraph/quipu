use super::*;
use crate::store::set_prepare::Status;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

pub(super) fn read(path: &Path) -> Result<Vec<u8>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(refused)?;
    let meta = file.metadata().map_err(refused)?;
    if !meta.is_file() || meta.permissions().mode() & 0o022 != 0 || meta.len() > 1024 * 1024 {
        return Err(refused("catalog must be a protected bounded regular file"));
    }
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(refused)?;
    if bytes.len() > 1024 * 1024 {
        return Err(refused("catalog exceeds bound"));
    }
    Ok(bytes)
}

pub(super) fn legacy_pin(store: &Store, prepared: &Status) -> Result<()> {
    let path = store
        .conn
        .path()
        .ok_or_else(|| refused("disk legacy required"))?;
    let meta = std::fs::symlink_metadata(path).map_err(refused)?;
    if !meta.is_file()
        || store.store_id()? != prepared.source.store_id
        || store.log_epoch()? != prepared.source.log_epoch
        || meta.dev() != prepared.source.device
        || meta.ino() != prepared.source.inode
    {
        return Err(refused("legacy file identity or epoch changed"));
    }
    Ok(())
}

pub(super) fn validate(
    current: &GraphSetCatalog,
    next: &GraphSetCatalog,
    sealed: &Status,
    graph: &str,
) -> Result<()> {
    let owner = current
        .physical()
        .routes()
        .find(|r| r.store_id == sealed.destination.store_id)
        .ok_or_else(|| refused("missing prepared physical owner"))?;
    let members: Vec<_> = sealed.members.iter().map(|m| m.graph.as_str()).collect();
    if current.physical().revision() != sealed.catalog_revision
        || next.physical().revision()
            != sealed
                .catalog_revision
                .checked_add(1)
                .ok_or_else(|| refused("revision overflow"))?
        || owner.generation != sealed.route_generation
        || owner.log_epoch != sealed.destination.log_epoch
        || current.owner_graphs(graph)? != members
        || current.physical().legacy_participant() != next.physical().legacy_participant()
        || current.physical().legacy_store_id() != next.physical().legacy_store_id()
        || !current
            .physical()
            .routes()
            .filter(|r| r.store_id != sealed.destination.store_id)
            .eq(next.physical().routes())
    {
        return Err(refused("catalog does not reverse exactly the pinned set"));
    }
    for route in next.physical().routes() {
        if current.owner_graphs(&route.graph)? != next.owner_graphs(&route.graph)? {
            return Err(refused("unrelated membership changed"));
        }
    }
    let root = crate::schema::ROOT_GRAPH_IRI;
    let mut expected: BTreeSet<_> = current.owner_graphs(root)?.into_iter().collect();
    expected.extend(members);
    if expected != next.owner_graphs(root)?.into_iter().collect() {
        return Err(refused("successor changes unrelated legacy membership"));
    }
    Ok(())
}

pub(super) fn publish(path: &Path, expected: &[u8], next: &[u8]) -> Result<()> {
    if read(path)? != expected {
        return Err(refused("catalog changed before publication"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| refused("catalog needs parent"))?;
    let temp = parent.join(format!(
        ".set-reverse-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(refused)?
            .as_nanos()
    ));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .map_err(refused)?;
        file.write_all(next).map_err(refused)?;
        file.sync_all().map_err(refused)?;
        std::fs::rename(&temp, path).map_err(refused)?;
        std::fs::File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(refused)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}
