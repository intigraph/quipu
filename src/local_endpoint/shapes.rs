//! `POST /shapes` on the local profile: read the pinned shapes of the sets a
//! principal is granted. Nothing here writes.
//!
//! Each shape set is reported with the principal's granted graphs it governs
//! and a SHA-256 pin over its Turtle, so a caller can check which shapes a
//! local write was validated against. Another tenant's file is never opened,
//! so its shapes are as invisible as its graphs. Loading and removing shapes
//! changes authority and requires home administration.
use std::collections::BTreeSet;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::manifest::LocalSet;
use super::{LocalEndpoint, LocalResponse};
use crate::Store;

/// One stored shape set as one granted set holds it.
struct Pinned {
    name: String,
    turtle: String,
    loaded_at: String,
    graphs: Vec<String>,
}

impl LocalEndpoint {
    /// `POST /shapes`. `list` (the default), `get` with a `name` and
    /// `vocabulary` read the shapes of every set holding a member still
    /// granted to `principal`. `load` and `remove` return 403
    /// `home_required` with `target: "main"`; any other action is 400
    /// `unsupported_action`. A revocation while the shapes are read releases
    /// nothing from the revoked set.
    pub fn shapes(&self, principal: Option<&str>, input: &Value) -> LocalResponse {
        self.shapes_after_scope(principal, input, || {})
    }

    pub(super) fn shapes_after_scope(
        &self,
        principal: Option<&str>,
        input: &Value,
        after_scope: impl FnOnce(),
    ) -> LocalResponse {
        let Some(principal) = principal.filter(|p| self.manifest.knows(p)) else {
            return LocalResponse::refuse(
                401,
                "local_identity_required",
                "missing or invalid local binding",
            );
        };
        let action = match input.get("action") {
            None => "list",
            Some(Value::String(a)) => a.as_str(),
            Some(_) => {
                return LocalResponse::refuse(400, "invalid_request", "action must be a string");
            }
        };
        match action {
            "list" | "get" | "vocabulary" => {}
            "load" | "remove" => {
                return LocalResponse::refuse(
                    403,
                    "home_required",
                    "shape administration requires home",
                )
                .with("target", json!("main"));
            }
            other => {
                return LocalResponse::refuse(
                    400,
                    "unsupported_action",
                    &format!("local shapes does not serve '{other}'"),
                );
            }
        }
        let name = input.get("name").and_then(Value::as_str);
        if action == "get" && name.is_none() {
            return LocalResponse::refuse(400, "invalid_request", "get needs a shape 'name'");
        }
        let scope = self.shape_scope(principal);
        after_scope();
        let mut pinned = Vec::new();
        let mut classes = BTreeSet::new();
        for (set, graphs) in &scope {
            let store = match Store::open_read_only(&set.path.to_string_lossy()) {
                Ok(store) => store,
                Err(e) => return super::compose::unavailable("graph_unavailable", &e),
            };
            let read = store
                .query_snapshot(|_| -> crate::Result<()> {
                    super::open::verify_owner(&store, set, "main")?;
                    for (name, turtle, loaded_at) in store.list_shapes()? {
                        pinned.push(Pinned {
                            name,
                            turtle,
                            loaded_at,
                            graphs: graphs.clone(),
                        });
                    }
                    if action == "vocabulary" {
                        classes.extend(crate::vocabulary::sanctioned(&store)?);
                    }
                    Ok(())
                })
                .and_then(|result| result);
            if let Err(e) = read {
                return super::compose::unavailable("graph_unavailable", &e);
            }
        }
        // Release fence: a set whose grants were revoked while it was read
        // releases nothing; the answer is what a fresh request would see.
        // Revocations are monotone within a generation, so this re-read ends.
        if self.shape_scope(principal) != scope {
            return self.shapes(Some(principal), input);
        }
        match action {
            "vocabulary" => LocalResponse::ok(json!({
                "classes": classes,
                "count": classes.len(),
                "basis": ["sh:targetClass", "rdfs:subClassOf object"],
            })),
            "get" => {
                let found: Vec<Value> = pinned
                    .iter()
                    .filter(|p| Some(p.name.as_str()) == name)
                    .map(|p| p.json(true))
                    .collect();
                if found.is_empty() {
                    return LocalResponse::refuse(
                        404,
                        "shape_not_found",
                        "no authorized shape set has that name",
                    );
                }
                LocalResponse::ok(json!({"name": name, "versions": found}))
            }
            _ => {
                let items: Vec<Value> = pinned.iter().map(|p| p.json(false)).collect();
                LocalResponse::ok(json!({"shapes": items, "count": items.len()}))
            }
        }
    }

    /// Every set the principal reads, with its granted members.
    fn shape_scope(&self, principal: &str) -> Vec<(&LocalSet, Vec<String>)> {
        let fence = self.fence.read();
        self.manifest
            .sets
            .iter()
            .filter_map(|set| {
                let graphs: Vec<_> = set
                    .members
                    .iter()
                    .filter(|graph| self.live_grant(&fence, principal, set, graph).is_some())
                    .cloned()
                    .collect();
                (!graphs.is_empty()).then_some((set, graphs))
            })
            .collect()
    }
}

impl Pinned {
    fn json(&self, turtle: bool) -> Value {
        let mut out = json!({
            "name": self.name,
            "loaded_at": self.loaded_at,
            "graphs": self.graphs,
            "sha256": hex::encode(Sha256::digest(self.turtle.as_bytes())),
        });
        if turtle {
            out["turtle"] = json!(self.turtle);
        }
        out
    }
}
