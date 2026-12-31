//! Per-option descriptions shared by admission help, the book and man pages.

pub(crate) fn option_help(path: &str, name: &str) -> Option<&'static str> {
    if path.starts_with("pilot ") {
        return pilot_option(path, name);
    }
    if path.starts_with("mini ") {
        return match name {
            "owner" => Some("Required opaque key in the protected local owner map"),
            "name" => Some("Required confined fork name"),
            "mini" => Some("One relative filename under the configured private mini directory"),
            "base-row-budget" => Some(
                "Maximum transaction-visible rows per member; overrides owner configuration (default 10000)",
            ),
            "writable" => Some("Required writable graph IRI. Repeat for additional graphs"),
            "reference" => Some("Exact same-owner reference graph IRI; repeatable"),
            "timestamp" => Some("Required RFC 3339 timestamp; keep identical for plan and merge"),
            "mode" => Some("atomic (default), partial-entity or partial-slot"),
            "decisions" => {
                Some("Portable JSON decisions bound to plan_digest (merge or incoming receipt)")
            }
            "merge-id" => Some("Supply either the exact native merge ID or --incoming"),
            "incoming" => Some("Supply either a frozen STORE@EPOCH#TX cursor or --merge-id"),
            "reason" => Some("Required final-merge, promoted or abandoned retirement reason"),
            "lease-seconds" => {
                Some("Recovery lease lifetime in server-clock seconds (1..3600; default 300)")
            }
            "lease-token" => Some("Opaque token returned by recover; required for a hold receipt"),
            _ => None,
        };
    }
    match (path, name) {
        ("store init", "space") => Some("Term space for this new writable store (default 0)"),
        ("store init", "home") => {
            Some("Existing home database that reserves the next free term space")
        }
        ("fluent append" | "fluent current", "server") => {
            Some("HTTP(S) server origin without credentials, query or path")
        }
        ("fluent current", "fluent") => Some("Exact fluent IRI to read"),
        ("share", "competency") => {
            Some("Verbatim competency.toml to compile and seal with the share")
        }
        ("export", "read-only") => {
            Some("Export a cold local snapshot without writes; refuses sidecars and attachments")
        }
        ("asof-rdf", "binding") => {
            Some("Private JSON cut/profile binding and finite resource limits")
        }
        ("asof-rdf", "frames") => {
            Some("Private retained event/data JSONL file, with exact transport data strings")
        }
        ("asof-rdf", "scratch") => Some("Empty canonical private directory matching SQLITE_TMPDIR"),
        ("db respace", "into") => Some("New integer namespace space number"),
        ("import promote", "into") => {
            Some("Named graph to move the staged subjects into instead of ROOT")
        }
        ("import promote", "retire-from") => {
            Some("With --into: retract the moved subjects' facts from this graph")
        }
        ("import promote", "dry-run") => {
            Some("With --into: report the move's counts and write nothing")
        }
        ("db attach", "list") => Some("List mounted read-only databases"),
        ("render", "path") => Some("Relative output path template"),
        ("ingest", "graph") => Some("Required destination graph IRI"),
        ("ingest", "timestamp") => Some("Required fixed ISO 8601 timestamp"),
        ("ingest", "format") => Some("Input format: nt (default), ttl or nq"),
        ("path draft", "name") => Some("Required local name for the grammar"),
        ("path draft", "label") => Some("Required human-readable label for the grammar"),
        ("path draft", "by") => Some("Decision IRI authorizing the corresponding --omit"),
        ("path draft", "omit") => Some("Step IRI to omit. Supply one --by per omission, in order"),
        ("path draft", "json") => Some("Print a JSON report with the draft in the turtle field"),
        ("audit quarantine purge", "json") => {
            Some("Report the purge count, time, scope and retained evidence in JSON")
        }
        ("search-index" | "search-index backfill", "batch-size") => {
            Some("Entries per backfill batch (default 500)")
        }
        ("changes", "from") => {
            Some("Exclusive cursor (default 0). Pass next_tx as --from to resume")
        }
        ("changes", "limit") => {
            Some("Whole transactions per page (default 100, clamped to 1..=10000)")
        }
        ("audit", "from") => Some("Base Git revision for the audit"),
        ("audit", "to") => Some("Tip Git revision for the audit"),
        ("migrate-vectors", "from") => Some("Source vector backend"),
        ("migrate-vectors", "to") => Some("Destination vector backend"),
        ("project", "from") => Some("Start entity IRI for shortest-path projection"),
        ("project", "to") => Some("Destination entity IRI for shortest-path projection"),
        ("share", "project") => Some("Export this repository's project graph to .quipu/graph"),
        ("share", "require-profile") => Some(
            "Exact recipient shapes registry reference to require; needs --require-profile-sha256",
        ),
        ("share", "require-profile-sha256") => Some(
            "Lowercase sha256:<64 hex> of the reviewed profile Turtle bytes; needs --require-profile",
        ),
        ("prime", "full") => Some("Print the full agent primer"),
        ("databook export", "id") => Some("DataBook IRI written to its frontmatter"),
        ("databook export", "title") => Some("DataBook title written to its frontmatter"),
        ("databook export", "version") => Some("DataBook version, 1.0.0 when omitted"),
        ("databook export", "timestamp") => {
            Some("Creation time recorded in the DataBook's provenance")
        }
        ("databook export", "with-shapes") => Some("Also export the loaded SHACL shapes"),
        ("databook import", "with-shapes") => Some("Also load the DataBook's SHACL shape blocks"),
        ("align export", "license") => Some("License IRI for the mapping set; required"),
        ("align export", "prefix") => Some("Extra CURIE prefix as name=<namespace>; repeatable"),
        ("align export", "author-prefix") => {
            Some("Declared prefix that turns a bare reviewer into an author_id")
        }
        ("propose plan", "format") => Some("Plan output format: text or json"),
        ("propose plan", "risk-threshold") => {
            Some("Fail the plan above this 0-100 risk score (default: the deployment threshold)")
        }
        ("propose accept", "risk-threshold") => Some(
            "Refuse acceptance above this 0-100 risk score (default: the deployment threshold)",
        ),
        ("propose accept", "accept-risk") => {
            Some("Accept despite a plan over the risk threshold; requires --reason")
        }
        ("propose accept", "reason") => {
            Some("Why an over-threshold plan is accepted; recorded with the decision")
        }
        ("merge" | "fork promote", "propose") => {
            Some("With --emit-decisions only: also fill a proposal per row; refused alone")
        }
        ("merge" | "fork promote", "dry-run") => {
            Some("With --decisions only: preview applying the decisions; refused alone")
        }
        ("merge" | "fork promote", "reviewer") => {
            Some("With --decisions only: identity reviewing the decided rows")
        }
        ("merge", "slot-scoped") => {
            Some("With --emit-decisions only: emit slot-scoped (v3) decision rows; refused alone")
        }
        ("fork promote", "actor") => {
            Some("With --decisions only: actor recorded in the promotion's provenance")
        }
        _ => common(name),
    }
}

