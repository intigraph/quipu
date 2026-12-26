//! Bounded SQLite values; the caller's transaction seals pages and manifest together.
use super::*;
use std::io::{Read, Write};

const PAGE_BYTES: usize = 64 * 1024 * 1024;
pub(super) const TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const CHUNKS: &str = "graph_set_prepare_chunks";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    bytes: u64,
    sha256: String,
    pages: Vec<Page>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    bytes: usize,
    sha256: String,
}

struct JournalWriter<'a> {
    store: &'a Store,
    buffer: Vec<u8>,
    manifest: Manifest,
    hash: Sha256,
    page_bound: usize,
    total_bound: u64,
}

impl JournalWriter<'_> {
    fn seal(&mut self) -> std::io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        self.store
            .conn
            .execute(
                "INSERT INTO graph_set_prepare_chunks VALUES(?1,?2)",
                rusqlite::params![self.manifest.pages.len() as i64, &self.buffer],
            )
            .map_err(std::io::Error::other)?;
        self.manifest.pages.push(Page {
            bytes: self.buffer.len(),
            sha256: hex::encode(Sha256::digest(&self.buffer)),
        });
        self.buffer.clear();
        Ok(())
    }
}

impl Write for JournalWriter<'_> {
    fn write(&mut self, mut bytes: &[u8]) -> std::io::Result<usize> {
        let size = bytes.len();
        let measured = self.manifest.bytes.saturating_add(size as u64);
        if measured > self.total_bound {
            return Err(std::io::Error::other(format!(
                "journal measured at least {measured} bytes exceeds {} byte aggregate bound",
                self.total_bound
            )));
        }
        self.hash.update(bytes);
        self.manifest.bytes = measured;
        while !bytes.is_empty() {
            let take = bytes.len().min(self.page_bound - self.buffer.len());
            self.buffer.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.buffer.len() == self.page_bound {
                self.seal()?;
            }
        }
        Ok(size)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct JournalReader<'a> {
    store: &'a Store,
    manifest: &'a Manifest,
    next: usize,
    buffer: std::io::Cursor<Vec<u8>>,
    hash: Sha256,
    finished: bool,
}

impl Read for JournalReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            let n = self.buffer.read(out)?;
            if n != 0 {
                return Ok(n);
            }
            let Some(page) = self.manifest.pages.get(self.next) else {
                if !self.finished {
                    self.finished = true;
                    if hex::encode(self.hash.clone().finalize()) != self.manifest.sha256 {
                        return Err(std::io::Error::other("journal aggregate checksum mismatch"));
                    }
                }
                return Ok(0);
            };
            // Release the exhausted page before SQLite materializes its successor.
            self.buffer = std::io::Cursor::new(Vec::new());
            let bytes: Vec<u8> = self
                .store
                .conn
                .query_row(
                    "SELECT payload FROM graph_set_prepare_chunks WHERE id=?1",
                    [self.next as i64],
                    |r| r.get(0),
                )
                .map_err(std::io::Error::other)?;
            if bytes.len() != page.bytes || hex::encode(Sha256::digest(&bytes)) != page.sha256 {
                return Err(std::io::Error::other("journal page checksum mismatch"));
            }
            self.hash.update(&bytes);
            self.buffer = std::io::Cursor::new(bytes);
            self.next += 1;
        }
    }
}

impl Store {
    pub(super) fn write_prepare_chunks(&self, plan: &Plan) -> Result<()> {
        plan.journal_size(TOTAL_BYTES)?;
        self.write_prepare_chunks_bounded(plan, PAGE_BYTES, TOTAL_BYTES)
    }

