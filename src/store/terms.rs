//! Term dictionary — the `id <-> IRI` interning layer and its memo.
//!
//! Split out of `store/mod.rs` (quipu-yzf): interning, resolution, alias
//! canonicalisation and the [`TermCache`] are one responsibility, and they are
//! the layer every read path goes through to turn a term id back into
//! something an agent can read.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};

use super::Store;
use super::{Connection, intern_in_space, local_term_space};
use crate::error::{Error, Result};

/// Memoized `id <-> IRI` dictionary, populated on demand by [`Store::resolve`]
/// and [`Store::lookup`].
///
/// # Why a cache here needs no invalidation
///
/// `terms` is **append-only for an open store**. The only writes are the two
/// `INSERT OR IGNORE` statements in [`Store::intern`] and
/// [`Store::intern_with_id`] — no `UPDATE`, no `DELETE`, no `REPLACE`. The one
/// operation that rewrites `terms.id` is `respace_file`, and it `VACUUM INTO`s
/// a **copy** and rewrites the destination; the source database is never
/// touched (`src/store/respace.rs`). So a mapping this cache has already
/// observed stays valid after commit. An outer savepoint that rolls back term
/// creation must call `clear_persistent`: cached provisional IDs otherwise
/// outlive their database rows.
///
/// That is the whole safety argument, and it is why this is a memo rather than
/// a coherence problem. If a future change makes `terms` mutable in place, this
/// cache becomes incorrect and must gain invalidation — hence the assertion
/// test `terms_table_is_append_only`.
///
/// # Only positive results are cached
///
/// A miss is NOT cached. [`Store::lookup`] returns `Option`, and an IRI that is
/// absent now can be interned by the very next write — caching the absence
/// would make `intern` invisible to a reader that had already asked.
///
/// # Bounded (quipu-h03)
///
/// Growth is capped at [`DEFAULT_TERM_CACHE_LIMIT`] entries, adjustable with
/// [`Store::set_term_cache_limit`]. At the cap the cache stops **admitting new
/// entries**; it does not evict.
///
/// Not evicting is the deliberate choice. Every policy here is *correct* — a
/// miss falls through to SQL — so the only question is behaviour under
/// pressure, and eviction under a scan that touches every term degenerates into
/// thrash: constant work, no hits. Refusing admission keeps whatever warmed
/// first, which for every read path here is the hot set, and it is O(1) with no
/// bookkeeping. The cost is that the cache cannot adapt if the working set
/// genuinely moves; raise the cap or call
/// [`Store::warm_term_cache`] if that ever matters.
#[derive(Debug)]
pub(crate) struct TermCache {
    id_to_iri: HashMap<i64, String>,
    iri_to_id: HashMap<String, i64>,
    transient_id_to_iri: HashMap<i64, String>,
    transient_iri_to_id: HashMap<String, i64>,
    next_transient_id: i64,
    /// Maximum entries admitted. `0` disables caching entirely.
    limit: usize,
}

/// Default ceiling on memoized terms.
///
/// At the ~350 bytes/term measured in `docs/design/in-memory-read-model.md`,
/// 500k terms is roughly 175 MB — comfortably above the ~30k terms a
/// 10k-episode store holds, and a bound rather than the unlimited growth the
/// first cut shipped with.
pub const DEFAULT_TERM_CACHE_LIMIT: usize = 500_000;

impl Default for TermCache {
    fn default() -> Self {
        Self {
            id_to_iri: HashMap::new(),
            iri_to_id: HashMap::new(),
            transient_id_to_iri: HashMap::new(),
            transient_iri_to_id: HashMap::new(),
            next_transient_id: -1,
            limit: DEFAULT_TERM_CACHE_LIMIT,
        }
    }
}

impl TermCache {
    /// Discard persistent mappings after an outer transaction rollback.
    /// The admission limit and transient query terms are unaffected.
    pub(crate) fn clear_persistent(&mut self) {
        self.id_to_iri.clear();
        self.iri_to_id.clear();
    }

    /// Record a mapping in both directions, unless the cache is at its cap.
    fn insert(&mut self, id: i64, iri: &str) {
        // Re-recording an id already held is not growth, so let it through —
        // otherwise a full cache could never refresh an entry it already owns.
        if self.id_to_iri.len() >= self.limit && !self.id_to_iri.contains_key(&id) {
            return;
        }
        self.id_to_iri.insert(id, iri.to_string());
        self.iri_to_id.insert(iri.to_string(), id);
    }

