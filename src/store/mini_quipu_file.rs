//! Fresh-file admission in a protected, owner-controlled native directory.
//! The directory is local owner configuration, never remote seat input. Its
//! privileged owner is trusted; this is not a sandbox against that owner.
use crate::{Result, Store, mini_quipu_refusal::Refusal};
use rusqlite::{Connection, OpenFlags};
use std::fs::{File, Metadata, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const SUFFIXES: &[&str] = &["", "-wal", "-shm", "-journal", ".writer-lease"];

fn denied() -> crate::Error {
    Refusal::ConfinedPath.error("mini-quipu path is not a protected regular-file namespace")
}

/// Resolve only one filename under an existing protected directory.
pub(super) fn confined(root: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || name == "."
        || name.contains("..")
        || name.contains(['/', '\\', ':'])
        || name.contains('\0')
    {
        return Err(denied());
    }
    let canonical = root.canonicalize().map_err(|_| denied())?;
    // Canonicalizing is not permission to follow a configured symlink.
    let absolute = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir().map_err(|_| denied())?.join(root)
    };
    if canonical != absolute {
        return Err(denied());
    }
    Ok(canonical.join(name))
}

/// The CLI-facing namespace also excludes group/world directory access.
pub(super) fn private_confined(root: &Path, name: &str) -> Result<PathBuf> {
    let path = confined(root, name)?;
    let metadata = std::fs::symlink_metadata(root).map_err(|_| denied())?;
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(denied());
    }
    Ok(path)
}

pub(super) struct Fresh {
    path: PathBuf,
    root_path: PathBuf,
    root: File,
    expected: Option<Metadata>,
    created: bool,
}

