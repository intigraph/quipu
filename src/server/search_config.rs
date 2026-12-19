//! Search configuration applied at server startup.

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
    if keyword && (fresh || config.keyword_explicit) {
        store.initialize_lexical_index().unwrap_or_else(|e| {
            eprintln!("error initializing keyword index: {e}");
            std::process::exit(1);
        });
        eprintln!("keyword index activated; historical backfill is explicit and bounded");
    }
    if config.compact_vectors {
        match store.ensure_compact_vectors() {
            Ok(rows) => eprintln!("compact vector mirror active ({rows} current rows)"),
            Err(e) => {
                eprintln!("error installing compact vector mirror: {e}");
                std::process::exit(1);
            }
        }
    }
}
