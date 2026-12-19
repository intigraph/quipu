//! The digest's sorted runs are charged against the spool allowance BEFORE
//! they are written: a forced spill and the residual run `finish` spills
//! beside earlier runs. A refused charge writes nothing, and the run
//! directory is removed.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use super::support::GraphDigest;
use super::{AbortReason, CutError};

fn lines(prefix: &str, count: usize) -> Vec<String> {
    (0..count)
        .rev()
        .map(|i| format!("{prefix}-{i:03}"))
        .collect()
}

/// Bytes a run of these lines writes: each line and its newline.
fn run_bytes(lines: &[String]) -> u64 {
    lines.iter().map(|l| l.len() as u64 + 1).sum()
}

/// The one run directory a digest made under `spool`.
fn run_dir(spool: &Path) -> PathBuf {
    let dirs: Vec<_> = std::fs::read_dir(spool)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    dirs.into_iter().next().unwrap()
}

/// Every byte under `dir`.
fn bytes_under(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum()
}

/// A charge against `allowance`, as the cut makes it: the running total is
/// kept, and a charge past the allowance is refused. Before each charge it
/// records what the run directory already holds.
fn budget<'a>(
    allowance: u64,
    spent: &'a Cell<u64>,
    dir: &'a Path,
    seen_on_disk: &'a Cell<u64>,
) -> impl Fn(u64) -> std::result::Result<(), CutError> + 'a {
    move |bytes| {
        seen_on_disk.set(bytes_under(dir));
        spent.set(spent.get() + bytes);
        if spent.get() > allowance {
            return Err(CutError::Aborted(AbortReason::SpoolQuota));
        }
        Ok(())
    }
}

fn in_memory_digest(all: &[String]) -> String {
    let spool = tempfile::tempdir().unwrap();
    let mut digest = GraphDigest::new(spool.path()).unwrap();
    for line in all {
        digest.push(line.clone());
    }
    digest
        .finish(|_| -> std::result::Result<(), CutError> {
            panic!("an unspilled digest wrote a run")
        })
        .unwrap()
}

#[test]
fn a_forced_spill_is_charged_before_it_is_written() {
    let run = lines("a", 20);
    let need = run_bytes(&run);
    for (allowance, fits) in [(need, true), (need - 1, false)] {
        let spool = tempfile::tempdir().unwrap();
        let mut digest = GraphDigest::new(spool.path()).unwrap();
        for line in &run {
            digest.push(line.clone());
        }
        let dir = run_dir(spool.path());
        let (spent, seen) = (Cell::new(0), Cell::new(u64::MAX));
        let result = digest.spill(budget(allowance, &spent, &dir, &seen));
        assert_eq!(seen.get(), 0, "bytes were on disk before the charge");
        assert_eq!(spent.get(), need, "the charge is the run's exact size");
        if fits {
            result.unwrap();
            assert_eq!(bytes_under(&dir), need, "written bytes equal the charge");
        } else {
            assert!(matches!(
                result,
                Err(CutError::Aborted(AbortReason::SpoolQuota))
            ));
            assert_eq!(bytes_under(&dir), 0, "a refused spill wrote bytes");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        }
        drop(digest);
        assert!(!dir.exists(), "the run directory outlived the digest");
    }
}

#[test]
fn the_residual_run_finish_spills_is_charged_before_it_is_written() {
    let first = lines("b", 12);
    let residual = lines("c", 9);
    let all: Vec<String> = first.iter().chain(&residual).cloned().collect();
    let want = in_memory_digest(&all);
    let need = run_bytes(&first) + run_bytes(&residual);
    for (allowance, fits) in [(need, true), (need - 1, false)] {
        let spool = tempfile::tempdir().unwrap();
        let mut digest = GraphDigest::new(spool.path()).unwrap();
        let dir = run_dir(spool.path());
        let (spent, seen) = (Cell::new(0), Cell::new(u64::MAX));
        let charge = budget(allowance, &spent, &dir, &seen);
        for line in &first {
            digest.push(line.clone());
        }
        digest.spill(&charge).unwrap();
        for line in &residual {
            digest.push(line.clone());
        }
        let result = digest.finish(&charge);
        assert_eq!(
            seen.get(),
            run_bytes(&first),
            "the residual run was on disk before its charge"
        );
        assert_eq!(spent.get(), need, "the residual run went uncharged");
        match result {
            Ok(hex) if fits => assert_eq!(hex, want, "the merged digest changed"),
            Err(CutError::Aborted(AbortReason::SpoolQuota)) if !fits => {}
            other => panic!("allowance {allowance} of {need}: {other:?}"),
        }
        assert!(!dir.exists(), "the run directory outlived the digest");
    }
}
