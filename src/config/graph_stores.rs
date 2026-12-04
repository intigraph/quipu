//! Explicit writable graph stores composed read-only at their home.
use std::path::PathBuf;

use serde::Deserialize;

use crate::{Error, Result, Store, store::attach::Attachment};

/// One named graph owned by a separate writable database.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphStoreConfig {
    /// Absolute IRI of the graph supplied by this store.
    pub graph: String,
    /// Database path, relative to the process working directory.
    pub path: PathBuf,
    /// Unique SQLite attachment alias.
    pub alias: String,
}

pub(super) fn resolve(declared: &[GraphStoreConfig], mounts: &mut Vec<Attachment>) -> Result<()> {
    let mut graphs = std::collections::HashSet::new();
    for entry in declared {
        oxrdf::NamedNode::new(&entry.graph)
            .map_err(|e| Error::InvalidValue(format!("invalid graph store IRI: {e}")))?;
        if entry.graph == crate::schema::ROOT_GRAPH_IRI
            || entry.graph == crate::namespace::META_GRAPH_IRI
            || !graphs.insert(&entry.graph)
        {
            return Err(Error::InvalidValue(
                "graph stores require unique named graph IRIs".into(),
            ));
        }
        crate::store::attach::validate_alias(&entry.alias)?;
        if mounts.iter().any(|a| a.alias == entry.alias) {
            return Err(Error::InvalidValue(format!(
                "duplicate graph store alias {}",
                entry.alias
            )));
        }
        // Never initialize, migrate, backfill, or create a missing source file.
        let source = Store::open_read_only(&entry.path.to_string_lossy())?;
        source.set_busy_timeout(std::time::Duration::from_millis(750))?;
        let ids = source.all_named_graph_ids()?;
        if ids.len() != 1 || source.graph_display_name(ids[0]) != entry.graph {
            return Err(Error::InvalidValue(format!(
                "graph store {} must supply exactly the named graph {}",
                entry.alias, entry.graph
            )));
        }
        mounts.push(Attachment::read_only(
            &entry.alias,
            &entry.path.to_string_lossy(),
        ));
    }
    Ok(())
}
