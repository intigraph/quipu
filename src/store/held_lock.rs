//! A whole-file lock that ends when its holder is dropped.
//!
//! The lock belongs to the open file description, not to one descriptor, so
//! closing our descriptor releases it only when no copy is left. While another
//! thread starts a child process, that child has a copy of every descriptor
//! until its `exec`. A lock released by closing alone can therefore still look
//! taken, and a process that takes the same lock again refuses itself.
//! Unlocking acts on the description, whoever still has a copy.
use std::fs::File;

/// A file whose lock the caller has just taken. It is never shared on purpose:
/// only the acquiring process may end the lock for all descriptor copies.
pub(crate) struct HeldLock {
    file: File,
    owner: u32,
    unlock: fn(&File) -> std::io::Result<()>,
}

impl HeldLock {
    pub(crate) fn new(file: File) -> Self {
        Self::with_unlock(file, File::unlock)
    }

    pub(crate) fn with_unlock(file: File, unlock: fn(&File) -> std::io::Result<()>) -> Self {
        Self {
            file,
            owner: std::process::id(),
            unlock,
        }
    }
}

impl std::ops::Deref for HeldLock {
    type Target = File;
    fn deref(&self) -> &File {
        &self.file
    }
}

impl std::ops::DerefMut for HeldLock {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.file
    }
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        // On failure the close that follows still releases the lock, as soon
        // as the last copy is gone. No holder can be admitted wrongly.
        if self.owner == std::process::id() {
            let _ = (self.unlock)(&self.file);
        }
    }
}

#[cfg(all(test, unix))]
#[path = "fork_test.rs"]
pub(crate) mod fork_test;
