//! Core graph access: query, export, mutation, shapes, saved queries, datasets.
//!
//! Split out of `definitions.rs` under the file-size ratchet (aegis-gf3j7). The
//! blocks are MOVED VERBATIM and their order is preserved, so `tool_definitions()`
//! returns exactly the Vec it returned before — the split is provable, not argued.

use serde_json::Value as JsonValue;

pub(super) fn defs() -> Vec<JsonValue> {
    vec![
        serde_json::json!({
            "name": "quipu_query",
            "description": "Execute a SPARQL SELECT query against the knowledge graph (supports time-travel via valid_at/tx). Declare every prefixed name with an explicit PREFIX; namespaces are not assumed. For exploratory text discovery use quipu_search instead of unbound FILTER(CONTAINS(...)) scans. Search does not replace exact-ID, owner-plate, named-graph or absence checks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entailment": {"type": "string", "description": "Entailment regime; currently rdfs."},
                    "fork": {"type": "string", "description": "Named fork to query."},
                    "graph": {"type": "string", "description": "Named graph to query."},
                    "include_kinds": {"type": "array", "description": "Graph kinds included in the query dataset.", "items": {"type": "string"}},
                    "execution_profile": {"type": "boolean", "description": "Opt in to bounded actual local execution-path counts and inclusive timings; bespoke JSON only, not a static plan or SQL EXPLAIN."},
                    "row_labels": {"type": "boolean", "description": "Include per-row graph labels."},
                    "query": { "type": "string", "description": "SPARQL SELECT query" },
                    "valid_at": { "type": "string", "description": "Point-in-time for valid-time filtering (ISO-8601). Omit for current state." },
                    "tx": { "type": "integer", "description": "Maximum transaction ID to consider. Omit for all transactions." },
                    "verbose": { "type": "boolean", "description": "Return expanded full IRIs instead of default CURIE-compacted values." }
                },
                "required": ["query"]
            }
        }),
        serde_json::json!({
            "name": "quipu_export",
            "description": "Export deterministic RDF scoped to one named graph, provenance group, SPARQL CONSTRUCT, or ROOT when no scope is supplied. Scope fields are mutually exclusive.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph": { "type": "string", "description": "Named-graph IRI to export. Omit for the ROOT/default graph. Unknown IRI is an error." },
                    "group_id": { "type": "string", "description": "Export ROOT entities attributed to episodes in this provenance group." },
                    "construct": { "type": "string", "description": "SPARQL CONSTRUCT or DESCRIBE query whose graph result is exported." },
                    "format": { "type": "string", "enum": ["turtle", "ntriples"], "description": "RDF serialization (default: turtle)." }
                }
            }
        }),
        // Alignment (aegis-5qmg3r). THREE tools, not one with a `mode`: codex
        // judges a tool by its annotation, a moded tool would need the
        // destructive one because it CAN write, and `propose` — the entry point
        // — would then hit the approval-never refusal. The operator's agent
        // could not start the operator's feature.
        serde_json::json!({
            "name": "quipu_align_propose",
            "description": "READ. Propose candidate cross-graph alignments between two named graphs, scored, as an SSSOM mapping set. Returns expected_version, which align_apply requires. Refuses an unknown graph IRI rather than returning 0 candidates.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph_a": { "type": "string", "description": "First named-graph IRI. Must exist; an unknown IRI is refused, not treated as empty." },
                    "graph_b": { "type": "string", "description": "Second named-graph IRI." },
                    "mapping_set_id": { "type": "string", "description": "Identifier for the produced mapping set." }
                },
                "required": ["graph_a", "graph_b"]
            }
        }),
        serde_json::json!({
            "name": "quipu_align_decide",
            "description": "READ. Apply operator accept/negate decisions to a proposed mapping set. Touches no store. Returns the decided set and the expected_version to carry into align_apply.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "set_tsv": { "type": "string", "description": "SSSOM TSV from align_propose." },
                    "reviewer": { "type": "string", "description": "Who is deciding." },
                    "decisions": {
                        "type": "array",
                        "description": "Per-pair verdicts.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "subject_id": { "type": "string" },
                                "object_id": { "type": "string" },
                                "decision": { "type": "string", "enum": ["accept", "negate"] }
                            },
                            "required": ["subject_id", "object_id", "decision"]
                        }
                    }
                },
                "required": ["set_tsv", "reviewer", "decisions"]
            }
        }),
        serde_json::json!({
            "name": "quipu_align_apply",
            "description": "WRITE. Materialise decided alignments as owl:sameAs / quipu:distinctFrom in a derived alignment graph. expected_version is REQUIRED and must be carried from the decision: computing it here would hash the set being written, always match, and silently discard a concurrent operator's decision.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "set_tsv": { "type": "string", "description": "Decided SSSOM TSV from align_decide." },
                    "graph_a": { "type": "string", "description": "First source graph IRI (the pair given to align_propose)." },
                    "graph_b": { "type": "string", "description": "Second source graph IRI." },
                    "expected_version": { "type": "string", "description": "REQUIRED. From align_propose or align_decide. Never recomputed locally." },
                    "actor": { "type": "string", "description": "Who is applying." }
                },
                "required": ["set_tsv", "graph_a", "graph_b", "expected_version"]
            }
        }),
        // Share-merge conflict resolution (aegis-yavo9c): a READ that emits and
        // proposes decisions, and the single writer that applies them.
        serde_json::json!({
            "name": "quipu_merge_decisions",
            "description": "READ. Review rows for merging an incoming share (incoming + base) or promoting a fork (fork) into ROOT, with base/ours/theirs values and provenance. Convergent rows default to continue, which preserves the current claim without writing. propose:true adds advisory proposals; conflicts still require the reviewer's choice. present:true returns {decisions, presentation, view}. Writes nothing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "incoming": { "type": "object", "description": "The share to merge. Inline, as /import takes it.", "properties": { "manifest": { "type": "object" }, "export_ntriples": { "type": "string" }, "shapes_turtle": { "type": "string" } }, "required": ["manifest", "export_ntriples", "shapes_turtle"] },
                    "base": { "type": "object", "description": "Its parent share. Inline, as /import takes it.", "properties": { "manifest": { "type": "object" }, "export_ntriples": { "type": "string" }, "shapes_turtle": { "type": "string" } }, "required": ["manifest", "export_ntriples", "shapes_turtle"] },
                    "propose": { "type": "boolean", "description": "Fill each row's proposal (never its decision)." },
                    "slot_scoped": { "type": "boolean", "default": false, "description": "Opt in to v3 slot values and last-modifying-transaction binding. Default v3-whole-root remains strict over all ROOT changes; legacy v1/v2 files retain their checks." },
                    "fork": { "type": "string", "description": "A fork whose promotion stopped on conflicts, instead of incoming + base." },
                    "present": { "type": "boolean", "description": "Also return the standard presentation (markdown + JSON view)." },
                    "profile": { "type": "object", "description": "Explicit quipu-merge-profile/v1 selection profile. Opts into authenticated profiled planning; omitted retains the legacy path." },
                    "resume": { "type": "string", "description": "Retained parent merge ID whose held remainder is resumed. Requires ledger and authenticated receipt ownership." },
                    "ledger": { "type": "string", "description": "Existing admitted private receipt graph for resume; naming it does not grant access." },
                    "choices": { "type": "array", "items": { "type": "object" }, "description": "Typed profiled choices: each has slot [subject, predicate] and decision. Omitted choices remain held." }
                }
            }
        }),
        serde_json::json!({
            "name": "quipu_mini_promote",
            "description": "Reconcile or atomically promote a signed frozen mini head to the authenticated principal's configured archive. Lookup before applying or retrying.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type":"string", "enum":["lookup","apply"], "description":"Apply only after an absent lookup for the same proposal."},
                    "proposal": {"type":"object", "description":"Frozen signed mini changeset with envelope, body and signature."}
                },
                "required": ["action","proposal"],
                "additionalProperties": false
            }
        }),
        serde_json::json!({
            "name": "quipu_merge_apply",
            "description": "WRITE. Finish a share merge (incoming + base) or fork promotion (fork) under one writer reservation, with ordered receive/decide transactions recording reviewer and decisions hash. Convergent continue writes no slot operations. Refuses undecided or stale inputs, invalid RDF values, invalid explicit cardinality decisions or failed validation. Applying the same decisions again reports already-applied and writes nothing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "incoming": { "type": "object", "description": "The share to merge. Inline, as /import takes it.", "properties": { "manifest": { "type": "object" }, "export_ntriples": { "type": "string" }, "shapes_turtle": { "type": "string" } }, "required": ["manifest", "export_ntriples", "shapes_turtle"] },
                    "base": { "type": "object", "description": "Its parent share. Inline, as /import takes it.", "properties": { "manifest": { "type": "object" }, "export_ntriples": { "type": "string" }, "shapes_turtle": { "type": "string" } }, "required": ["manifest", "export_ntriples", "shapes_turtle"] },
                    "decisions": { "type": "object", "description": "The file from merge_decisions with each row decided through quipu_merge_resolve. Convergence accepts continue/base/value; conflicts accept their advertised choices. Explicit values are N-Triples terms." },
                    "reviewer": { "type": "string", "description": "Who decided. Recorded in provenance." },
                    "actor": { "type": "string", "description": "Who is applying." },
                    "dry_run": { "type": "boolean", "description": "Run every check and report the counts it would write; write nothing." },
                    "fork": { "type": "string", "description": "Apply to this fork's promotion, instead of incoming + base." },
                    "ledger": { "type": "string", "description": "Existing admitted private receipt graph, required for profiled application. Normal writer and ownership gates still apply." }
                },
                "required": ["decisions", "reviewer"]
            }
        }),
        serde_json::json!({
            "name": "quipu_merge_resolve",
            "description": "Record one choice on one row of a merge decisions file (share or fork) and return {decisions, presentation, view}. Convergent rows accept continue/base/value. Conflicts accept ours/theirs/base/both (within sh:maxCount), value or defer. Continue is refused on a conflicting row. Touches no store. Apply with quipu_merge_apply.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "decisions": { "type": "object", "description": "The decisions file from quipu_merge_decisions." },
                    "row": { "type": "string", "description": "The row id, e.g. d1." },
                    "choose": { "type": "string", "enum": ["continue", "ours", "theirs", "base", "both", "value", "defer"] },
                    "values": { "type": "array", "items": { "type": "string" }, "description": "N-Triples terms, with choose: value." },
                    "by": { "type": "string", "description": "Who decided: the person who chose, or the agent id when the agent rules allow it." },
                    "slot": { "type": "array", "items": { "type": "string" }, "minItems": 2, "maxItems": 2, "description": "Profiled session slot [subject, predicate], instead of legacy row." },
                    "decision": { "type": "object", "description": "Typed profiled-session decision, instead of legacy choose/values." }
                },
                "required": ["decisions"],
                "if": { "properties": { "decisions": { "properties": { "schema": { "const": "https://github.com/scbrown/quipu/merge-session/v1" } }, "required": ["schema"] } } },
                "then": { "required": ["slot", "decision"] },
                "else": { "required": ["row", "by"] }
            }
        }),
        serde_json::json!({
            "name": "quipu_knot",
            "description": "Assert facts into the knowledge graph (with optional SHACL validation). When a loaded class vocabulary exists, unknown rdf:type IRIs refuse before writing. Inspect quipu_shapes with action=vocabulary; similar class names are not semantic equivalence. Propose and load a shape if no sanctioned type fits.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "turtle": { "type": "string", "description": "RDF data in Turtle format to assert" },
                    "timestamp": { "type": "string", "description": "TRANSACTION time: when this store came to believe the facts. Defaults to now. Also the valid-time unless valid_from is given." },
                    "valid_from": { "type": "string", "description": "VALID time: when the facts became true OF THE WORLD, independent of when they were ingested. RFC 3339; a UTC offset (e.g. git's 2026-09-07T07:19:41+02:00) is normalised to Z and sub-second precision is dropped, because valid-time is compared as text. Malformed values are refused before anything is written. Omit to reuse timestamp — the absent case is byte-identical to the old behaviour." },
                    "actor": { "type": "string", "description": "Who is making the assertion" },
                    "source": { "type": "string", "description": "Provenance source (episode, file, etc.)" },
                    "shapes": { "type": "string", "description": "Optional SHACL shapes in Turtle for validation" },
                    "graph": { "type": "string", "description": "Named-graph IRI to write into. Must already be registered committed-class (graph_create). Unknown IRI is an error, never interned. Omit for ROOT." },
                    "replace_snapshot": { "type": "boolean", "description": "Replace the prior facts written under this snapshot key (diffed: unchanged facts stay live). Requires 'snapshot'." },
                    "blank_node_scope": { "type": "string", "description": "Explicit document scope: distinct IDs separate identical loads; the same ID shares nodes across graphs only for identical input bytes." },
                    "snapshot": { "type": "string", "description": "Stable producer key (e.g. 'bobbin-chunks:myrepo'). Facts written with it, with or without replace_snapshot, are owned by source 'snapshot:<key>' and a later replace under the same key retracts them; 'source' is then ignored. Scoped to the target graph." }
                },
                "required": ["turtle"]
            }
        }),
        serde_json::json!({
            "name": "quipu_cord",
            "description": "List entities in the knowledge graph, optionally filtered by type or predicate",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "description": "Filter by rdf:type IRI" },
                    "predicate": { "type": "string", "description": "Filter by predicate IRI" },
                    "limit": { "type": "integer", "description": "Maximum number of entities (default: 100)" }
                }
            }
        }),
        serde_json::json!({
            "name": "quipu_unravel",
            "description": "Time-travel query: see facts as they were at a given point",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tx": { "type": "integer", "description": "Maximum transaction ID to consider" },
                    "valid_at": { "type": "string", "description": "Point-in-time for valid-time filtering (ISO-8601)" }
                }
            }
        }),
        serde_json::json!({
            "name": "quipu_validate",
            "description": "Validate RDF data against SHACL shapes without writing",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "valid_at": {"type": "string", "description": "Valid-time instant used to select stored validation shapes."},
                    "as_of_tx": {"type": "integer", "description": "Transaction ceiling used to select stored validation shapes."},
                    "shapes": { "type": "string", "description": "SHACL shapes in Turtle format" },
                    "data": { "type": "string", "description": "RDF data in Turtle format to validate" }
                },
                "required": ["shapes", "data"]
            }
        }),
        serde_json::json!({
            "name": "quipu_shapes",
            "description": "Manage persistent SHACL shapes (load, list, get, remove) and inspect the loaded class vocabulary. Loaded shapes auto-validate on writes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["load", "list", "get", "remove", "vocabulary"], "description": "Action to perform (default: list)" },
                    "name": { "type": "string", "description": "Shape graph name (required for load/remove)" },
                    "turtle": { "type": "string", "description": "SHACL shapes in Turtle format (required for load)" },
                    "timestamp": { "type": "string", "description": "ISO-8601 timestamp" }
                }
            }
        }),
        serde_json::json!({
            "name": "quipu_queries",
            "description": "Manage STORED named queries — competency questions a consumer ships with its domain, callable through quipu_ask alongside the compiled-in catalog. Definitions are validated at LOAD (template must parse; every {placeholder} needs a spec; an optional param needs a default) and versioned: re-loading a name closes the prior version rather than overwriting it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["load", "list", "get", "remove"], "description": "Action to perform (default: list)" },
                    "name": { "type": "string", "description": "Query name (required for load/get/remove)" },
                    "description": { "type": "string", "description": "What the query answers" },
                    "template": { "type": "string", "description": "SPARQL template with {param} placeholders (required for load)" },
                    "dataset": { "type": "string", "description": "Optional dataset IRI this query is scoped to; activates it unless the caller passes `graph`" },
                    "params": { "type": "array", "description": "Ordered param specs: {name, type: iri|text|int, required, default, description}", "items": {} },
                    "timestamp": { "type": "string", "description": "ISO-8601 timestamp" }
                }
            }
        }),
        serde_json::json!({
            "name": "quipu_graph_create",
            "description": "Register a committed named graph before graph-scoped knot writes or labeling. Idempotent: an existing graph retains its original creation timestamp and declared actor. Interned terms are not registration.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph": {
                        "type": "string",
                        "description": "IRI of a committed named graph to register"
                    },
                    "timestamp": {
                        "type": "string",
                        "description": "RFC 3339 creation time; defaults to current UTC"
                    },
                    "actor": {
                        "type": "string",
                        "description": "Declared creator; retained on the creation record, not authenticated identity"
                    }
                },
                "required": [
                    "graph"
                ]
            }
        }),
        serde_json::json!({
            "name": "quipu_graph_label",
            "description": "Declare lattice labels on an already registered committed graph. Create first with quipu_graph_create. Declarations are versioned; policy tokens describe data, not authorization.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph": {
                        "type": "string"
                    },
                    "timestamp": {
                        "type": "string"
                    },
                    "actor": {
                        "type": "string"
                    },
                    "trust": {
                        "type": "object",
                        "properties": {
                            "iri": {
                                "type": "string"
                            },
                            "chain": {
                                "type": "string"
                            },
                            "rank": {
                                "type": "integer"
                            }
                        },
                        "required": [
                            "iri",
                            "chain",
                            "rank"
                        ]
                    },
                    "freshness": {
                        "type": "string"
                    },
                    "durability": {
                        "type": "string"
                    },
                    "policy": {
                        "type": "array",
                        "items": {
                            "type": "string"
                        }
                    },
                    "kind": {
                        "type": "string"
                    },
                    "valid_to": {
                        "type": "string"
                    }
                },
                "required": [
                    "graph",
                    "timestamp"
                ]
            }
        }),
        serde_json::json!({
            "name": "quipu_graph_list",
            "description": "List registered named graphs; optional graph selects one exact registered IRI without materialization enrichment (cannot combine with kind/lifecycle). Includes class, source, lifecycle and labels (freshness/durability/trust/policy/kind). Filter with `kind` (a dataKind token, e.g. operational | archive) and/or `lifecycle` (frozen). Also the capability probe for the graph-kinds surface: a store without this tool predates it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph": { "type": "string", "description": "Exact registered graph IRI; no kind/lifecycle combination or materialization enrichment" },
                    "kind": { "type": "string", "description": "Only graphs declaring this dataKind token" },
                    "lifecycle": { "type": "string", "enum": ["frozen"], "description": "Only graphs in this storage lifecycle state" }
                }
            }
        }),
        serde_json::json!({
            "name": "quipu_graph_freeze",
            "description": "Deep-freeze a named graph: export its FULL history (retracted rows and transactions included) into a read-only archive pack, verify the copy by content hash, delete the local rows, and re-attach the pack so the graph stays addressable at the same IRI. Compose frozen graphs back in with FROM <iri>, the urn:quipu:dataset:frozen dataset, or include_kinds:[\"archive\"]. Refuses ROOT, the meta-graph, overlays, attached graphs, and double-freezes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph": { "type": "string", "description": "IRI of the committed graph to freeze" },
                    "out_dir": { "type": "string", "description": "Directory for the archive pack (default: beside the store file)" },
                    "timestamp": { "type": "string", "description": "ISO-8601 timestamp" },
                    "actor": { "type": "string", "description": "Who is freezing" }
                },
                "required": ["graph", "timestamp"]
            }
        }),
        serde_json::json!({
            "name": "quipu_graph_thaw",
            "description": "Thaw a frozen graph: verify its archive pack, detach it, restore the full history into the local store under the same IRI, and reopen the graph for writes. The pack file is kept on disk; the freeze registry row is closed, never deleted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "graph": { "type": "string", "description": "IRI of the frozen graph" },
                    "timestamp": { "type": "string", "description": "ISO-8601 timestamp" },
                    "actor": { "type": "string", "description": "Who is thawing" }
                },
                "required": ["graph", "timestamp"]
            }
        }),
        serde_json::json!({
            "name": "quipu_datasets",
            "description": "Manage named datasets — a reusable NAME for an arbitrary set of graphs, so it can be labelled, governed and handed to another agent. `FROM <dataset-iri>` then means FROM over its members. Datasets overlap freely and are never implicitly active.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create", "list", "show", "remove"], "description": "Action to perform (default: list)" },
                    "name": { "type": "string", "description": "Dataset IRI (required for create/show/remove)" },
                    "members": { "type": "array", "description": "Graph IRIs, or {\"graph\": \"<iri>\", \"ord\": N} objects for a declared ordering. Duplicate ranks are refused.", "items": {} },
                    "timestamp": { "type": "string", "description": "ISO-8601 timestamp" },
                    "actor": { "type": "string", "description": "Who is creating the dataset" }
                }
            }
        }),
    ]
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    #[test]
    fn profiled_resolution_schema_matches_native_ingress() {
        let resolve = super::defs()
            .into_iter()
            .find(|tool| tool["name"] == "quipu_merge_resolve")
            .expect("merge resolution tool is declared");
        assert_eq!(
            resolve["inputSchema"]["if"]["properties"]["decisions"]["properties"]["schema"]["const"],
            crate::merge_ingress::SCHEMA
        );
    }
}