impl Fresh {
    pub(super) fn admit(path: &Path) -> Result<Self> {
        let root_path = path
            .parent()
            .ok_or_else(denied)?
            .canonicalize()
            .map_err(|_| denied())?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(denied)?;
        let selected = confined(path.parent().ok_or_else(denied)?, name)?;
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&root_path)
            .map_err(|_| denied())?;
        let metadata = root.metadata().map_err(|_| denied())?;
        // SAFETY: geteuid has no memory or lifetime preconditions.
        #[allow(unsafe_code)]
        let uid = unsafe { libc::geteuid() };
        if metadata.uid() != uid || metadata.permissions().mode() & 0o022 != 0 {
            return Err(denied());
        }
        let fresh = Self {
            path: selected,
            root_path,
            root,
            expected: None,
            created: false,
        };
        fresh.check_root()?;
        for suffix in SUFFIXES {
            match std::fs::symlink_metadata(fresh.sibling(suffix)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => {
                    return Err(Refusal::DestinationExists
                        .error("mini-quipu destination or sidecar exists"));
                }
            }
        }
        Ok(fresh)
    }

    fn sibling(&self, suffix: &str) -> PathBuf {
        let mut value = self.path.as_os_str().to_owned();
        value.push(suffix);
        PathBuf::from(value)
    }

    fn check_root(&self) -> Result<()> {
        let original = self.root.metadata().map_err(|_| denied())?;
        let current = std::fs::symlink_metadata(&self.root_path).map_err(|_| denied())?;
        if !current.is_dir() || current.dev() != original.dev() || current.ino() != original.ino() {
            return Err(denied());
        }
        Ok(())
    }

    fn check_file(&self) -> Result<()> {
        self.check_root()?;
        let expected = self.expected.as_ref().ok_or_else(denied)?;
        let current = std::fs::symlink_metadata(&self.path).map_err(|_| denied())?;
        if !current.is_file()
            || current.nlink() != 1
            || current.dev() != expected.dev()
            || current.ino() != expected.ino()
        {
            return Err(denied());
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn open(&mut self) -> Result<Store> {
        self.open_in_space(0)
    }

    pub(super) fn open_in_space(&mut self, space: i64) -> Result<Store> {
        self.open_after_create_in_space(space, || {})
    }

    #[cfg(test)]
    fn open_after_create(&mut self, after_create: impl FnOnce()) -> Result<Store> {
        self.open_after_create_in_space(0, after_create)
    }

    fn open_after_create_in_space(
        &mut self,
        space: i64,
        after_create: impl FnOnce(),
    ) -> Result<Store> {
        self.check_root()?;
        let name = self.path.file_name().ok_or_else(denied)?;
        let fd = rustix::fs::openat(
            &self.root,
            name,
            rustix::fs::OFlags::RDWR
                | rustix::fs::OFlags::CREATE
                | rustix::fs::OFlags::EXCL
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::NONBLOCK
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::from_raw_mode(0o600),
        )
        .map_err(|e| {
            if e == rustix::io::Errno::EXIST {
                Refusal::DestinationExists.error("mini-quipu destination exists")
            } else {
                denied()
            }
        })?;
        let file = File::from(fd);
        self.created = true;
        self.expected = Some(file.metadata().map_err(|_| denied())?);
        // Close BEFORE SQLite takes POSIX locks: closing any descriptor of a
        // database later would release this process's locks on that inode.
        drop(file);
        after_create();
        let conn = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        self.check_file()?;
        super::read::mounted_file_unchanged(&conn)?;
        Store::init_fresh_in_space(conn, space)
    }

    pub(super) fn cleanup(&self) -> Result<()> {
        if !self.created {
            return Ok(());
        }
        self.check_file().map_err(|_| {
            Refusal::CleanupUnknown
                .error("mini-quipu cleanup could not verify the created file; nothing was removed")
        })?;
        for suffix in SUFFIXES {
            let path = self.sibling(suffix);
            match std::fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Ok(meta) if meta.is_file() && meta.nlink() == 1 => {}
                _ => {
                    return Err(Refusal::CleanupUnknown
                        .error("mini-quipu cleanup found an unverifiable sidecar"));
                }
            }
            rustix::fs::unlinkat(
                &self.root,
                path.file_name().ok_or_else(denied)?,
                rustix::fs::AtFlags::empty(),
            )
            .map_err(|_| {
                Refusal::CleanupUnknown.error("mini-quipu cleanup could not remove a created file")
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_files_links_sidecars_and_nonregular_paths_are_untouched() {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        let path = dir.path().join("mini.db");
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"retained").unwrap();
        for suffix in SUFFIXES {
            let mut candidate = path.as_os_str().to_owned();
            candidate.push(suffix);
            let candidate = PathBuf::from(candidate);
            std::os::unix::fs::symlink(&victim, &candidate).unwrap();
            assert!(Fresh::admit(&path).is_err());
            assert_eq!(std::fs::read(&victim).unwrap(), b"retained");
            std::fs::remove_file(candidate).unwrap();
        }
        std::fs::create_dir(&path).unwrap();
        assert!(Fresh::admit(&path).is_err());
        for name in [
            "../escape",
            "/absolute",
            "x/y",
            "x\\y",
            "file:thing",
            ".",
            "..",
        ] {
            assert!(confined(dir.path(), name).is_err());
        }
    }

    #[test]
    fn exclusive_open_loses_a_race_without_mutating_or_removing_the_winner() {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        let path = dir.path().join("mini.db");
        let mut fresh = Fresh::admit(&path).unwrap();
        std::fs::write(&path, b"winner").unwrap();
        assert!(fresh.open().is_err());
        fresh.cleanup().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"winner");
    }

    #[test]
    fn replacement_after_exclusive_create_refuses_before_initialization() {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        let path = dir.path().join("mini.db");
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"untouched").unwrap();
        let mut fresh = Fresh::admit(&path).unwrap();
        assert!(
            fresh
                .open_after_create(|| {
                    std::fs::rename(&path, dir.path().join("original")).unwrap();
                    std::os::unix::fs::symlink(&victim, &path).unwrap();
                })
                .is_err()
        );
        assert_eq!(
            fresh.cleanup().unwrap_err().mini_quipu_refusal(),
            Some(Refusal::CleanupUnknown)
        );
        assert_eq!(std::fs::read(&victim).unwrap(), b"untouched");
    }

    #[test]
    fn confined_entry_requires_a_private_directory_and_refuses_a_linked_root() {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_confined(dir.path(), "mini.db").is_err());
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            private_confined(dir.path(), "mini.db").unwrap(),
            dir.path().join("mini.db")
        );
        let link = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path(), &link).unwrap();
        assert!(private_confined(&link, "mini.db").is_err());
    }

    #[test]
    fn checked_cleanup_removes_own_files_and_reports_replaced_file_as_unknown() {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        let path = dir.path().join("mini.db");
        let mut fresh = Fresh::admit(&path).unwrap();
        let store = fresh.open().unwrap();
        drop(store);
        fresh.cleanup().unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let mut fresh = Fresh::admit(&path).unwrap();
        let store = fresh.open().unwrap();
        drop(store);
        std::fs::rename(&path, dir.path().join("original.db")).unwrap();
        std::fs::write(&path, b"foreign").unwrap();
        assert_eq!(
            fresh.cleanup().unwrap_err().mini_quipu_refusal(),
            Some(Refusal::CleanupUnknown)
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"foreign");
    }
}
