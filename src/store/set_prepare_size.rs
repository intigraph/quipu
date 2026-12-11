//! Allocation-free JSON sizing before digest verification or journal writes.
use super::*;

fn string_bytes(s: &str) -> u64 {
    2 + s.len() as u64
        + s.bytes()
            .map(|b| match b {
                b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 1,
                0..=31 => 5,
                _ => 0,
            })
            .sum::<u64>()
}

fn array_bytes(bytes: &[u8]) -> u64 {
    2 + bytes.len().saturating_sub(1) as u64
        + bytes
            .iter()
            .map(|&b| {
                if b < 10 {
                    1
                } else if b < 100 {
                    2
                } else {
                    3
                }
            })
            .sum::<u64>()
}

impl Plan {
    /// Exact JSON byte count, stopping at the first row crossing the cap.
    pub(super) fn journal_size(&self, cap: u64) -> Result<u64> {
        let empty = Fact {
            source: None,
            subject: String::new(),
            predicate: String::new(),
            object: Ok(String::new()),
            valid_from: String::new(),
        };
        // Remove null source and four empty strings, retaining JSON punctuation.
        let overhead = serde_json::to_vec(&empty).map_err(refused)?.len() as u64 - 12;
        let mut bytes = b"{\"status\":,\"catalog\":,\"facts\":}".len() as u64
            + serde_json::to_vec(&self.status).map_err(refused)?.len() as u64
            + array_bytes(&self.catalog)
            + 2
            + self.facts.len().saturating_sub(1) as u64;
        let check = |n| {
            if n > cap {
                Err(refused(format!(
                    "journal measured at least {n} bytes exceeds {cap} byte aggregate bound"
                )))
            } else {
                Ok(())
            }
        };
        check(bytes)?;
        for rows in &self.facts {
            bytes += 2 + rows.len().saturating_sub(1) as u64;
            for row in rows {
                bytes += overhead
                    + row.source.as_deref().map_or(4, string_bytes)
                    + string_bytes(&row.subject)
                    + string_bytes(&row.predicate)
                    + string_bytes(&row.valid_from)
                    + match &row.object {
                        Ok(iri) => string_bytes(iri),
                        // The Err variant name has one additional byte.
                        Err(value) => 1 + array_bytes(value),
                    };
                check(bytes)?;
            }
        }
        check(bytes)?;
        Ok(bytes)
    }
}
