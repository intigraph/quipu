//! Copy and verify the declared members at their pinned home cut.
use super::*;

fn copy_member(
    home: &Store,
    dest: &Store,
    cut: i64,
    iri: &str,
    tx: i64,
    budget: usize,
) -> Result<usize> {
    let journal = member_journal_with_budget(home, cut, iri, budget)?;
    let g = graph_id(dest, iri)?;
    for row in journal.rows() {
        let quad = Statement::new(&row.triple, None).to_quad()?;
        let oxrdf::NamedOrBlankNode::NamedNode(subject) = &quad.subject else {
            return Err(invalid(crate::mini_quipu_refusal::InputCause::BlankSubject));
        };
        let value = crate::rdf::term_to_value(dest, &quad.object)?;
        dest.conn.execute(
            "INSERT INTO facts (e, a, v, g, tx, valid_from, valid_to, op) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
            rusqlite::params![
                dest.intern(subject.as_str())?,
                dest.intern(quad.predicate.as_str())?,
                value.to_bytes(),
                g,
                tx,
                row.valid_from,
                row.valid_to
            ],
        )?;
    }
    Ok(journal.rows().len())
}

/// Copy every declared member of `entry` from `home` at the recorded cut into
/// the fresh `dest`, pin the cut's shapes, install the X6 backstop and the
/// identity row, then prove the copied writable members hash to the entry's
/// base digest.
pub(super) fn fill(home: &Store, dest: &mut Store, entry: &MiniForkEntry) -> Result<()> {
    let cut = entry.base.local_tx;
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
    dest.conn.execute(
        "INSERT INTO transactions (timestamp, actor, source) VALUES (?1, NULL, ?2)",
        rusqlite::params![entry.created_at, format!("mini-quipu:{}", entry.name)],
    )?;
    let mat_tx = dest.conn.last_insert_rowid();
    crate::transaction_auth::record(&dest.conn, mat_tx)?;
    for iri in &entry.writable {
        copy_member(home, dest, cut, iri, mat_tx, entry.base_row_budget)?;
    }
    dest.conn.execute_batch(IDENTITY)?;
    for reference in &entry.references {
        copy_member(
            home,
            dest,
            cut,
            &reference.iri,
            mat_tx,
            entry.base_row_budget,
        )?;
        dest.conn.execute(
            "INSERT OR IGNORE INTO mini_quipu_references (g) VALUES (?1)",
            [graph_id(dest, &reference.iri)?],
        )?;
    }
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
        .map(|g| member_journal_with_budget(dest, head, g, entry.base_row_budget))
        .collect::<Result<Vec<_>>>()?;
    if super::super::base_digest(&journals)? != entry.base_digest {
        return Err(classified(
            crate::mini_quipu_refusal::Refusal::DigestDrift,
            "copied members do not hash to the recorded base digest",
        ));
    }
    Ok(())
}
