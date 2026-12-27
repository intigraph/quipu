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
    #[cfg(target_os = "linux")]
    marker: Option<memmap2::MmapMut>,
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
            #[cfg(target_os = "linux")]
            marker: owner_marker(),
            unlock,
        }
    }

    fn is_owner(&self) -> bool {
        if self.owner != std::process::id() {
            return false;
        }
        #[cfg(target_os = "linux")]
        {
            self.marker.as_ref().is_some_and(|page| {
                // SAFETY: the mapping owns one initialized byte. Reload it
                // because the kernel can clear it without a Rust write.
                #[allow(unsafe_code)]
                unsafe {
                    page.as_ptr().read_volatile() == 1
                }
            })
        }
        #[cfg(not(target_os = "linux"))]
        true
    }
}

// A child in a new PID namespace can have the very same PID as its parent.
// Linux clears this private byte in every forked copy, even for a raw fork.
// Never reset an inherited marker when the child acquires a lock of its own.
// If mapping or advice fails, rely on last close: that can delay reacquisition
// until exec, but cannot let a child explicitly unlock a live parent's file.
#[cfg(target_os = "linux")]
fn owner_marker() -> Option<memmap2::MmapMut> {
    let mut page = memmap2::MmapMut::map_anon(1).ok()?;
    // SAFETY: map_anon owns a page-aligned private anonymous mapping. The
    // advice covers its single byte and changes only future child mappings.
    #[allow(unsafe_code)]
    let status = unsafe { libc::madvise(page.as_mut_ptr().cast(), 1, libc::MADV_WIPEONFORK) };
    if status != 0 {
        return None;
    }
    page[0] = 1;
    Some(page)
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
        if self.is_owner() {
            let _ = (self.unlock)(&self.file);
        }
    }
}

#[cfg(all(test, unix))]
#[path = "fork_test.rs"]
pub(crate) mod fork_test;
