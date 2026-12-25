//! The read-only credential matrix names every registered route.
//!
//! `named_reader_matrix.rs` sends the requests to live servers and needs the
//! server features. This half needs none, so every CI arm fails when a route is
//! added to the router without a matrix entry. A library test already holds
//! `http-methods.json` equal to the router source.

use quipu::crew_credentials::CredentialRegistry;
use quipu::http_auth::{
    AccessDecision, BearerPolicy, WRITE_ENDPOINTS, authorize_http_bearers, is_write_request,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn read(path: &str) -> Value {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(root.join(path)).unwrap()).unwrap()
}

/// Every registered `METHOD /path`, split into writes and reads.
fn registered() -> (BTreeSet<String>, BTreeSet<String>) {
    let methods: BTreeMap<String, Vec<String>> =
        serde_json::from_value(read("src/read_authorization/http-methods.json")).unwrap();
    for path in WRITE_ENDPOINTS {
        assert!(
            methods.contains_key(*path),
            "{path} has no registered method"
        );
    }
    methods
        .iter()
        .flat_map(|(path, names)| names.iter().map(move |m| (m.to_uppercase(), path)))
        .map(|(method, path)| (format!("{method} {path}"), is_write_request(path, &method)))
        .fold(Default::default(), |(mut w, mut r), (route, write)| {
            if write { &mut w } else { &mut r }.insert(route);
            (w, r)
        })
}

fn listed(table: &Value, class: &str) -> BTreeSet<String> {
    table[class].as_object().unwrap().keys().cloned().collect()
}

#[test]
fn every_registered_route_is_in_the_read_only_matrix() {
    let table = read("docs/probes/seeds-routed-lab/read-only-routes.json");
    let (writes, reads) = registered();
    assert!(writes.len() >= 50 && reads.len() >= 50);
    for (class, registered) in [("writes", writes), ("reads", reads)] {
        let listed = listed(&table, class);
        let missing: Vec<_> = registered.difference(&listed).collect();
        let stale: Vec<_> = listed.difference(&registered).collect();
        assert!(
            missing.is_empty() && stale.is_empty(),
            "read-only-routes.json `{class}`: add {missing:?}, remove {stale:?}"
        );
    }
}

/// Covers the routes that the live matrix cannot mount, such as `/owner/knot`.
#[test]
fn a_read_only_entry_is_refused_where_its_ordinary_twin_is_admitted() {
    let entry = |id: &str| {
        json!({"credential_id": id, "principal": format!("urn:lab:{id}"), "audience": "quipu",
               "token_sha256": format!("{:x}", Sha256::digest(id.as_bytes()))})
    };
    let mut reader = entry("reader");
    reader["read_only"] = json!(true);
    let file = json!({"version": 1, "credentials": [reader, entry("writer")]}).to_string();
    let named = CredentialRegistry::parse_named(file.as_bytes(), "quipu").unwrap();
    let policy = BearerPolicy::new(Some("shared".into()), None, None, 1)
        .unwrap()
        .with_named(named);
    for route in registered().0 {
        let (method, path) = route.split_once(' ').unwrap();
        let decide = |token: &str| {
            let header = format!("Bearer {token}");
            authorize_http_bearers(path, method, false, &policy, Some(&header), 1).decision
        };
        assert_eq!(decide("reader"), AccessDecision::Unauthorized, "{route}");
        // This route takes only a predicate grant, from a separate registry.
        if path != "/predicate/cas" {
            assert_eq!(decide("writer"), AccessDecision::Allow, "{route}");
        }
    }
}