    /// Record only `id -> IRI`: an attached layer's term. `lookup` is local-only,
    /// so a layer id must never become what it returns for that IRI (aegis-gwu).
    fn insert_resolve_only(&mut self, id: i64, iri: &str) {
        if self.id_to_iri.len() >= self.limit && !self.id_to_iri.contains_key(&id) {
            return;
        }
        self.id_to_iri.insert(id, iri.to_string());
    }

    /// Number of distinct terms memoized. Test and telemetry surface.
    pub(crate) fn len(&self) -> usize {
        self.id_to_iri.len()
    }

    /// Change the admission cap, discarding everything if caching is disabled.
    fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
        if limit == 0 {
            self.id_to_iri.clear();
            self.iri_to_id.clear();
        }
    }
}

impl Store {
    /// Cap the memoized term dictionary at `limit` entries; `0` disables
    /// caching entirely and drops what is already held.
    ///
    /// Every setting is correct — a cache miss reads SQL — so this trades
    /// memory for round-trips and nothing else. See [`TermCache`] for why the
    /// cap refuses admission rather than evicting.
    pub fn set_term_cache_limit(&self, limit: usize) {
        self.term_cache.borrow_mut().set_limit(limit);
    }

    /// Terms currently memoized.
    #[must_use]
    pub fn term_cache_len(&self) -> usize {
        self.term_cache.borrow().len()
    }

    pub fn intern(&self, iri: &str) -> Result<i64> {
        // Often a write's first statement: a replica names why it refuses.
        intern_in_space(&self.conn, iri)
            .map_err(|error| self.refuse_backup_replica_write().err().unwrap_or(error))
    }

    /// The space this database allocates term ids from (quipu #74).
    ///
    /// Exactly one row carries `local = 1` (enforced by a partial unique index).
    /// A store with no such row predates the registry and is space 0 by
    /// definition — see `migrate_term_spaces`.
    ///
    /// # Errors
    /// Store errors reading the registry.
    pub fn local_term_space(&self) -> Result<i64> {
        local_term_space(&self.conn)
    }

    /// Seed the term-space registry (quipu #74).
    ///
    /// Idempotent and respace-safe: seeds `(0, 'main', 1)` only when the store
    /// has no local row at all. A store respaced into space 7 already has one,
    /// and re-seeding space 0 here would leave two rows claiming to be local —
    /// which is why this is not an `INSERT OR IGNORE` in `schema::INIT_SQL`.
    ///
    /// **A legacy store is space 0 by definition, so this is a one-row insert
    /// and never a rewrite.** Its ids are `1..n`, exactly the range space 0
    /// owns; that is the property the whole migration story rests on.
    pub(crate) fn migrate_term_spaces(conn: &Connection) -> Result<()> {
        let has_local: bool = conn
            .prepare("SELECT 1 FROM term_spaces WHERE local = 1")?
            .exists([])?;
        if !has_local {
            conn.execute(
                "INSERT INTO term_spaces (space, db, local) VALUES (0, 'main', 1)",
                [],
            )?;
        }
        Ok(())
    }

    /// Resolve a term id back to its IRI.
    ///
    /// With attachments mounted this also reads their `terms` tables — see
    /// [`Self::resolve_sql`] for why that is unambiguous, and why the
    /// *opposite* direction is deliberately not done here.
    /// Memoized via [`TermCache`]: the SPARQL binding path calls this once per
    /// result row per pattern, so the same few thousand terms were being
    /// re-fetched millions of times.
    pub fn resolve(&self, id: i64) -> Result<String> {
        // Scoped borrow: the SQL fetch below must not run while the cache is
        // borrowed, or a re-entrant resolve would panic.
        if let Some(iri) = self.term_cache.borrow().id_to_iri.get(&id) {
            return Ok(iri.clone());
        }
        if let Some(iri) = self.term_cache.borrow().transient_id_to_iri.get(&id) {
            return Ok(iri.clone());
        }
        let iri: String = self
            .conn
            .prepare_cached(&self.resolve_sql)
            .and_then(|mut stmt| stmt.query_row(params![id], |row| row.get(0)))
            .map_err(|_| Error::UnknownTerm(id))?;
        // `iri_to_id` stays local-only, as in `warm_term_cache`. Resolving an
        // attached layer's id (a GRAPH ?g query ranges the layer's graphs) used to
        // record IRI -> layer id, so a later `lookup` returned the layer id and
        // `lookup_all` dropped the local copy of the same graph (aegis-gwu).
        let local = self.attachments.is_empty()
            || self
                .conn
                .query_row(
                    "SELECT 1 FROM main.terms WHERE id = ?1",
                    params![id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
        let mut cache = self.term_cache.borrow_mut();
        if local {
            cache.insert(id, &iri);
        } else {
            cache.insert_resolve_only(id, &iri);
        }
        Ok(iri)
    }

    /// Load the whole `id <-> IRI` dictionary in ONE statement instead of one
    /// per term, returning how many entries the cache holds afterwards.
    ///
    /// Callers that are about to resolve a large fraction of the store's terms
    /// (a full projection, a read-model build, a pack export) should warm the
    /// cache first: one sweep beats N round-trips as soon as N approaches the
    /// term count.
    ///
    /// Attachment branches are read too, and `INSERT`ed after main, so main
    /// wins a collision — matching [`attach::build_resolve_sql`], whose
    /// `UNION ALL … LIMIT 1` puts main first. `iri_to_id` is deliberately
    /// **main-only**, because [`Self::lookup`] is main-only; the one-IRI-to-many-ids
    /// direction belongs to [`Self::lookup_all`].
    ///
    /// # Errors
    /// [`Error::Sqlite`] if the sweep fails.
    pub fn warm_term_cache(&self) -> Result<usize> {
        let mut cache = self.term_cache.borrow_mut();
        let mut stmt = self.conn.prepare("SELECT id, iri FROM main.terms")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            cache.insert(row.get(0)?, &row.get::<_, String>(1)?);
        }
        // Attached terms resolve id -> IRI but must not claim the IRI -> id
        // direction, which `lookup` keeps local.
        for a in &self.attachments {
            let sql = format!("SELECT id, iri FROM {}.terms", a.alias);
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                cache
                    .id_to_iri
                    .entry(id)
                    .or_insert_with(|| row.get::<_, String>(1).unwrap_or_default());
            }
        }
        Ok(cache.len())
    }

