//! Unit tests for the episode phase clock.
use super::*;
use std::time::Duration;
#[test]
fn nested_phases_partition_time_and_restore_parent() {
    let start = Instant::now();
    let mut s = Clock::new(Phase::Resolution, start);
    let parent = s.switch(Phase::NearDuplicate, start + Duration::from_secs(2));
    s.switch(parent, start + Duration::from_secs(5));
    s.switch(Phase::Bookkeeping, start + Duration::from_secs(7));
    assert_eq!(s.seconds[Phase::Resolution as usize], 4.);
    assert_eq!(s.seconds[Phase::NearDuplicate as usize], 3.);
    assert_eq!(s.seconds.iter().sum::<f64>(), 7.);
}
#[test]
fn inactive_spans_errors_and_unwinds_do_not_leak_context() {
    assert!(phase(Phase::Commit).previous.is_none());
    assert_eq!(
        observe_episode("profile-test", || {
            let _writer = writer_window();
            Err::<(), _>(7)
        }),
        Err(7)
    );
    let _ = std::panic::catch_unwind(|| {
        observe_episode("profile-test", || {
            let _writer = writer_window();
            let _phase = phase(Phase::Insert);
            panic!("fixture");
        })
    });
    assert!(CURRENT.with(|c| c.borrow().is_none()));
    observe_episode("profile-test", || {
        let _writer = writer_window();
        let _outer = phase(Phase::Resolution);
        observe_episode("nested-profile-test", || {
            let _writer = writer_window();
            let _inner = phase(Phase::Commit);
        });
        assert_eq!(
            CURRENT.with(|c| c.borrow().as_ref().unwrap().clock.phase),
            Phase::Resolution
        );
    });
    assert!(CURRENT.with(|c| c.borrow().is_none()));
}

#[test]
fn unlocked_intervals_do_not_advance_any_phase() {
    observe_episode("profile-windows", || {
        assert!(phase(Phase::Insert).previous.is_none());
        {
            let _writer = writer_window();
            let _insert = phase(Phase::Insert);
        }
        let first = CURRENT.with(|c| c.borrow().as_ref().unwrap().clock.seconds);
        {
            let _inactive = phase(Phase::Resolution);
        }
        assert_eq!(
            CURRENT.with(|c| c.borrow().as_ref().unwrap().clock.seconds),
            first
        );
        {
            let _writer = writer_window();
            let _embedding = phase(Phase::Embedding);
        }
        CURRENT.with(|c| {
            let c = c.borrow();
            let s = c.as_ref().unwrap();
            assert_eq!(s.windows, 2);
            assert_eq!(s.depth, 0);
            assert_eq!(s.clock.seconds[Phase::Resolution as usize], 0.);
            assert!(s.clock.seconds[Phase::Insert as usize] > 0.);
            assert!(s.clock.seconds[Phase::Embedding as usize] > 0.);
        });
    });
}

#[test]
fn reader_spans_charge_only_inside_preparation_and_restore_parent() {
    assert!(reader_phase(Phase::ReaderShacl).restore.is_none());
    let request = Request::new(Instant::now());
    request.enter(Phase::ReaderPreparation);
    preparing(Some(request.clone()), || {
        let outer = reader_phase(Phase::ReaderAcquire);
        {
            let _inner = reader_phase(Phase::ReaderShacl);
            assert_eq!(request.clock().phase, Phase::ReaderShacl);
        }
        assert_eq!(request.clock().phase, Phase::ReaderAcquire);
        drop(outer);
        assert_eq!(request.clock().phase, Phase::ReaderPreparation);
        // Writer spans stay inactive on the reader thread.
        assert!(phase(Phase::Insert).previous.is_none());
    });
    assert!(PREPARING.with(|c| c.borrow().is_none()));
    let _ = std::panic::catch_unwind(|| {
        preparing(Some(Request::new(Instant::now())), || panic!("fixture"))
    });
    assert!(PREPARING.with(|c| c.borrow().is_none()));
    let seconds = request.clock().seconds;
    assert!(seconds[Phase::ReaderAcquire as usize] > 0.);
    assert!(seconds[Phase::ReaderShacl as usize] > 0.);
}
