//! Copy and verify the declared members at their pinned home cut.
use super::*;
use std::collections::HashMap;

/// SQLite's extended result code for a PRIMARY KEY violation.
const PRIMARY_KEY_CONFLICT: std::ffi::c_int = 1555;
/// Page cache for the bulk copy, in KiB (negative = size, not pages).
const FILL_CACHE_KIB: i64 = -262_144;

/// One bulk copy into the fresh file, inside the caller's transaction.
///
/// The secondary `facts` indexes are dropped for the copy and rebuilt from
/// their own recorded definitions before the transaction commits; building an
/// index once over sorted input is far cheaper than maintaining nine of them
/// row by row. A partial current index that duplicates a full one on an
/// all-active file is not rebuilt (`mini_quipu_trim.rs`). Term
/// ids are memoized, so each distinct IRI is interned once.
///
/// The log key `(e, a, v, tx)` omits the graph, so one materializing tx cannot
/// carry the same claim twice: the same triple in two members (an item still
/// visible in both a project graph and its archive), or twice in one member
/// with different valid times. Such a row goes to the next materializing tx,
/// created only when a conflict needs it; the common case stays one tx.
struct Copier<'a> {
    dest: &'a Store,
    created_at: &'a str,
    source: String,
    txs: Vec<i64>,
    terms: HashMap<String, i64>,
    indexes: Vec<String>,
    cache_size: i64,
}

impl<'a> Copier<'a> {
    fn begin(dest: &'a Store, entry: &'a MiniForkEntry) -> Result<Self> {
        let cache_size = dest.conn.query_row("PRAGMA cache_size", [], |r| r.get(0))?;
        dest.conn
            .execute_batch(&format!("PRAGMA cache_size = {FILL_CACHE_KIB}"))?;
        let mut stmt = dest.conn.prepare(
            "SELECT name, sql FROM sqlite_master \
             WHERE type = 'index' AND tbl_name = 'facts' AND sql IS NOT NULL",
        )?;
        let found = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut indexes = Vec::with_capacity(found.len());
        for (name, sql) in found {
            dest.conn
                .execute_batch(&format!("DROP INDEX \"{}\"", name.replace('"', "\"\"")))?;
            if !super::trim::DUPLICATE_ON_ACTIVE.contains(&name.as_str()) {
                indexes.push(sql);
            }
        }
        let mut copier = Self {
            dest,
            created_at: &entry.created_at,
            source: format!("mini-quipu:{}", entry.name),
            txs: Vec::new(),
            terms: HashMap::new(),
            indexes,
            cache_size,
        };
        copier.next_tx()?;
        Ok(copier)
    }

    fn next_tx(&mut self) -> Result<i64> {
        self.dest.conn.execute(
            "INSERT INTO transactions (timestamp, actor, source) VALUES (?1, NULL, ?2)",
            rusqlite::params![self.created_at, self.source],
        )?;
        let tx = self.dest.conn.last_insert_rowid();
        crate::transaction_auth::record(&self.dest.conn, tx)?;
        self.txs.push(tx);
        Ok(tx)
    }

    fn intern(&mut self, iri: &str) -> Result<i64> {
        if let Some(id) = self.terms.get(iri) {
            return Ok(*id);
        }
        let id = self.dest.intern(iri)?;
        self.terms.insert(iri.to_owned(), id);
        Ok(id)
    }

    fn copy(&mut self, journal: &crate::client_changeset::BaseJournal, iri: &str) -> Result<()> {
        let g = graph_id(self.dest, iri)?;
        for row in journal.rows() {
            let quad = Statement::new(&row.triple, None).to_quad()?;
            let oxrdf::NamedOrBlankNode::NamedNode(subject) = &quad.subject else {
                return Err(invalid(crate::mini_quipu_refusal::InputCause::BlankSubject));
            };
            let e = self.intern(subject.as_str())?;
            let a = self.intern(quad.predicate.as_str())?;
            let value = match &quad.object {
                oxrdf::Term::NamedNode(node) => {
                    crate::types::Value::Ref(self.intern(node.as_str())?)
                }
                object => crate::rdf::term_to_value(self.dest, object)?,
            };
            self.insert(
                e,
                a,
                &value.to_bytes(),
                g,
                &row.valid_from,
                row.valid_to.as_deref(),
            )?;
        }
        Ok(())
    }