    /// Every id this IRI denotes across the composition — the local id and
    /// each attached layer's id for the same IRI (quipu #76).
    ///
    /// The canonical (local) id comes FIRST when there is one, so a caller
    /// taking `.first()` gets the id the local store can resolve, label and
    /// write against.
    ///
    /// For a store with no attachments this returns exactly what
    /// [`Self::lookup`] returns, as zero or one element — and the predicate
    /// built from it is byte-identical to the pre-#76 SQL.
    ///
    /// # Errors
    /// [`Error::Sqlite`] if the lookup fails.
    pub fn lookup_all(&self, iri: &str) -> Result<Vec<i64>> {
        let local = self.lookup(iri)?;
        if self.attachments.is_empty() {
            return Ok(local.into_iter().collect());
        }
        let mut ids: Vec<i64> = local.into_iter().collect();
        for a in &self.attachments {
            let mut stmt = self
                .conn
                .prepare(&format!("SELECT id FROM {}.terms WHERE iri = ?1", a.alias))?;
            let mut rows = stmt.query(params![iri])?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        Ok(ids)
    }

    /// Map an id to the one the LOCAL store uses for the same IRI.
    ///
    /// An id with no alias row — every id on an unattached store, and every
    /// local id — is returned unchanged unless the current dictionaries now
    /// contain a shared IRI added after open. Startup aliases are a fast path;
    /// a miss is checked against the query's current dictionary snapshot. An
    /// IRI that only layers hold maps to the first of them.
    ///
    /// This is the *"sharp edge"* of `multi-db-composition.md` §1.2. SQL
    /// `DISTINCT` runs over raw ids, so an entity present in both files
    /// survives it as two rows that are semantically one. Canonicalising in
    /// Rust **after** the SQL DISTINCT is what collapses them, and it costs
    /// the size of the result set rather than the size of the store.
    ///
    /// # Errors
    /// [`Error::Sqlite`] if the lookup fails.
    pub fn canonical_id(&self, id: i64) -> Result<i64> {
        if self.attachments.is_empty() {
            return Ok(id);
        }
        if let Some(canonical) = self
            .conn
            // Cache the compiled statement, never the row or a negative lookup.
            // Composed label scans perform this lookup for every current label.
            .prepare_cached("SELECT canonical_id FROM term_alias WHERE alias_id = ?1")?
            .query_row(params![id], |r| r.get(0))
            .optional()?
        {
            return Ok(canonical);
        }
        // The view already queried every dictionary in this pinned snapshot.
        if self.alias_view {
            return Ok(id);
        }
        Ok(self.current_canonical(id)?.unwrap_or(id))
    }

    /// The id a layer's `id` canonicalises to in the CURRENT dictionaries, or
    /// `None` when no attached layer holds it (every local id).
    ///
    /// The startup table cannot contain terms interned after this connection
    /// opened, nor an IRI that two layers share and main does not know. This
    /// answers both, choosing the id [`Self::lookup_all`] puts first: the local
    /// one, else that of the first layer holding the IRI. A bound term and the
    /// rows of a scan therefore agree on one id.
    ///
    /// Do not memoize this beyond one read snapshot: the local spelling may be
    /// interned by the very next commit.
    ///
    /// # Errors
    /// [`Error::Sqlite`] if a lookup fails.
    pub(crate) fn current_canonical(&self, id: i64) -> Result<Option<i64>> {
        for (n, attachment) in self.attachments.iter().enumerate() {
            // The remote primary key, then the local unique IRI index.
            let sql = format!(
                "SELECT r.iri, l.id FROM {}.terms r LEFT JOIN main.terms l ON l.iri = r.iri \
                 WHERE r.id = ?1",
                attachment.alias
            );
            let found: Option<(String, Option<i64>)> = self
                .conn
                .prepare_cached(&sql)?
                .query_row(params![id], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?;
            // Term spaces are disjoint, so the first layer holding the id owns it.
            let Some((iri, local)) = found else { continue };
            if local.is_some() {
                return Ok(local);
            }
            for earlier in &self.attachments[..n] {
                let sql = format!("SELECT id FROM {}.terms WHERE iri = ?1", earlier.alias);
                let first = self
                    .conn
                    .prepare_cached(&sql)?
                    .query_row(params![iri], |row| row.get(0))
                    .optional()?;
                if first.is_some() {
                    return Ok(first);
                }
            }
            return Ok(Some(id));
        }
        Ok(None)
    }

    /// Look up a term id by IRI, returning None if not interned.
    ///
    /// Memoized via [`TermCache`], but **only on a hit**: an absent IRI can be
    /// interned by the next write, so caching the `None` would hide it.
    pub fn lookup(&self, iri: &str) -> Result<Option<i64>> {
        if let Some(id) = self.term_cache.borrow().iri_to_id.get(iri) {
            return Ok(Some(*id));
        }
        let mut stmt = self.conn.prepare("SELECT id FROM terms WHERE iri = ?1")?;
        let mut rows = stmt.query(params![iri])?;
        let found = match rows.next()? {
            Some(row) => Some(row.get(0)?),
            None => None,
        };
        drop(rows);
        drop(stmt);
        if let Some(id) = found {
            self.term_cache.borrow_mut().insert(id, iri);
        }
        Ok(found)
    }

    /// Look up a persisted or already allocated query-local term without
    /// creating either. Snapshot planners use this to target transient terms.
    ///
    /// The order is the one bindings carry: the local id, else the id of the
    /// first attached layer that interns the IRI, else a transient one.
    pub(crate) fn query_term_id(&self, iri: &str) -> Result<Option<i64>> {
        if let Some(id) = self.lookup(iri)? {
            return Ok(Some(id));
        }
        // Not memoized: a later write may intern the IRI locally. A FILTER asks
        // once per row, so the compiled statement is cached.
        for a in &self.attachments {
            let sql = format!("SELECT id FROM {}.terms WHERE iri = ?1", a.alias);
            let id = self
                .conn
                .prepare_cached(&sql)?
                .query_row(params![iri], |row| row.get(0))
                .optional()?;
            if id.is_some() {
                return Ok(id);
            }
        }
        Ok(self
            .term_cache
            .borrow()
            .transient_iri_to_id
            .get(iri)
            .copied())
    }

    /// Represent an IRI in a read-only query result without mutating the term dictionary.
    ///
    /// Existing terms retain their persisted id so bindings join with stored data.
    /// That includes a term only an attached layer holds: a transient id for it
    /// would equal no binding, so `FILTER(?t = <iri>)` matched nothing and
    /// `!=` kept every row.
    /// Query-only terms receive a store-local negative id held solely in the result cache;
    /// it resolves for serialization but can never be mistaken for a persisted fact id.
    /// New transient terms obey the cache admission limit; existing terms still resolve.
    pub(crate) fn query_ref(&self, iri: &str) -> Result<i64> {
        if let Some(id) = self.query_term_id(iri)? {
            return Ok(id);
        }
        let mut cache = self.term_cache.borrow_mut();
        if cache.transient_id_to_iri.len() >= cache.limit {
            return Err(Error::Store(
                "transient query term cache limit reached".into(),
            ));
        }
        let id = cache.next_transient_id;
        cache.next_transient_id = cache
            .next_transient_id
            .checked_sub(1)
            .ok_or_else(|| Error::Store("transient query term id space exhausted".into()))?;
        cache.transient_id_to_iri.insert(id, iri.to_string());
        cache.transient_iri_to_id.insert(iri.to_string(), id);
        Ok(id)
    }
}
