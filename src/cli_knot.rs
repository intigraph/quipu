//! File-based RDF knot command.

use oxrdfio::RdfFormat;

use crate::cli::{flag_value, resolve_timestamp};

pub fn cmd_knot(args: &[String], db_path: &str) {
    let file_path = match args.get(2) {
        Some(p) if !p.starts_with("--") => p.as_str(),
        _ => {
            eprintln!(
                "usage: quipu knot <file.ttl> [--graph <iri>] [--shapes <shapes.ttl>] [--timestamp <ISO-8601>] [--db <path>]"
            );
            std::process::exit(1);
        }
    };

    let shapes_path = flag_value(args, "--shapes");

    let mut store = crate::cli_open::open_store(db_path);

    let data = match std::fs::read_to_string(file_path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error reading {file_path}: {e}");
            std::process::exit(1);
        }
    };

    let mut write_shapes = None;
    if let Some(sp) = shapes_path {
        let shapes = match std::fs::read_to_string(sp) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error reading shapes {sp}: {e}");
                std::process::exit(1);
            }
        };
        write_shapes = Some(shapes.clone());
        match quipu::validate_shapes(&shapes, &data) {
            Ok(feedback) => {
                if !feedback.conforms {
                    eprintln!(
                        "SHACL validation failed: {} violation(s)",
                        feedback.violations
                    );
                    for issue in &feedback.results {
                        eprintln!(
                            "  {} on {}: {}",
                            issue.severity,
                            issue.focus_node,
                            issue.message.as_deref().unwrap_or("constraint violated")
                        );
                    }
                    std::process::exit(1);
                }
            }
            Err(e) => {
                eprintln!("validation error: {e}");
                std::process::exit(1);
            }
        }
    }

    let format = match std::path::Path::new(file_path)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
    {
        Some("nt" | "ntriples") => RdfFormat::NTriples,
        Some("rdf" | "xml") => RdfFormat::RdfXml,
        _ => RdfFormat::Turtle,
    };

    let now = resolve_timestamp(args);
    let graph = match flag_value(args, "--graph") {
        Some(iri) => match store.graph_create(iri) {
            Ok(graph) => graph,
            Err(e) => {
                eprintln!("error registering graph: {e}");
                std::process::exit(1);
            }
        },
        None => 0,
    };
    let base_iri = file_base_iri(std::path::Path::new(file_path));
    let result = store.with_write_shapes(write_shapes.as_deref(), |store| {
        quipu::rdf::ingest_rdf_bitemporal_with_scope(
            store,
            data.as_bytes(),
            format,
            base_iri.as_deref(),
            &now,
            &now,
            None,
            Some(file_path),
            graph,
            flag_value(args, "--blank-node-scope"),
        )
    });
    match result {
        Ok((tx_id, count)) => {
            if write_shapes.is_some() {
                println!("SHACL validation passed");
            }
            println!("knotted {count} facts from {file_path} (tx {tx_id})");
        }
        Err(e) => {
            eprintln!("error ingesting: {e}");
            std::process::exit(1);
        }
    }
}

fn file_base_iri(path: &std::path::Path) -> Option<String> {
    std::fs::canonicalize(path)
        .ok()
        .and_then(|path| url::Url::from_file_path(path).ok())
        .map(String::from)
}

#[cfg(test)]
mod tests {
    #[test]
    fn canonical_file_url_is_a_valid_rdf_base_even_with_spaces_and_fragments() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("relative # input.ttl");
        std::fs::write(&path, "<child> <urn:test:value> 1 .").unwrap();
        let url = super::file_base_iri(&path).unwrap();
        assert!(url.as_str().contains("%20%23%20"), "{url}");
        let parser = oxrdfio::RdfParser::from_format(oxrdfio::RdfFormat::Turtle)
            .with_base_iri(&url)
            .unwrap();
        let quads = parser
            .for_slice(b"<child> <urn:test:value> 1 .")
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(quads.len(), 1);
    }
}