fn common(name: &str) -> Option<&'static str> {
    Some(match name {
        "actor" => "Actor recorded in operation provenance",
        "after" => "Resume after this cursor",
        "age-seconds" => "Minimum notification age in seconds",
        "agent" => "Agent identifier for the binding",
        "algorithm" => "Graph projection algorithm",
        "alignments" => "Reviewed SSSOM/RDF alignment file to carry",
        "all" => "Allow an unscoped purge. Graph and age filters still apply",
        "all-graphs" => "Search all permitted graphs explicitly",
        "allow-missing-embedding-recipe" => "Allow a pack without the embedding provider recipe",
        "allow-write" => "Grant write permission to the attested binding",
        "alpha" => "Hybrid search semantic/keyword weighting",
        "anchor" => "Entity IRI anchoring graph-aware search",
        "anchor-mode" => "How the anchor affects candidate selection",
        "as" => "IRI under which to import the graph",
        "attest" => "Attach a signed agent attestation",
        "attest-agent" => "Attested agent identifier",
        "attest-introducer" => "Attestation introducer identifier",
        "attest-issued-at" => "Attestation issue time as Unix seconds",
        "attest-key" => "Ed25519 attestation signing key file",
        "attest-nonce" => "Unique attestation nonce",
        "attest-session" => "Attested session identifier",
        "attest-ttl" => "Attestation lifetime in seconds",
        "attests" => "IRI of the object being attested",
        "author" => "Author identifier on the signed statement",
        "authority" => "Authority identifier for the operation",
        "base-iri" => "Base IRI for relative RDF references",
        "base-ns" => "Base namespace for episode entities",
        "batch-size" => "Number of entries per indexing batch",
        "before" => "Purge entries older than this timestamp. Overrides --older-than",
        "bin-dir" => "Directory containing the CLI alias",
        "bind" => "MCP HTTP listen address",
        "blank-node-scope" => "Blank-node identity scope for this import",
        "bootstrap-only" => "Bootstrap a follower and exit without polling",
        "brief" => "Print the short agent primer",
        "by" => "Identity recording a resolution",
        "capture" => "Change-feed row capture mode",
        "check" => "Check the alias without installing it",
        "choose" => "Conflict side to choose",
        "chunk" => "Maximum triples per ingest chunk (default 50000)",
        "claim" => "ASK query expressing the proposed policy claim",
        "class" => "Policy classification: soft or hard",
        "construct" => "SPARQL CONSTRUCT query selecting the share",
        "cose-key" => "Base64url-encoded COSE public key",
        "credential-id" => "Base64url-encoded WebAuthn credential ID",
        "damping" => "PageRank damping factor",
        "data" => "RDF data file to validate",
        "dead-end" => "Step to mark as a dead end in the drafted path grammar",
        "deadline-ms" => "Acquisition query deadline in milliseconds",
        "decay" => "Search recency decay factor",
        "decided-by" => {
            "Identity recorded as the decider (default cli:$QUIPU_AGENT, else cli:$USER)"
        }
        "decisions" => "Conflict decisions file",
        "declaration" => "Composition declaration file",
        "declare-count" => "Expected triple count (required)",
        "declare-sha256" => "Input SHA-256 digest (required)",
        "delta" => "Refused-delta file for verdict replay",
        "depth" => "Maximum explanation depth",
        "days" => "Public SLO report window in complete UTC days (1-90; default 30)",
        "end" => "Public SLO report end at a past RFC3339 UTC midnight",
        "dest" => "Render output destination",
        "destination" => "Publication destination evaluated by policy",
        "direction" => "Traversal direction for graph-aware search",
        "dry-run" => "Preview the operation without applying it",
        "embed-backfill" => "Enable embedding backfill in the MCP server",
        "emit-decisions" => "Write merge decisions to this file",
        "entailment" => "Query entailment regime",
        "exemplar" => "Source exemplar for a policy draft",
        "expect-repo" => "Expected repository identity in the pack",
        "expected-version" => "Expected version for the compare-and-swap operation",
        "expires-at" => "Expiration time as Unix seconds",
        "explain" => "Include search ranking explanations",
        "fail-on-introduced" => "Exit nonzero when the diff introduces violations",
        "federation" => "Enable configured remote query federation",
        "filters" => "Structured search filters as JSON",
        "force" => "Permit replacement when restoring a store",
        "independent-recovery" => "Accept a non-exclusive copy of an enforced store",
        "in-place" => "Bind a bare snapshot on Linux with --independent-recovery and no --db",
        "fork" => "Named store fork to query",
        "format" => "Output or input format for this operation",
        "from" => "Starting point for this operation",
        "from-backup" => {
            "Backup file of the primary to create a new follower from. Needs --receipt"
        }
        "from-tx" => "First transaction in the selected interval",
        "frozen" => "List only frozen graphs",
        "full" => "Include the full store or full primer, as applicable",
        "fusion" => "Search result fusion strategy",
        "graph" => "Explicit graph IRI for this operation",
        "graph-a" => "First graph in the alignment pair",
        "graph-b" => "Second graph in the alignment pair",
        "graphs" => "Explicit graph selection for search",
        "group" => "Group identifier for the operation",
        "group-id" => "Select facts belonging to this group",
        "harness" => "Agent harness: claude or codex",
        "head-sha" => "Expected repository head commit",
        "history" => "Check the pendant merge history",
        "hops" => "Maximum traversal hops",
        "hubs" => "Number of hubs in the report",
        "input" => "Input file for this operation",
        "into" => "Target store for unpacking",
        "introducer" => "Identifier of the binding introducer",
        "issued-at" => "Issue time as Unix seconds",
        "json" => "Print machine-readable JSON",
        "kind" => "Index or graph kind to select",
        "label" => "Human-readable label for the draft",
        "last-txs" => "Number of recent transactions to evaluate",
        "layer" => "Policy enforcement layer",
        "layout" => "Render layout",
        "limit" => "Maximum number of results",
        "list" => "List registered items",
        "max-hops" => "Maximum graph-search traversal hops",
        "max-iters" => "Maximum algorithm iterations",
        "max-txs" => "Maximum transactions to evaluate",
        "max-vm-steps" => "Maximum SPARQL virtual-machine steps",
        "mcp-token-file" => "File containing the MCP authentication token",
        "mode" => "Operation mode",
        "model-id" => "Embedding model identifier",
        "model-version" => "Embedding model version",
        "name" => "Name of the generated object",
        "new-shapes" => "Shapes used to validate the new share",
        "no-queries" => "Omit stored queries from the share",
        "no-shapes" => "Omit shapes from the share",
        "no-st" => "Do not integrate hooks with the crew orchestrator",
        "note" => "Explanatory note recorded with the operation",
        "old-shapes" => "Shapes used to validate the old share",
        "older-than" => "Purge entries older than this many days",
        "omit" => "Trajectory step to omit in a counterfactual",
        "origin" => "WebAuthn origin URL",
        "out" => "Output file",
        "output" => "Output directory for the share",
        "pack-dir" => "Existing pack directory to share",
        "pack-key" => "Composition pack key",
        "page-gap-ms" => "Delay between follower pages in milliseconds",
        "page-txs" => "Transactions per follower page",
        "parent-share" => "Parent share for a delta export",
        "path" => "Output path for rendering",
        "point" => "Policy verification point",
        "pointer-cache" => "Local directory for resolved pack pointers",
        "pointers" => "TOML file declaring external graph pointers",
        "pop-signature" => "Proof-of-possession signature",
        "predicate" => "Predicate IRI used to filter facts or edges",
        "primary" => "Primary server URL to follow",
        "primary-url" => "Primary server URL used by a read-only MCP follower",
        "project" => "Use this repository's project graph or project-local hooks",
        "propose" => "Produce a merge proposal without applying it",
        "proposer" => "Identity submitting the schema-change proposal",
        "public-key" => "Verifier public key",
        "queries" => "Stored queries to include",
        "query" => "Query used for rendering",
        "query-namespace" => "Namespace for imported stored queries",
        "questions" => "Number of suggested questions in the report",
        "public" => "Read public operational SLO history without opening the graph",
        "prometheus" => "Prometheus base URL for a public SLO report (no credentials in URL)",
        "rationale" => "Reason recorded with the schema-change proposal",
        "reactive" => "Use the reactive reasoner",
        "read-only" => "Serve MCP in read-only mode",
        "reason" => "Reason recorded for the operation",
        "receipt" => "Receipt of the backup named by --from-backup",
        "remove" => "Calculate the impact of removing the entity",
        "replace-queries" => "Replace imported query definitions on name conflicts",
        "repo" => "Repository identity or source root for this operation",
        "repo-remote" => "Repository remote used to resolve a pointer",
        "repo-sha" => "Repository commit recorded in pack provenance",
        "report" => "Print the validation diff report",
        "require-v2" => "Require version 2 attestations",
        "reviewer" => "Identity reviewing the merge",
        "revoke-tombstone" => "Tombstone triple to revoke in the composition",
        "rollback" => "Restore the previous CURRENT composition snapshot",
        "route" => "Notification route for pending imports",
        "rp-id" => "WebAuthn relying-party ID",
        "rrf-k" => "Reciprocal-rank fusion constant",
        "rules" => "Rule set to load or evaluate",
        "scheme" => "Signature scheme",
        "section" => "Agent primer section to print",
        "seed" => "Seed entity for graph projection",
        "server" => "Render service URL",
        "session" => "Session identifier on the statement",
        "set-id" => "Identifier for the proposed alignment set",
        "shapes" => "Shapes used for validation or packaging",
        "shapes-from" => "Pack supplying the composition shapes",
        "since" => "Starting share or transaction for incremental output",
        "slot-scoped" => "Restrict the merge to selected slots",
        "source" => "Source identifier recorded in provenance",
        "source-store-id" => "Identity of the source store being acquired",
        "space" => "Namespace space recorded in pack metadata",
        "static" => "Print the embedded primer without live context",
        "status" => "Status to record or filter",
        "structured-query" => "Structured search query as JSON",
        "surprises" => "Number of surprising relationships in the report",
        "targets" => "Target class IRI for the policy",
        "template" => "Render template",
        "timestamp" => "Valid-time timestamp for the operation",
        "to" => "Ending point for this operation",
        "to-tx" => "Last transaction in the selected interval",
        "tolerance" => "Convergence tolerance for the algorithm",
        "trigger" => "Trigger identifier",
        "turtle" => "Include a human-readable Turtle export",
        "tx" => "Historical transaction to read",
        "type" => "Entity type IRI to select",
        "use-pointer" => "Pointer to use in the composition",
        "valid-at" => "Valid-time instant to query",
        "value" => "Explicit value for a conflict resolution",
        "verdict" => "Verdict identifier to inspect",
        "verifier" => "Verifier identifier for a signed statement",
        "verify" => "Pack file to verify without creating a new pack",
        "version" => "Version recorded in pack metadata",
        "via" => "Predicate or path used for traversal",
        "with-vectors" => "Include embedding vectors in the pack",
        "yupana" => "Yupana executable used for the audit",
        _ => return None,
    })
}

