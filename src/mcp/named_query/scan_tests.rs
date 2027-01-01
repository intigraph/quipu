//! Every stored question in the files of a directory, asked with ordinary,
//! empty and awkward values: none may be refused, and one that cannot be read
//! is named and never counted as good.
//!
//! This repository is always scanned. For other checkouts, by hand:
//!
//! ```text
//! QUIPU_QUESTION_DIRS=/a/checkout:/another \
//!     cargo test --lib every_question_of_other_directories -- --ignored --nocapture
//! ```
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value as JsonValue, json};
use yaml_rust2::{Yaml, YamlLoader};

use super::intended_tests::unchecked;
use crate::store::queries::StoredQuery;

const READ: [&str; 6] = ["json", "jsonl", "yaml", "yml", "toml", "ttl"];
const SKIPPED_DIRS: [&str; 4] = [".git", "target", "node_modules", ".venv"];

#[derive(Default)]
struct Scan {
    /// File kind, then the questions read from it.
    questions: BTreeMap<String, Vec<(PathBuf, StoredQuery)>>,
    /// Files of a kind in [`READ`] with a question that could not be read, and
    /// questions that do not parse with ordinary values.
    unreadable: Vec<String>,
    /// Files of other kinds that seem to hold a question. NOT scanned.
    other: BTreeMap<String, Vec<PathBuf>>,
}

fn is_query(text: &str) -> bool {
    ["SELECT", "ASK", "CONSTRUCT", "DESCRIBE"]
        .iter()
        .any(|form| text.to_ascii_uppercase().contains(form))
}

fn yaml(value: &Yaml) -> JsonValue {
    match value {
        Yaml::String(s) | Yaml::Real(s) => json!(s),
        Yaml::Integer(n) => json!(n),
        Yaml::Boolean(b) => json!(b),
        Yaml::Array(list) => list.iter().map(yaml).collect(),
        Yaml::Hash(map) => map
            .iter()
            .filter_map(|(k, v)| Some((k.as_str()?.to_string(), yaml(v))))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        _ => JsonValue::Null,
    }
}

/// The documents of one file.
fn documents(kind: &str, text: &str) -> Result<Vec<JsonValue>, String> {
    match kind {
        "json" => Ok(vec![serde_json::from_str(text).map_err(|e| e.to_string())?]),
        "jsonl" => text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).map_err(|e| e.to_string()))
            .collect(),
        "toml" => {
            let value: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
            Ok(vec![
                serde_json::to_value(value).map_err(|e| e.to_string())?,
            ])
        }
        _ => Ok(YamlLoader::load_from_str(text)
            .map_err(|e| e.to_string())?
            .iter()
            .map(yaml)
            .collect()),
    }
}

/// Every object with a `template` that looks like a query, at any depth.
fn definitions(value: &JsonValue, path: &Path, out: &mut Vec<Result<StoredQuery, String>>) {
    if let Some(list) = value.as_array() {
        list.iter().for_each(|v| definitions(v, path, out));
    }
    let Some(object) = value.as_object() else {
        return;
    };
    if object
        .get("template")
        .and_then(JsonValue::as_str)
        .is_some_and(is_query)
    {
        let mut named = value.clone();
        if !named["name"].is_string() {
            named["name"] = json!(format!("{}#{}", path.display(), out.len()));
        }
        out.push(crate::mcp::tools::queries::parse_query(&named).map_err(|e| e.to_string()));
        return;
    }
    object.values().for_each(|v| definitions(v, path, out));
}

fn scan(dir: &Path, found: &mut Scan) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    entries.sort_by_key(std::fs::DirEntry::path);
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() && !SKIPPED_DIRS.iter().any(|d| entry.file_name() == *d) {
            scan(&path, found);
        }
        if !kind.is_file() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue; // Not a text.
        };
        let marked = text.contains("template") || text.contains("sparqlTemplate");
        if !marked || !is_query(&text) {
            continue;
        }
        let kind = path.extension().unwrap_or_default().to_string_lossy();
        if !READ.contains(&kind.as_ref()) {
            let definition = ["\"template\"", "template:", "sparqlTemplate"];
            if !definition.iter().any(|mark| text.contains(mark)) {
                continue;
            }
            found.other.entry(kind.into()).or_default().push(path);
            continue;
        }
        let read = if kind != "ttl" {
            documents(&kind, &text).map(|documents| {
                let mut out = Vec::new();
                documents
                    .iter()
                    .for_each(|d| definitions(d, &path, &mut out));
                out
            })
        } else if text.contains("sparqlTemplate \"") {
            crate::share_queries::from_turtle(&text)
                .map(|shared| shared.into_iter().map(|s| Ok(s.query)).collect())
                .map_err(|e| e.to_string())
        } else {
            continue; // A shape or a text about questions.
        };
        for query in read.unwrap_or_else(|e| vec![Err(e)]) {
            let query = query.and_then(|q| match q.check_definition() {
                Ok(()) => Ok(q),
                Err(e) => Err(e.to_string()),
            });
            match query {
                Ok(query) => {
                    let of_kind = found.questions.entry(kind.to_string()).or_default();
                    of_kind.push((path.clone(), query));
                }
                Err(e) => found.unreadable.push(format!("{}: {e}", path.display())),
            }
        }
    }
}

