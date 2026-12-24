//! Search configuration applied at server startup.
use quipu::metrics::search_index::StartupIndex;

pub(crate) fn apply_server_search(store: &mut quipu::Store, config: &quipu::QuipuConfig) {
    if config.server.replica.is_some() {
        crate::replica::apply_search(store, &config.search).unwrap_or_else(|e| {
            eprintln!("error configuring replica search: {e}");
            std::process::exit(1);
        });
    } else {
        apply_search(store, &config.search);
        if config.server.relay.is_some() {
            // Shard readers cannot share the snapshot proving relay coverage.
            store.search_config_mut().parallel = false;
        }
    }
}

pub(crate) fn apply_search(store: &mut quipu::Store, config: &quipu::SearchConfig) {
    store.search_config_mut().clone_from(config);
    let fresh = store.created_fact_schema();
    let initialized = store
        .lexical_progress()
        .unwrap_or_else(|e| {
            eprintln!("error reading keyword index state: {e}");
            std::process::exit(1);
        })
        .is_some();
    let keyword = config.keyword_for_store(fresh, initialized);
    store.search_config_mut().keyword = keyword;
    // The setting itself stays on, so that a search reports a missing index
    // instead of one that the configuration turned off.
    if keyword
        && (fresh || config.keyword_explicit)
        && !missing_on_enrolled(store, StartupIndex::Keyword)
    {
        store.initialize_lexical_index().unwrap_or_else(|e| {
            eprintln!("error initializing keyword index: {e}");
            std::process::exit(1);
        });
        eprintln!("keyword index activated; historical backfill is explicit and bounded");
    }
    if config.compact_vectors && !missing_on_enrolled(store, StartupIndex::CompactVectors) {
        match store.ensure_compact_vectors() {
            Ok(rows) => eprintln!("compact vector mirror active ({rows} current rows)"),
            Err(e) => {
                eprintln!("error installing compact vector mirror: {e}");
                std::process::exit(1);
            }
        }
    }
}

/// An enrolled file refuses every schema change, so an index that it lacks
/// cannot be installed here. That must not stop the service: every search has
/// a path without the index. Says so once, and in a metric.
fn missing_on_enrolled(store: &quipu::Store, index: StartupIndex) -> bool {
    let missing = store.is_enrolled().and_then(|enrolled| {
        Ok(enrolled
            && !match index {
                StartupIndex::CompactVectors => store.compact_vectors_installed()?,
                StartupIndex::Keyword => store.lexical_index_installed()?,
            })
    });
    let missing = missing.unwrap_or_else(|e| {
        eprintln!(
            "error reading the state of search index {}: {e}",
            index.key()
        );
        std::process::exit(1);
    });
    if missing {
        let without = match index {
            StartupIndex::CompactVectors => "semantic search reads the larger `vectors` table",
            StartupIndex::Keyword => "keyword search refuses for this file",
        };
        eprintln!(
            "warning: [quipu.search] {} = true, but the enrolled file {} does not have this \
             index and refuses to create it; serving without it: {without}",
            index.key(),
            store.file_path().unwrap_or("(no path)"),
        );
        quipu::metrics::metrics().observe_missing_search_index(index);
    }
    missing
}
