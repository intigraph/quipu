//! The route index in `docs/book/src/reference/rest-api.md` names exactly the
//! routes the server registers, with their methods and access class, and links
//! each one to a section that describes it.
//!
//! `http_auth::{READ,WRITE}_ENDPOINTS` and `http-methods.json` are kept equal to
//! the router source by the tests in `src/http_auth/tests.rs`, so comparing the
//! page with them compares it with the server. This runs without the `server`
//! feature.

use std::collections::{BTreeMap, BTreeSet};

use quipu::http_auth::{READ_ENDPOINTS, WRITE_ENDPOINTS, requires_read_identity};

const PAGE: &str = "docs/book/src/reference/rest-api.md";

/// Protected reads that `requires_read_identity` does not list: `/render` and
/// `/graph/writer-instance` need a bearer, `/current` a predicate grant.
const OTHER_PROTECTED_READS: &[&str] = &["/render", "/graph/writer-instance", "/current"];

#[derive(Debug, PartialEq, Eq)]
struct Route {
    methods: BTreeSet<String>,
    access: String,
}

/// Rows `` | [`/path`](#anchor) | METHODS | access | `` of the index, by path,
/// with each row's anchor.
fn documented(page: &str) -> BTreeMap<String, (Route, String)> {
    let mut rows = BTreeMap::new();
    for line in page.lines() {
        let Some(rest) = line.strip_prefix("| [`/") else {
            continue;
        };
        let cells: Vec<&str> = rest.trim_end_matches(" |").split(" | ").collect();
        let [link, methods, access] = cells[..] else {
            panic!("malformed route index row: {line}");
        };
        let (path, anchor) = link
            .strip_suffix(')')
            .and_then(|link| link.split_once("`](#"))
            .unwrap_or_else(|| panic!("malformed route link: {line}"));
        let route = Route {
            methods: methods.split(", ").map(str::to_ascii_lowercase).collect(),
            access: access.to_string(),
        };
        let previous = rows.insert(format!("/{path}"), (route, anchor.to_string()));
        assert!(previous.is_none(), "/{path} is in the route index twice");
    }
    rows
}

fn registered() -> BTreeMap<String, Route> {
    let mut methods: BTreeMap<String, BTreeSet<String>> =
        serde_json::from_str(include_str!("../src/read_authorization/http-methods.json")).unwrap();
    READ_ENDPOINTS
        .iter()
        .chain(WRITE_ENDPOINTS)
        .map(|&path| {
            let access = if path == "/rdf-graph-store" {
                "by method"
            } else if WRITE_ENDPOINTS.contains(&path) {
                "write"
            } else if requires_read_identity(path) || OTHER_PROTECTED_READS.contains(&path) {
                "credential"
            } else {
                "read"
            };
            let route = Route {
                methods: methods
                    .remove(path)
                    .unwrap_or_else(|| panic!("no methods for {path}")),
                access: access.to_string(),
            };
            (path.to_string(), route)
        })
        .collect()
}

/// The book's heading anchor: lowercase, spaces to dashes, punctuation dropped.
fn anchor(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// Each section's own text, its heading included, by heading anchor.
fn sections(page: &str) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let (mut current, mut fenced) = (String::new(), false);
    for line in page.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if !fenced
            && let Some(heading) = line.strip_prefix('#')
            && let Some(heading) = heading.trim_start_matches('#').strip_prefix(' ')
        {
            current = anchor(heading);
        }
        let text = out.entry(current.clone()).or_default();
        text.push_str(line);
        text.push('\n');
    }
    out
}

/// Whether `text` names `path` itself, not a longer route that contains it.
fn names(text: &str, path: &str) -> bool {
    let inside = |c: char| c.is_alphanumeric() || matches!(c, '/' | '_' | '-' | '{');
    text.match_indices(path).any(|(at, _)| {
        !text[..at]
            .chars()
            .next_back()
            .is_some_and(|c| inside(c) && path != "/")
            && !text[at + path.len()..].chars().next().is_some_and(inside)
    })
}

#[test]
fn route_index_equals_the_registered_routes() {
    let page = std::fs::read_to_string(PAGE).unwrap();
    let documented = documented(&page);
    let registered = registered();
    let mut wrong = Vec::new();
    for (path, route) in &registered {
        match documented.get(path) {
            None => wrong.push(format!("{path}: missing from the page")),
            Some((page, _)) if page != route => {
                wrong.push(format!("{path}: page has {page:?}, server has {route:?}"));
            }
            Some(_) => {}
        }
    }
    for path in documented.keys().filter(|p| !registered.contains_key(*p)) {
        wrong.push(format!("{path}: not a registered route"));
    }
    assert!(
        wrong.is_empty(),
        "{PAGE} route index:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn every_indexed_route_links_to_a_section_that_names_it() {
    let page = std::fs::read_to_string(PAGE).unwrap();
    let sections = sections(&page);
    let mut wrong = Vec::new();
    for (path, (_, anchor)) in documented(&page) {
        if !sections.get(&anchor).is_some_and(|text| names(text, &path)) {
            wrong.push(format!("{path} -> #{anchor}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{PAGE}: these index links lead to no section naming the route: {wrong:?}"
    );
}

#[test]
fn the_index_reader_sees_a_removed_and_an_invented_route() {
    let page = "| [`/a`](#a) | GET | read |\n| [`/b/{id}`](#b) | GET, POST | write |\n";
    let rows = documented(page);
    assert_eq!(rows.keys().collect::<Vec<_>>(), ["/a", "/b/{id}"]);
    assert_eq!(rows["/b/{id}"].0.methods.len(), 2);
    assert!(names("`POST /search` finds", "/search"));
    assert!(!names("`POST /search/nodes`", "/search"));
    assert!(!names("`/graph/search`", "/search"));
    assert_eq!(
        anchor("`GET /diff` and `POST /patch`"),
        "get-diff-and-post-patch"
    );
}
