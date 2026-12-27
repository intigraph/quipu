//! Who holds the lifecycle lock when a stop refuses itself.
//!
//! `flock` belongs to the open file description. `Command::spawn` on any other
//! thread copies every descriptor into the child, which keeps them until its
//! `exec`. The child here is held at exactly that point, so the overlap does
//! not depend on the scheduler.
use super::*;
use crate::store::held_lock::fork_test::{Forked, alone};

/// The journal is opened for the fences and again for the crossing. A child
/// that has a copy of the first descriptor is not a second coordinator.
#[test]
fn a_child_forked_during_the_stop_does_not_refuse_it() {
    alone(|| {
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
    alone(|| {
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
    alone(|| {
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

#[test]
fn interrupted_stop_resumes_and_reverses_with_a_forked_child() {
    alone(|| check_interruption_at_every_step(Forked::now));
}
