use std::io::{PipeWriter, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::Command;

const ALONE: &str = "QUIPU_STOP_LOCK_TEST_ALONE";

/// The held child has a copy of EVERY descriptor of its process, also those of
/// unrelated tests. So each test here runs its body in a process of its own.
pub(crate) fn alone(body: impl FnOnce()) {
    if std::env::var_os(ALONE).is_some() {
        return body();
    }
    let thread = std::thread::current();
    let name = thread.name().unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture"])
        .env(ALONE, "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A child that has forked and not yet reached `exec`, until this is dropped.
pub(crate) struct Forked {
    release: PipeWriter,
    spawn: Option<std::thread::JoinHandle<()>>,
}

impl Forked {
    pub(crate) fn now() -> Self {
        let (mut arrival, arrived) = std::io::pipe().unwrap();
        let (resume, release) = std::io::pipe().unwrap();
        let writer = release.as_raw_fd();
        let spawn = std::thread::spawn(move || {
            let mut command = Command::new("true");
            // SAFETY: the hook runs in the forked child and only makes the
            // async-signal-safe calls `close`, `write` and `read`. The parent
            // owns release until arrival. Close the child's copy so a killed
            // parent produces EOF instead of leaving the child waiting forever.
            #[allow(unsafe_code)]
            unsafe {
                command.pre_exec(move || {
                    rustix::io::close(writer);
                    rustix::io::write(&arrived, b"f")?;
                    rustix::io::read(&resume, &mut [0; 1])?;
                    Ok(())
                });
            }
            assert!(command.status().unwrap().success());
        });
        arrival.read_exact(&mut [0; 1]).unwrap();
        Self {
            release,
            spawn: Some(spawn),
        }
    }
}

impl Drop for Forked {
    fn drop(&mut self) {
        self.release.write_all(b"x").unwrap();
        self.spawn.take().unwrap().join().unwrap();
    }
}

#[test]
fn forked_child_dropping_its_copy_preserves_parent_lock() {
    check_child_drop(false);
}

#[test]
#[cfg(target_os = "linux")]
fn forked_child_with_matching_pid_preserves_parent_lock() {
    check_child_drop(true);
}

fn check_child_drop(matching_pid: bool) {
    alone(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        let file = std::fs::File::create(&path).unwrap();
        file.try_lock().unwrap();
        let mut held = Some(super::HeldLock::new(file));
        let mut command = Command::new("true");
        // SAFETY: drop only the file guard, never SQLite or other Store state.
        // The child only reads process identity and closes its descriptor.
        #[allow(unsafe_code)]
        unsafe {
            command.pre_exec(move || {
                // Model PID 1 in a nested PID namespace without requiring
                // namespace privileges. Only the child's copy is changed.
                if matching_pid && let Some(lock) = &mut held {
                    lock.owner = std::process::id();
                }
                drop(held.take());
                Ok(())
            });
        }
        assert!(command.status().unwrap().success());
        let other = std::fs::File::open(path).unwrap();
        assert!(matches!(
            other.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        // Another inherited descriptor must not delay the real owner.
        let _child = Forked::now();
        drop(command);
        other.try_lock().unwrap();
    });
}

#[test]
fn forked_child_does_not_extend_writer_lock() {
    alone(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("writer.db");
        let acquire = || crate::writer_lock::WriterLock::acquire(path.to_str().unwrap());
        let guard = acquire().unwrap();
        let _child = Forked::now();
        assert!(acquire().is_err());
        drop(guard);
        acquire().unwrap();
    });
}
