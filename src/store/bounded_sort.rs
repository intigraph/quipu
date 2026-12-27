//! Sort the canonical rows of one graph with a fixed amount of memory.
//!
//! The graph digests hash their rows in sorted order. A member can be as large
//! as the store, so its rows are sorted in runs: a run that reaches the budget
//! moves to an unnamed temporary file, and the runs are merged at the end. The
//! order, and so the digest, does not depend on the budget.
use super::Store;
use crate::{Error, Result};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::path::PathBuf;

/// Memory for the rows of one member. Two files are read at the same time.
const BUDGET: usize = 512 * 1024 * 1024;
/// Vector header and allocator overhead of one row.
const ROW_OVERHEAD: usize = 40;

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Store(format!("sorting graph rows: {error}"))
}

pub(super) struct SortedRows {
    /// Beside the database: as protected as its rows, and never a memory disk
    /// unless the database itself is on one.
    dir: PathBuf,
    budget: usize,
    held: usize,
    rows: Vec<Vec<u8>>,
    runs: Vec<File>,
}

#[cfg(test)]
thread_local! {
    // Force the next sort on this test thread to spill its first row.
    pub(super) static NEXT_SPILL_DIR: std::cell::Cell<Option<PathBuf>> = const { std::cell::Cell::new(None) };
}

impl SortedRows {
    pub(super) fn new(store: &Store) -> Self {
        #[cfg(test)]
        if let Some(dir) = NEXT_SPILL_DIR.take() {
            return Self::with_budget(dir, 0);
        }
        let dir = store
            .conn
            .path()
            .and_then(|path| std::path::Path::new(path).parent())
            .filter(|dir| dir.is_dir())
            .map_or_else(std::env::temp_dir, PathBuf::from);
        Self::with_budget(dir, BUDGET)
    }

    fn with_budget(dir: PathBuf, budget: usize) -> Self {
        Self {
            dir,
            budget,
            held: 0,
            rows: Vec::new(),
            runs: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, row: Vec<u8>) -> Result<()> {
        self.held += row.capacity() + ROW_OVERHEAD;
        self.rows.push(row);
        if self.held > self.budget {
            self.spill().map_err(failed)?;
        }
        Ok(())
    }

    fn spill(&mut self) -> std::io::Result<()> {
        self.rows.sort_unstable();
        let mut out = BufWriter::with_capacity(1 << 20, tempfile::tempfile_in(&self.dir)?);
        for row in self.rows.drain(..) {
            out.write_all(&(row.len() as u64).to_le_bytes())?;
            out.write_all(&row)?;
        }
        let mut run = out.into_inner().map_err(std::io::Error::other)?;
        run.rewind()?;
        self.runs.push(run);
        self.held = 0;
        Ok(())
    }

    /// Visit every row in byte order, duplicates included.
    pub(super) fn each(self, mut visit: impl FnMut(&[u8])) -> Result<()> {
        let mut rows = self.merged()?;
        while let Some(row) = rows.next()? {
            visit(&row);
        }
        Ok(())
    }

    /// The same visit, one row at a time, to walk two members side by side.
    pub(super) fn merged(mut self) -> Result<Merged> {
        self.rows.sort_unstable();
        let mut runs: Vec<Run> = vec![Run::Held(self.rows.into_iter())];
        runs.extend(
            self.runs
                .into_iter()
                .map(|file| Run::Spilled(BufReader::with_capacity(1 << 20, file))),
        );
        let mut heads = BinaryHeap::new();
        if runs.len() > 1 {
            for (at, run) in runs.iter_mut().enumerate() {
                if let Some(row) = run.next().map_err(failed)? {
                    heads.push(Reverse((row, at)));
                }
            }
        }
        Ok(Merged { runs, heads })
    }
}

/// The runs of one member, merged while they are read.
pub(super) struct Merged {
    runs: Vec<Run>,
    /// The first unread row of each run; unused when nothing was spilled.
    heads: BinaryHeap<Reverse<(Vec<u8>, usize)>>,
}

impl Merged {
    pub(super) fn next(&mut self) -> Result<Option<Vec<u8>>> {
        if let [only] = self.runs.as_mut_slice() {
            return only.next().map_err(failed);
        }
        let Some(Reverse((row, at))) = self.heads.pop() else {
            return Ok(None);
        };
        if let Some(next) = self.runs[at].next().map_err(failed)? {
            self.heads.push(Reverse((next, at)));
        }
        Ok(Some(row))
    }
}

enum Run {
    Held(std::vec::IntoIter<Vec<u8>>),
    Spilled(BufReader<File>),
}

impl Run {
    fn next(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        let file = match self {
            Self::Held(rows) => return Ok(rows.next()),
            Self::Spilled(file) => file,
        };
        let mut length = [0; 8];
        // A clean end is only possible between two rows.
        match file.read(&mut length[..1])? {
            0 => return Ok(None),
            _ => file.read_exact(&mut length[1..])?,
        }
        let length = usize::try_from(u64::from_le_bytes(length)).map_err(std::io::Error::other)?;
        let mut row = vec![0; length];
        file.read_exact(&mut row)?;
        Ok(Some(row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_budget_gives_the_same_order_and_keeps_duplicates_and_empty_rows() {
        let rows: Vec<Vec<u8>> = (0..500u32)
            .map(|i| match i % 50 {
                0 => Vec::new(),
                _ => format!("row {}", i.wrapping_mul(2_654_435_761) % 97).into_bytes(),
            })
            .collect();
        let mut expected = rows.clone();
        expected.sort();
        let dir = tempfile::tempdir().unwrap();
        for (budget, spills) in [(usize::MAX, 0..=0), (6_000, 2..=20), (0, 500..=500)] {
            let mut sorted = SortedRows::with_budget(dir.path().into(), budget);
            for row in &rows {
                sorted.push(row.clone()).unwrap();
            }
            assert!(spills.contains(&sorted.runs.len()), "{}", sorted.runs.len());
            let mut seen = Vec::new();
            sorted.each(|row| seen.push(row.to_vec())).unwrap();
            assert_eq!(seen, expected, "budget {budget}");
        }
        // The runs have no name, so an interrupted process leaves nothing.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
