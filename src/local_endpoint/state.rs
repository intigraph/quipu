//! Composition files live beneath a supervisor-provisioned, private directory.
//! Its ancestors must be trusted against rename for the endpoint's lifetime.
use std::{fs, path::Path};

use crate::{Error, Result};

fn denied() -> Error {
    Error::PolicyDenied("unsafe local state_dir or composition file".into())
}

fn private(meta: &fs::Metadata) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
            || (meta.is_file() && meta.nlink() != 1)
        {
            return Err(denied());
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reject reparse points, including junctions.
        if meta.file_attributes() & 0x400 != 0 {
            return Err(denied());
        }
    }
    Ok(())
}

pub(super) fn directory(dir: &Path) -> Result<()> {
    let meta = dir.symlink_metadata().map_err(|_| denied())?;
    if !meta.is_dir() {
        return Err(denied());
    }
    private(&meta)
}

/// Check before `SQLite` can follow a link, recover a journal or acquire a
/// lease. Only a missing main file permits exclusive creation.
pub(super) fn existing(path: &Path) -> Result<bool> {
    directory(path.parent().ok_or_else(denied)?)?;
    let mut exists = false;
    for suffix in [
        "",
        "-wal",
        "-shm",
        "-journal",
        ".writer-lease",
        ".lock",
        ".ownership.json",
    ] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match fs::symlink_metadata(name) {
            Ok(meta) if meta.is_file() => {
                private(&meta)?;
                exists |= suffix.is_empty();
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(denied()),
        }
    }
    Ok(exists)
}