/// Pilot flags, from each verb's exact allow-list in `src/cli_pilot*.rs`.
fn pilot_option(path: &str, name: &str) -> Option<&'static str> {
    Some(match (path, name) {
        (_, "execute") => "Write; without it the verb is a read-only dry run",
        ("pilot enroll", "db") => "Store file to enroll",
        (_, "db") => "Legacy store file",
        ("pilot fence", "verify") => "Verify the existing fence read-only instead of writing one",
        (
            "pilot set-prepare" | "pilot set-reverse" | "pilot set-admit" | "pilot set-move",
            "graph",
        ) => "Exact member graph IRI",
        (_, "graph") => "Exact routed graph IRI",
        (_, "revision") => "Catalog revision the fence or reversal is bound to",
        (_, "generation") => "Owner generation the fence or reversal is bound to",
        (_, "tag") => "Snapshot tag, written snapshot:KEY",
        ("pilot export-slice", "out") => "New slice file; an existing file is never overwritten",
        (_, "owner-file") => "Owner store file",
        ("pilot import-slice", "in") => "Slice file written by export-slice",
        ("pilot import-slice", "into") => {
            "Graph IRI to land the slice in; given together with --legacy-db"
        }
        (_, "legacy-db") => "Legacy store file",
        (_, "at") => "RFC 3339 transaction timestamp",
        ("pilot catalog", "validate") => "Catalog file to validate read-only",
        ("pilot catalog", "write") => "New catalog file to write; never overwritten",
        ("pilot catalog", "from") => "Catalog JSON input for --write",
        ("pilot set-status", "graph-set") => {
            "Optional planning catalog; refuses when the recorded set changed"
        }
        ("pilot set-reverse", "graph-set") => "Current graph-set catalog",
        (_, "graph-set") => "Graph-set planning catalog",
        ("pilot set-retire", "catalog") => {
            "Live catalog with --set-journal, original routed plan with --legacy-db"
        }
        ("pilot set-retire", "next-catalog") => "Successor after reverse",
        ("pilot set-activate", "catalog") => "Original routed graph-set plan",
        ("pilot set-write", "catalog") => "Original routed graph-set plan",
        ("pilot set-activate", "next-catalog") => "Published successor after reverse",
        ("pilot set-write", "next-catalog") => "Published successor after reverse",
        ("pilot set-retire", "journal") => "Protected owner enrollment journal",
        ("pilot set-activate", "journal") => "Protected owner enrollment journal",
        ("pilot set-write", "journal") => "Protected owner enrollment journal",
        ("pilot set-write", "authority") => "File containing the expected ownership tuple",
        ("pilot set-write", "subject") => "Existing subject IRI",
        ("pilot set-write", "predicate") => "Existing predicate IRI",
        ("pilot set-write", "value") => "String literal to assert",
        (_, "catalog") => "Live graph catalog file",
        (_, "next-catalog") => "Next graph catalog file",
        ("pilot set-recover", "resume") => {
            "First flag, followed by set-admit, set-cutover, set-move, set-reverse or set-retire and its flags"
        }
        (_, "set-journal") => "Graph-set journal file",
        (_, "journal") => "Journal file",
        (_, "publish-catalog") => "Catalog file published at cutover",
        (_, "legacy-inventory") => "Legacy inventory file",
        (_, "owner-inventory") => "Owner inventory file",
        (_, "members") => "Member list file",
        (_, "compact-vectors") => {
            "Refuse an owner file without the mirror that [quipu.search] compact_vectors = true needs"
        }
        (_, "witness-config") => "Witness configuration file; credentials live in its 0600 file",
        (_, "legacy-witness-config") => "Legacy witness configuration file",
        (_, "owner-witness-config") => "Owner witness configuration file",
        (_, "identity-registry") => "Credential registry that verifies the principals",
        (_, "unit") => "Enrollment unit; full-store",
        (_, "principal") => "Owner principal to enroll",
        (_, "root-principal") => "Root principal authorizing retirement",
        (_, "operator") => "Operator principal performing retirement",
        (_, "abort") => "Abort the interrupted prepare instead of completing it",
        ("pilot read-policy", "file") => "Absolute policy file in a private owner directory",
        ("pilot read-policy", "owner") => "Owner IRI the policy belongs to",
        ("pilot read-policy", "grant-file") => "Protected absolute 0600 read-grant JSON file",
        ("pilot read-policy", "source") => "Provenance source recorded with the grant",
        _ => return None,
    })
}
