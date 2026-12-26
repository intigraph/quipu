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
/// dropping this ends the lock for every copy of the descriptor.
pub(super) struct HeldLock(File);

impl HeldLock {
    pub(super) fn new(locked: File) -> Self {
        Self(locked)
    }
}

impl std::ops::Deref for HeldLock {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}

impl std::ops::DerefMut for HeldLock {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.0
    }
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        // On failure the close that follows still releases the lock, as soon
        // as the last copy is gone. No holder can be admitted wrongly.
        let _ = self.0.unlock();
    }
}