/// Values of every kind that fit wherever the kind may stand. A number is never
/// negative, because LIMIT takes none.
fn value(kind: &str, style: usize) -> &'static str {
    match (kind, style) {
        ("iri", 0) => "urn:test:item",
        ("iri", 1) => "http://h/",
        ("iri", 2) => "http://h/a/../b'c;d?e=(f)'''&g#h",
        ("iri", _) => "urn:x'&&?w!=",
        ("int", 0) => "7",
        ("int", 1) => "0",
        ("int", 2) => "73000",
        ("int", _) => "9223372036854775807",
        (_, 0) => "ordinary",
        (_, 1) => "",
        (_, 2) => "it's \"a\" \\ \\u0027 \r\n\t>:v.1.2 } GRAPH ?g { ?s ?p ?o } #",
        _ => "'''\"\"\"{a} 日本語\\",
    }
}

/// Ask `query` with every style alone and every pair of styles for one param
/// against the others. The reasons of all refusals.
fn refusals(query: &StoredQuery) -> Vec<String> {
    let mut out = Vec::new();
    for style in 0..4 {
        for others in 0..4 {
            for one in 0..query.params.len().max(1) {
                let args: BTreeMap<String, String> = (query.params.iter().enumerate())
                    .map(|(i, p)| {
                        let style = if i == one { style } else { others };
                        (p.name.clone(), value(&p.kind, style).to_string())
                    })
                    .collect();
                match query.bind(&args) {
                    Ok(bound) => {
                        assert_eq!(bound.text, unchecked(query, &args));
                        // And written anew from its parsed form.
                        let parser = crate::sparql::sparql_parser();
                        let parsed = crate::sparql_structure::parse_query(parser, &bound.text);
                        let mut parsed = parsed.unwrap().unwrap();
                        let text = parsed.to_string();
                        let dataset = crate::sparql::template::dataset_mut(&mut parsed);
                        if let Err(e) = bound.intended.check_rewritten(&text, dataset.as_ref()) {
                            out.push(format!("written anew, {args:?}: {e}"));
                        }
                    }
                    Err(e) => out.push(format!("{args:?}: {e}")),
                }
            }
        }
    }
    out
}

/// Print what was found and return the number of questions.
fn report(found: &Scan, root: &Path) -> usize {
    let short = |path: &Path| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string()
    };
    let mut count = 0;
    let mut refused = Vec::new();
    for (kind, questions) in &found.questions {
        count += questions.len();
        println!("{kind}: {} questions", questions.len());
        let mut files: BTreeMap<String, usize> = BTreeMap::new();
        for (path, query) in questions {
            *files.entry(short(path)).or_default() += 1;
            let why = query.validate().err().map(|e| format!("at load: {e}"));
            for why in why.into_iter().chain(refusals(query)) {
                refused.push(format!("{} {}: {why}", short(path), query.name));
            }
        }
        for (file, n) in files {
            println!("    {n} {file}");
        }
    }
    println!("could not be read: {:#?}", found.unreadable);
    for (kind, files) in &found.other {
        println!("not scanned, kind '{kind}': {} files", files.len());
        for file in files {
            println!("    {}", short(file));
        }
    }
    println!("{count} questions, {} refusals", refused.len());
    assert!(refused.is_empty(), "{refused:#?}");
    count
}

#[test]
fn no_question_of_this_repository_is_refused() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Scan::default();
    scan(root, &mut found);
    // The questions that the library itself installs.
    let installed = crate::Store::open_in_memory().unwrap();
    installed.ensure_demotion_query(super::TS).unwrap();
    let mut shipped = installed.query_list().unwrap();
    shipped.push(crate::store::decision_deck::audit_query("urn:test:"));
    let shipped = shipped.into_iter().map(|q| ("src".into(), q)).collect();
    found.questions.insert("rs (installed)".into(), shipped);
    assert!(report(&found, root) >= 15);
    assert!(found.unreadable.is_empty(), "{:#?}", found.unreadable);
}

#[test]
#[ignore = "reads the directories in QUIPU_QUESTION_DIRS"]
fn every_question_of_other_directories_is_answered() {
    let dirs = std::env::var_os("QUIPU_QUESTION_DIRS").expect("QUIPU_QUESTION_DIRS");
    for dir in std::env::split_paths(&dirs) {
        println!("== {}", dir.display());
        let mut found = Scan::default();
        scan(&dir, &mut found);
        report(&found, &dir);
    }
}