    fn insert(
        &mut self,
        e: i64,
        a: i64,
        v: &[u8],
        g: i64,
        valid_from: &str,
        valid_to: Option<&str>,
    ) -> Result<()> {
        let mut slot = 0;
        loop {
            let tx = match self.txs.get(slot) {
                Some(tx) => *tx,
                None => self.next_tx()?,
            };
            let inserted = self
                .dest
                .conn
                .prepare_cached(
                    "INSERT INTO facts (e, a, v, g, tx, valid_from, valid_to, op) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
                )?
                .execute(rusqlite::params![e, a, v, g, tx, valid_from, valid_to]);
            match inserted {
                Ok(_) => return Ok(()),
                Err(rusqlite::Error::SqliteFailure(failure, _))
                    if failure.extended_code == PRIMARY_KEY_CONFLICT =>
                {
                    slot += 1;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Rebuild the dropped indexes and restore the connection's page cache.
    fn finish(self) -> Result<()> {
        for sql in &self.indexes {
            self.dest.conn.execute_batch(sql)?;
        }
        self.dest
            .conn
            .execute_batch(&format!("PRAGMA cache_size = {}", self.cache_size))?;
        Ok(())
    }
}

/// Copy every declared member of `entry` from `home` at the recorded cut into
/// the fresh `dest`, pin the cut's shapes, install the X6 backstop and the
/// identity row, then prove the copied writable members hash to the entry's
/// base digest. Member journals come from `cache`: the ones `record` built at
/// this same cut, so the home rows are read once per materialization.
pub(super) fn fill(
    home: &Store,
    dest: &mut Store,
    entry: &MiniForkEntry,
    cache: &super::super::JournalCache,
) -> Result<()> {
    let cut = entry.base.local_tx;
    let budget = entry.base_row_budget;
    let as_of = crate::store::AsOf {
        tx: Some(cut),
        valid_at: None,
    };
    if let Some(shapes) = home.get_combined_shapes_as_of(&as_of)? {
        dest.load_shapes(PINNED_SHAPES, &shapes, &entry.created_at)?;
    }
    if super::super::base::shapes_hash(dest, dest.latest_tx_id()?)? != entry.shapes_hash {
        return Err(classified(
            crate::mini_quipu_refusal::Refusal::ShapePinDrift,
            "pinned shapes differ from the recorded shapes revision",
        ));
    }
    let tx = dest.conn.unchecked_transaction()?;
    let mut copier = Copier::begin(dest, entry)?;
    for iri in &entry.writable {
        copier.copy(&*cache.journal(home, cut, iri, budget)?, iri)?;
    }
    dest.conn.execute_batch(IDENTITY)?;
    // Reference members are read-through: the mini records each one (its
    // graph id here, its IRI and owner in the identity entry) and copies none
    // of its rows. A read of one routes home or refuses `read-through-at-home`
    // (`mini_quipu_history.rs`); a write to one refuses X6.
    for reference in &entry.references {
        dest.conn.execute(
            "INSERT OR IGNORE INTO mini_quipu_references (g) VALUES (?1)",
            [graph_id(dest, &reference.iri)?],
        )?;
    }
    copier.finish()?;
    dest.conn.execute(
        "INSERT INTO mini_quipu_identity (id, store_id, entry, declaration_binding_version) \
         VALUES (1, ?1, ?2, 1)",
        rusqlite::params![
            entry.store_id,
            serde_json::to_string(entry).map_err(|e| Error::Serialization(e.to_string()))?
        ],
    )?;
    crate::mini_declaration_binding::initialize(&dest.conn)?;
    tx.commit()?;
    super::super::mark_mini_quipu(dest, &entry.base.store_id)?;
    let head = dest.latest_tx_id()?;
    let journals = entry
        .writable
        .iter()
        .map(|g| member_journal_with_budget(dest, head, g, budget))
        .collect::<Result<Vec<_>>>()?;
    if super::super::base_digest(&journals)? != entry.base_digest {
        return Err(classified(
            crate::mini_quipu_refusal::Refusal::DigestDrift,
            "copied members do not hash to the recorded base digest",
        ));
    }
    Ok(())
}