    pub(super) fn write_prepare_chunks_bounded(
        &self,
        plan: &Plan,
        page: usize,
        total: u64,
    ) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS graph_set_prepare (
                id INTEGER PRIMARY KEY CHECK(id=1), document TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS graph_set_prepare_chunks (
                id INTEGER PRIMARY KEY, payload BLOB NOT NULL);
             DELETE FROM graph_set_prepare_chunks;",
        )?;
        let mut writer = JournalWriter {
            store: self,
            buffer: Vec::new(),
            manifest: Manifest {
                version: 2,
                bytes: 0,
                sha256: String::new(),
                pages: Vec::new(),
            },
            hash: Sha256::new(),
            page_bound: page,
            total_bound: total,
        };
        serde_json::to_writer(&mut writer, plan).map_err(refused)?;
        writer.seal().map_err(refused)?;
        writer.manifest.sha256 = hex::encode(writer.hash.finalize());
        let document = serde_json::to_string(&writer.manifest).map_err(refused)?;
        self.conn.execute(
            "INSERT INTO graph_set_prepare VALUES(1,?1)
             ON CONFLICT(id) DO UPDATE SET document=excluded.document",
            [document],
        )?;
        Ok(())
    }

    pub(super) fn decode_prepare(&self, document: &str) -> Result<Plan> {
        self.decode_prepare_with(document, std::marker::PhantomData)
    }

    /// Decode the document or its pages through `seed`, checksums included.
    pub(super) fn decode_prepare_with<T, S>(&self, document: &str, seed: S) -> Result<T>
    where
        S: for<'de> serde::de::DeserializeSeed<'de, Value = T>,
    {
        let chunked: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1)",
            [CHUNKS],
            |r| r.get(0),
        )?;
        if !chunked {
            let mut decoder = serde_json::Deserializer::from_str(document);
            let value = seed.deserialize(&mut decoder).map_err(refused)?;
            decoder.end().map_err(refused)?;
            return Ok(value);
        }
        let manifest: Manifest = serde_json::from_str(document).map_err(refused)?;
        let sum = manifest.pages.iter().try_fold(0u64, |n, p| {
            if p.bytes == 0 || p.bytes > PAGE_BYTES {
                return Err(refused("invalid journal page bound"));
            }
            n.checked_add(p.bytes as u64)
                .ok_or_else(|| refused("journal size overflow"))
        })?;
        if manifest.version != 2 || sum != manifest.bytes || sum == 0 || sum > TOTAL_BYTES {
            return Err(refused("invalid journal manifest size/version"));
        }
        // Check lengths before SQLite materializes any possibly corrupt BLOB.
        let mut stmt = self
            .conn
            .prepare("SELECT id, length(payload) FROM graph_set_prepare_chunks ORDER BY id")?;
        let sizes = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if sizes.len() != manifest.pages.len()
            || sizes
                .iter()
                .enumerate()
                .any(|(i, &(id, n))| id != i as i64 || n != manifest.pages[i].bytes as i64)
        {
            return Err(refused("missing, extra or oversized journal page"));
        }
        let reader = JournalReader {
            store: self,
            manifest: &manifest,
            next: 0,
            buffer: std::io::Cursor::new(Vec::new()),
            hash: Sha256::new(),
            finished: false,
        };
        // The decoder asks for one byte at a time; the checks stay in `reader`,
        // and `end` below still drives it to its aggregate checksum.
        let reader = std::io::BufReader::with_capacity(1024 * 1024, reader);
        let mut decoder = serde_json::Deserializer::from_reader(reader);
        let value = seed.deserialize(&mut decoder).map_err(refused)?;
        decoder.end().map_err(refused)?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_bound_stops_before_visiting_the_payload() {
        struct Payload;
        impl Serialize for Payload {
            fn serialize<S: serde::Serializer>(
                &self,
                s: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                use serde::ser::SerializeSeq;
                let mut seq = s.serialize_seq(None)?;
                for _ in 0..1_000_000 {
                    seq.serialize_element(
                        &"a repeated payload that must never be fully serialized",
                    )?;
                }
                seq.end()
            }
        }
        let store = Store::open_in_memory().unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TABLE graph_set_prepare_chunks(id INTEGER PRIMARY KEY, payload BLOB)",
            )
            .unwrap();
        let mut writer = JournalWriter {
            store: &store,
            buffer: Vec::new(),
            manifest: Manifest {
                version: 2,
                bytes: 0,
                sha256: String::new(),
                pages: Vec::new(),
            },
            hash: Sha256::new(),
            page_bound: 64,
            total_bound: 256,
        };
        let started = std::time::Instant::now();
        let error = serde_json::to_writer(&mut writer, &Payload).unwrap_err();
        assert!(error.to_string().contains("aggregate bound"));
        assert!(writer.manifest.bytes <= 256);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
}
