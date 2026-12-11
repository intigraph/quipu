//! Bounded JSON sizing before digest verification or journal writes.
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

fn fact_bytes(row: &Fact) -> u64 {
    b"{\"source\":,\"subject\":,\"predicate\":,\"object\":{\"Ok\":},\"valid_from\":}".len() as u64
        + row.source.as_deref().map_or(4, string_bytes)
        + string_bytes(&row.subject)
        + string_bytes(&row.predicate)
        + string_bytes(&row.valid_from)
        + match &row.object {
            Ok(iri) => string_bytes(iri),
            Err(value) => 1 + array_bytes(value),
        }
}

fn check(bytes: u64, cap: u64) -> Result<()> {
    if bytes > cap {
        Err(refused(format!(
            "journal measured at least {bytes} bytes exceeds {cap} byte aggregate bound"
        )))
    } else {
        Ok(())
    }
}

impl Plan {
    /// Exact JSON byte count, stopping at the first row crossing the cap.
    pub(super) fn journal_size(&self, cap: u64) -> Result<u64> {
        let mut bytes = b"{\"status\":,\"catalog\":,\"facts\":}".len() as u64
            + serde_json::to_vec(&self.status).map_err(refused)?.len() as u64
            + array_bytes(&self.catalog)
            + 2
            + self.facts.len().saturating_sub(1) as u64;
        check(bytes, cap)?;
        for rows in &self.facts {
            bytes += 2 + rows.len().saturating_sub(1) as u64;
            for row in rows {
                bytes += fact_bytes(row);
                check(bytes, cap)?;
            }
        }
        check(bytes, cap)?;
        Ok(bytes)
    }
}

impl Store {
    /// Stream the exact facts JSON size before ordered export or hashing.
    /// Only one row and a bounded reference-term cache are retained. The full
    /// plan preflight additionally accounts for the status and catalog.
    pub(super) fn prepare_source_size_floor(&self, graphs: &[&str], cap: u64) -> Result<u64> {
        let mut bytes = 2 + graphs.len().saturating_sub(1) as u64;
        let mut cache = std::collections::HashMap::<i64, String>::new();
        let mut cached_bytes = 0usize;
        for graph in graphs {
            bytes += 2;
            check(bytes, cap)?;
            let Some(g) = self.lookup(graph)? else {
                continue;
            };
            let mut stmt = self.conn.prepare(
                "SELECT e.iri, a.iri, f.v, f.valid_from, t.source
                 FROM facts f JOIN transactions t ON f.tx=t.id
                 LEFT JOIN terms e ON f.e=e.id LEFT JOIN terms a ON f.a=a.id
                 WHERE f.g=?1 AND f.op=1 AND f.valid_to IS NULL",
            )?;
            let mut rows = stmt.query([g])?;
            let mut first = true;
            while let Some(row) = rows.next()? {
                let encoded: Vec<u8> = row.get(2)?;
                let object = match crate::Value::from_bytes(&encoded)? {
                    crate::Value::Ref(id) => {
                        let iri = if let Some(iri) = cache.get(&id) {
                            iri.clone()
                        } else {
                            let iri = self.resolve(id)?;
                            if cache.len() >= 16_384
                                || cached_bytes.saturating_add(iri.len()) > 4 * 1024 * 1024
                            {
                                cache.clear();
                                cached_bytes = 0;
                            }
                            if iri.len() <= 4 * 1024 * 1024 {
                                cached_bytes += iri.len();
                                cache.insert(id, iri.clone());
                            }
                            iri
                        };
                        Ok(iri)
                    }
                    literal => Err(literal.to_bytes()),
                };
                let fact = Fact {
                    source: row.get(4)?,
                    subject: row.get(0)?,
                    predicate: row.get(1)?,
                    object,
                    valid_from: row.get(3)?,
                };
                bytes += fact_bytes(&fact) + u64::from(!first);
                first = false;
                check(bytes, cap)?;
            }
        }
        Ok(bytes)
    }
}
