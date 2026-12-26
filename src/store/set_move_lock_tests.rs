//! Who holds the lifecycle lock when a stop refuses itself.
//!
//! `flock` belongs to the open file description. `Command::spawn` on any other
//! thread copies every descriptor into the child, which keeps them until its
//! `exec`. The child here is held at exactly that point, so the overlap does
//! not depend on the scheduler.
use super::*;
use std::io::{PipeWriter, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::Command;

const ALONE: &str = "QUIPU_STOP_LOCK_TEST_ALONE";

/// The held child has a copy of EVERY descriptor of its process, also those of
/// unrelated tests. So each test here runs its body in a process of its own.
fn alone(name: &str, body: impl FnOnce()) {
    if std::env::var_os(ALONE).is_some() {
        return body();
    }
    let module = module_path!().split_once("::").unwrap().1;
    let out = Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::{name}"), "--exact", "--nocapture"])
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
struct Forked {
    release: PipeWriter,
    spawn: Option<std::thread::JoinHandle<()>>,
}

impl Forked {
    fn now() -> Self {
        let (mut arrival, arrived) = std::io::pipe().unwrap();
        let (resume, release) = std::io::pipe().unwrap();
        let spawn = std::thread::spawn(move || {
            let mut command = Command::new("true");
            // SAFETY: the hook runs in the forked child and only makes the
            // async-signal-safe calls `write` and `read` on open pipes.
            #[allow(unsafe_code)]
            unsafe {
                command.pre_exec(move || {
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

/// The journal is opened for the fences and again for the crossing. A child
/// that has a copy of the first descriptor is not a second coordinator.
#[test]
fn a_child_forked_during_the_stop_does_not_refuse_it() {
    alone("a_child_forked_during_the_stop_does_not_refuse_it", || {
        let e = Enrolled::new(Lab::changed(false, false));
        e.stop(|_| Ok(())).unwrap();
        let expected = e.outcome();
        e.restore();
        let mut child = None;
        let moved = e.stop(|step| {
            if step == "fenced-record" && child.is_none() {
                child = Some(Forked::now());
            }
            Ok(())
        });
        assert!(moved.unwrap().cutover.published);
        assert!(child.is_some());
        assert_eq!(e.outcome(), expected);
        // The child also has a copy of both writer leases of that stop.
        assert!(e.stop(|_| Ok(())).unwrap().cutover.published);
    });
}

/// The other locks that one process takes, drops and takes again.
#[test]
fn a_forked_child_keeps_neither_a_dropped_lease_nor_a_dropped_latch() {
    use crate::store::ownership_latch::{exclusive, shared};
    let name = "a_forked_child_keeps_neither_a_dropped_lease_nor_a_dropped_latch";
    alone(name, || {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("store.db");
        let journal = dir.path().join("lineage.journal");
        let open = || Store::open(db.to_str().unwrap()).unwrap();
        let lease = |s: &Store| s.writer_lease.as_ref().unwrap().claim_exclusive();

        let (first, latch) = (open(), shared(&journal).unwrap());
        let _child = Forked::now();
        let second = open();
        // Holders that are still there refuse, with or without the child.
        assert!(lease(&second).is_err());
        assert!(exclusive(&journal).is_err());
        drop((first, second, latch));
        lease(&open()).unwrap();
        let transition = exclusive(&journal).unwrap();
        let _later = Forked::now();
        assert!(shared(&journal).is_err());
        drop(transition);
        shared(&journal).unwrap();
    });
}

/// A second coordinator is refused before the first fence, as often as it
/// asks, and the stop refuses every other one while it runs.
#[test]
fn a_real_second_holder_of_the_journal_is_refused() {
    alone("a_real_second_holder_of_the_journal_is_refused", || {
        let e = Enrolled::new(Lab::changed(false, false));
        let path = e.file("coordinator.json");
        let busy = |error: Error| {
            let error = error.to_string();
            assert!(
                error.contains("graph-set lifecycle: Resource temp"),
                "{error}"
            );
        };
        let holder = std::fs::File::options()
            .append(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        holder.try_lock().unwrap();
        // The refused attempt must not end the lock of the holder either.
        for _ in 0..2 {
            busy(e.stop(|_| Ok(())).unwrap_err());
        }
        assert!(!e.file("published.json").exists());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        drop(holder);

        let mut asked = 0;
        let moved = e.stop(|step| {
            if step != "files-read" && step != "complete" {
                let text = std::fs::read_to_string(&path).unwrap();
                let binding = serde_json::from_str(text.lines().next().unwrap()).unwrap();
                busy(Journal::existing(&path, &binding, false).err().unwrap());
                asked += 1;
            }
            Ok(())
        });
        assert!(moved.unwrap().cutover.published);
        assert!(asked > 0);
    });
}
