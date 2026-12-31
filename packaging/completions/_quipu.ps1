
using namespace System.Management.Automation
using namespace System.Management.Automation.Language

Register-ArgumentCompleter -Native -CommandName 'quipu' -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)

    $commandElements = $commandAst.CommandElements
    $command = @(
        'quipu'
        for ($i = 1; $i -lt $commandElements.Count; $i++) {
            $element = $commandElements[$i]
            if ($element -isnot [StringConstantExpressionAst] -or
                $element.StringConstantType -ne [StringConstantType]::BareWord -or
                $element.Value.StartsWith('-') -or
                $element.Value -eq $wordToComplete) {
                break
        }
        $element.Value
    }) -join ';'

    $completions = @(switch ($command) {
        'quipu' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help (see more with ''--help'')')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help (see more with ''--help'')')
            [CompletionResult]::new('fluent', 'fluent', [CompletionResultType]::ParameterValue, 'Append fluent observations or read current values over authenticated HTTP')
            [CompletionResult]::new('competency', 'competency', [CompletionResultType]::ParameterValue, 'Inspect pendant competency contracts without opening a store')
            [CompletionResult]::new('store', 'store', [CompletionResultType]::ParameterValue, 'Inspect native ownership, or explicitly adopt or restore a disk store')
            [CompletionResult]::new('version', 'version', [CompletionResultType]::ParameterValue, 'Print the version and source commit')
            [CompletionResult]::new('install-alias', 'install-alias', [CompletionResultType]::ParameterValue, 'Add the qp alias beside the quipu binary')
            [CompletionResult]::new('knot', 'knot', [CompletionResultType]::ParameterValue, 'Assert Turtle facts, validated against loaded shapes')
            [CompletionResult]::new('load', 'load', [CompletionResultType]::ParameterValue, 'Assert Turtle facts (alias of knot), or load a project bundle directory')
            [CompletionResult]::new('ingest', 'ingest', [CompletionResultType]::ParameterValue, 'Bulk-load an N-Triples, Turtle or N-Quads file into one graph with declared count and digest')
            [CompletionResult]::new('read', 'read', [CompletionResultType]::ParameterValue, 'Run a SPARQL query, optionally as of a valid time or transaction')
            [CompletionResult]::new('query', 'query', [CompletionResultType]::ParameterValue, 'Run a SPARQL query (alias of read)')
            [CompletionResult]::new('rule-query', 'rule-query', [CompletionResultType]::ParameterValue, 'Read typed ROOT support and the admitted judgment for a rule request')
            [CompletionResult]::new('cord', 'cord', [CompletionResultType]::ParameterValue, 'List entities, optionally of one type')
            [CompletionResult]::new('unravel', 'unravel', [CompletionResultType]::ParameterValue, 'Show facts as they were at a transaction or valid time')
            [CompletionResult]::new('impact', 'impact', [CompletionResultType]::ParameterValue, 'Walk what depends on an entity, optionally after a speculative removal')
            [CompletionResult]::new('explain', 'explain', [CompletionResultType]::ParameterValue, 'Trace a derived fact back to its premises')
            [CompletionResult]::new('project', 'project', [CompletionResultType]::ParameterValue, 'Project the graph and run a graph algorithm such as PageRank')
            [CompletionResult]::new('report', 'report', [CompletionResultType]::ParameterValue, 'Report graph hubs and questions, or public operational SLO history')
            [CompletionResult]::new('reason', 'reason', [CompletionResultType]::ParameterValue, 'Run Datalog rules to a fixpoint and persist the derivations')
            [CompletionResult]::new('demotions', 'demotions', [CompletionResultType]::ParameterValue, 'Read preserved unsupported demotions without materializing a closure')
            [CompletionResult]::new('episode', 'episode', [CompletionResultType]::ParameterValue, 'Ingest a structured episode of nodes and edges from JSON')
            [CompletionResult]::new('retract', 'retract', [CompletionResultType]::ParameterValue, 'Retract an entity''s facts, optionally one predicate; history is kept')
            [CompletionResult]::new('shapes', 'shapes', [CompletionResultType]::ParameterValue, 'Load, list or remove the SHACL shapes that guard writes')
            [CompletionResult]::new('namespaces', 'namespaces', [CompletionResultType]::ParameterValue, 'List, apply or conditionally remove owner namespace policy')
            [CompletionResult]::new('entity-ref', 'entity-ref', [CompletionResultType]::ParameterValue, 'Mint or resolve stable entity references')
            [CompletionResult]::new('ontology', 'ontology', [CompletionResultType]::ParameterValue, 'Load, list or remove OWL ontologies (owl feature)')
            [CompletionResult]::new('validate', 'validate', [CompletionResultType]::ParameterValue, 'Validate a data file against a shapes file without writing')
            [CompletionResult]::new('repl', 'repl', [CompletionResultType]::ParameterValue, 'Open an interactive SPARQL prompt')
            [CompletionResult]::new('export', 'export', [CompletionResultType]::ParameterValue, 'Export RDF from ROOT, one graph, a provenance group or a CONSTRUCT query')
            [CompletionResult]::new('databook', 'databook', [CompletionResultType]::ParameterValue, 'Export a graph as a DataBook, or import a DataBook''s graph data')
            [CompletionResult]::new('render', 'render', [CompletionResultType]::ParameterValue, 'Render graph data into files in an owned directory')
            [CompletionResult]::new('stats', 'stats', [CompletionResultType]::ParameterValue, 'Show store statistics')
            [CompletionResult]::new('prime', 'prime', [CompletionResultType]::ParameterValue, 'Print the agent primer and a bounded, read-only summary of the store')
            [CompletionResult]::new('search', 'search', [CompletionResultType]::ParameterValue, 'Search entities by keyword, vector or hybrid ranking')
            [CompletionResult]::new('model', 'model', [CompletionResultType]::ParameterValue, 'Manage the pinned default embedding model')
            [CompletionResult]::new('search-index', 'search-index', [CompletionResultType]::ParameterValue, 'Report, backfill or drop a search index. Use explicit status with --kind')
            [CompletionResult]::new('doctor', 'doctor', [CompletionResultType]::ParameterValue, 'Report graph-label drift or search backend readiness')
            [CompletionResult]::new('pack', 'pack', [CompletionResultType]::ParameterValue, 'Export a graph, or the whole store, as a pack; or verify a pack')
            [CompletionResult]::new('unpack', 'unpack', [CompletionResultType]::ParameterValue, 'Merge a published pack into a local graph')
            [CompletionResult]::new('restore', 'restore', [CompletionResultType]::ParameterValue, 'Replace the store with a full pack, binary or text')
            [CompletionResult]::new('share', 'share', [CompletionResultType]::ParameterValue, 'Write a portable share of a graph, scope or project')
            [CompletionResult]::new('status', 'status', [CompletionResultType]::ParameterValue, 'Report how a share has diverged from this store')
            [CompletionResult]::new('merge', 'merge', [CompletionResultType]::ParameterValue, 'Merge a share back into ROOT, with reviewable conflict decisions')
            [CompletionResult]::new('import', 'import', [CompletionResultType]::ParameterValue, 'Verify a share into quarantine, then promote or review it')
            [CompletionResult]::new('compose', 'compose', [CompletionResultType]::ParameterValue, 'Compose verified packs into a named inspection dataset')
            [CompletionResult]::new('changes', 'changes', [CompletionResultType]::ParameterValue, 'Read whole transaction change pages from the change feed')
            [CompletionResult]::new('follow', 'follow', [CompletionResultType]::ParameterValue, 'Keep this database a read-only follower of a primary server')
            [CompletionResult]::new('asof-rdf', 'asof-rdf', [CompletionResultType]::ParameterValue, 'Convert one retained as-of share into bounded coherent RDF chunks offline')
            [CompletionResult]::new('acquire', 'acquire', [CompletionResultType]::ParameterValue, 'Measure the bounded scope of a direct-main graph acquisition')
            [CompletionResult]::new('migrate-vectors', 'migrate-vectors', [CompletionResultType]::ParameterValue, 'Move stored vectors between backends (lancedb feature)')
            [CompletionResult]::new('git-mergetool', 'git-mergetool', [CompletionResultType]::ParameterValue, 'Interactively resolve a pendant or declared DataBook using the standard merge layout')
            [CompletionResult]::new('git-merge', 'git-merge', [CompletionResultType]::ParameterValue, 'Merge pendants from Git snapshots and stop before committing')
            [CompletionResult]::new('merge-driver', 'merge-driver', [CompletionResultType]::ParameterValue, 'Low-level Git merge driver for pendant files')
            [CompletionResult]::new('databook-merge-driver', 'databook-merge-driver', [CompletionResultType]::ParameterValue, 'Low-level Git merge driver for declared DataBook files')
            [CompletionResult]::new('databook-check', 'databook-check', [CompletionResultType]::ParameterValue, 'Verify an immutable DataBook merge result and its decisions')
            [CompletionResult]::new('pendant-resolve', 'pendant-resolve', [CompletionResultType]::ParameterValue, 'Record a resolution choice for one pendant merge conflict')
            [CompletionResult]::new('pendant-check', 'pendant-check', [CompletionResultType]::ParameterValue, 'Check a pendant merge result in CI without a merge driver')
            [CompletionResult]::new('diff-textconv', 'diff-textconv', [CompletionResultType]::ParameterValue, 'Render a pack with labels for git diff textconv')
            [CompletionResult]::new('mcp', 'mcp', [CompletionResultType]::ParameterValue, 'Serve the MCP tools over stdio through the sibling quipu-server')
            [CompletionResult]::new('hook', 'hook', [CompletionResultType]::ParameterValue, 'Run a harness hook such as session capture')
            [CompletionResult]::new('hooks', 'hooks', [CompletionResultType]::ParameterValue, 'Bundle, install, uninstall or check quipu''s Claude Code and Codex hooks')
            [CompletionResult]::new('policy', 'policy', [CompletionResultType]::ParameterValue, 'Draft an advisory policy from an exemplar, or backtest one')
            [CompletionResult]::new('gate', 'gate', [CompletionResultType]::ParameterValue, 'Judge a candidate policy set over recorded history without writing')
            [CompletionResult]::new('path', 'path', [CompletionResultType]::ParameterValue, 'Golden-path analysis: provenance cone, backtest and draft')
            [CompletionResult]::new('align', 'align', [CompletionResultType]::ParameterValue, 'Propose, decide and apply cross-graph alignments')
            [CompletionResult]::new('propose', 'propose', [CompletionResultType]::ParameterValue, 'List, submit, plan, accept or reject schema change proposals')
            [CompletionResult]::new('attest', 'attest', [CompletionResultType]::ParameterValue, 'Register and manage attested session bindings')
            [CompletionResult]::new('signer', 'signer', [CompletionResultType]::ParameterValue, 'Enroll and manage hardware signers for attested writes')
            [CompletionResult]::new('deck', 'deck', [CompletionResultType]::ParameterValue, 'Configure and enroll the Decision Deck')
            [CompletionResult]::new('trust-root', 'trust-root', [CompletionResultType]::ParameterValue, 'Enroll the first human key of the root of trust')
            [CompletionResult]::new('graph', 'graph', [CompletionResultType]::ParameterValue, 'Create, label, list, import, freeze and thaw named graphs and overlays')
            [CompletionResult]::new('db', 'db', [CompletionResultType]::ParameterValue, 'Respace, attach or migrate the store file')
            [CompletionResult]::new('events', 'events', [CompletionResultType]::ParameterValue, 'Read store event records such as refusals')
            [CompletionResult]::new('mini', 'mini', [CompletionResultType]::ParameterValue, 'Owner-bound local mini lifecycle with one JSON result; no database override')
            [CompletionResult]::new('fork', 'fork', [CompletionResultType]::ParameterValue, 'Create, list, diff, drop or promote named forks of ROOT')
            [CompletionResult]::new('audit', 'audit', [CompletionResultType]::ParameterValue, 'Check traces, namespaces, replays and quarantine against policy')
            [CompletionResult]::new('pilot', 'pilot', [CompletionResultType]::ParameterValue, 'File-level operator verbs for the per-graph ingest pilot; dry run unless --execute')
            break
        }
        'quipu;fluent' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('append', 'append', [CompletionResultType]::ParameterValue, 'Append a JSON observation through the native fluent writer')
            [CompletionResult]::new('current', 'current', [CompletionResultType]::ParameterValue, 'Read a fluent snapshot from its exact graph')
            break
        }
        'quipu;fluent;append' {
            [CompletionResult]::new('--server', '--server', [CompletionResultType]::ParameterName, 'HTTP(S) server origin without credentials, query or path')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;fluent;current' {
            [CompletionResult]::new('--server', '--server', [CompletionResultType]::ParameterName, 'HTTP(S) server origin without credentials, query or path')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--fluent', '--fluent', [CompletionResultType]::ParameterName, 'Exact fluent IRI to read')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;competency' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('lint', 'lint', [CompletionResultType]::ParameterValue, 'Validate competency.toml schema and query/command syntax offline; execute nothing')
            break
        }
        'quipu;competency;lint' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;store' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('init', 'init', [CompletionResultType]::ParameterValue, 'Create a writable store in an explicit or home-allocated term space')
            [CompletionResult]::new('status', 'status', [CompletionResultType]::ParameterValue, 'Report inactive or enforced native store ownership without adopting')
            [CompletionResult]::new('adopt', 'adopt', [CompletionResultType]::ParameterValue, 'Bind an existing native store to this host and path with a fresh epoch')
            [CompletionResult]::new('restore', 'restore', [CompletionResultType]::ParameterValue, 'Restore a SQLite snapshot to a new path or recover it in place')
            break
        }
        'quipu;store;init' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--space', '--space', [CompletionResultType]::ParameterName, 'Term space for this new writable store (default 0)')
            [CompletionResult]::new('--home', '--home', [CompletionResultType]::ParameterName, 'Existing home database that reserves the next free term space')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;store;status' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;store;adopt' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;store;restore' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--independent-recovery', '--independent-recovery', [CompletionResultType]::ParameterName, 'Accept a non-exclusive copy of an enforced store')
            [CompletionResult]::new('--in-place', '--in-place', [CompletionResultType]::ParameterName, 'Bind a bare snapshot on Linux with --independent-recovery and no --db')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;version' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;install-alias' {
            [CompletionResult]::new('--bin-dir', '--bin-dir', [CompletionResultType]::ParameterName, 'Directory containing the CLI alias')
            [CompletionResult]::new('--check', '--check', [CompletionResultType]::ParameterName, 'Check the alias without installing it')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;knot' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--shapes', '--shapes', [CompletionResultType]::ParameterName, 'Shapes used for validation or packaging')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Valid-time timestamp for the operation')
            [CompletionResult]::new('--blank-node-scope', '--blank-node-scope', [CompletionResultType]::ParameterName, 'Blank-node identity scope for this import')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;load' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--shapes', '--shapes', [CompletionResultType]::ParameterName, 'Shapes used for validation or packaging')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Valid-time timestamp for the operation')
            [CompletionResult]::new('--blank-node-scope', '--blank-node-scope', [CompletionResultType]::ParameterName, 'Blank-node identity scope for this import')
            [CompletionResult]::new('--destination', '--destination', [CompletionResultType]::ParameterName, 'Publication destination evaluated by policy')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;ingest' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Required destination graph IRI')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Required fixed ISO 8601 timestamp')
            [CompletionResult]::new('--declare-count', '--declare-count', [CompletionResultType]::ParameterName, 'Expected triple count (required)')
            [CompletionResult]::new('--declare-sha256', '--declare-sha256', [CompletionResultType]::ParameterName, 'Input SHA-256 digest (required)')
            [CompletionResult]::new('--format', '--format', [CompletionResultType]::ParameterName, 'Input format: nt (default), ttl or nq')
            [CompletionResult]::new('--chunk', '--chunk', [CompletionResultType]::ParameterName, 'Maximum triples per ingest chunk (default 50000)')
            [CompletionResult]::new('--base-iri', '--base-iri', [CompletionResultType]::ParameterName, 'Base IRI for relative RDF references')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--source', '--source', [CompletionResultType]::ParameterName, 'Source identifier recorded in provenance')
            [CompletionResult]::new('--blank-node-scope', '--blank-node-scope', [CompletionResultType]::ParameterName, 'Blank-node identity scope for this import')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;read' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--valid-at', '--valid-at', [CompletionResultType]::ParameterName, 'Valid-time instant to query')
            [CompletionResult]::new('--tx', '--tx', [CompletionResultType]::ParameterName, 'Historical transaction to read')
            [CompletionResult]::new('--fork', '--fork', [CompletionResultType]::ParameterName, 'Named store fork to query')
            [CompletionResult]::new('--entailment', '--entailment', [CompletionResultType]::ParameterName, 'Query entailment regime')
            [CompletionResult]::new('--federation', '--federation', [CompletionResultType]::ParameterName, 'Enable configured remote query federation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;query' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--valid-at', '--valid-at', [CompletionResultType]::ParameterName, 'Valid-time instant to query')
            [CompletionResult]::new('--tx', '--tx', [CompletionResultType]::ParameterName, 'Historical transaction to read')
            [CompletionResult]::new('--fork', '--fork', [CompletionResultType]::ParameterName, 'Named store fork to query')
            [CompletionResult]::new('--entailment', '--entailment', [CompletionResultType]::ParameterName, 'Query entailment regime')
            [CompletionResult]::new('--federation', '--federation', [CompletionResultType]::ParameterName, 'Enable configured remote query federation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;rule-query' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;cord' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--type', '--type', [CompletionResultType]::ParameterName, 'Entity type IRI to select')
            [CompletionResult]::new('--limit', '--limit', [CompletionResultType]::ParameterName, 'Maximum number of results')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;unravel' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--tx', '--tx', [CompletionResultType]::ParameterName, 'Historical transaction to read')
            [CompletionResult]::new('--valid-at', '--valid-at', [CompletionResultType]::ParameterName, 'Valid-time instant to query')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;impact' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--hops', '--hops', [CompletionResultType]::ParameterName, 'Maximum traversal hops')
            [CompletionResult]::new('--predicate', '--predicate', [CompletionResultType]::ParameterName, 'Predicate IRI used to filter facts or edges')
            [CompletionResult]::new('--remove', '--remove', [CompletionResultType]::ParameterName, 'Calculate the impact of removing the entity')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;explain' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--depth', '--depth', [CompletionResultType]::ParameterName, 'Maximum explanation depth')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;project' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--algorithm', '--algorithm', [CompletionResultType]::ParameterName, 'Graph projection algorithm')
            [CompletionResult]::new('--type', '--type', [CompletionResultType]::ParameterName, 'Entity type IRI to select')
            [CompletionResult]::new('--predicate', '--predicate', [CompletionResultType]::ParameterName, 'Predicate IRI used to filter facts or edges')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--limit', '--limit', [CompletionResultType]::ParameterName, 'Maximum number of results')
            [CompletionResult]::new('--damping', '--damping', [CompletionResultType]::ParameterName, 'PageRank damping factor')
            [CompletionResult]::new('--max-iters', '--max-iters', [CompletionResultType]::ParameterName, 'Maximum algorithm iterations')
            [CompletionResult]::new('--tolerance', '--tolerance', [CompletionResultType]::ParameterName, 'Convergence tolerance for the algorithm')
            [CompletionResult]::new('--from', '--from', [CompletionResultType]::ParameterName, 'Start entity IRI for shortest-path projection')
            [CompletionResult]::new('--to', '--to', [CompletionResultType]::ParameterName, 'Destination entity IRI for shortest-path projection')
            [CompletionResult]::new('--seed', '--seed', [CompletionResultType]::ParameterName, 'Seed entity for graph projection')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;report' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--type', '--type', [CompletionResultType]::ParameterName, 'Entity type IRI to select')
            [CompletionResult]::new('--predicate', '--predicate', [CompletionResultType]::ParameterName, 'Predicate IRI used to filter facts or edges')
            [CompletionResult]::new('--hubs', '--hubs', [CompletionResultType]::ParameterName, 'Number of hubs in the report')
            [CompletionResult]::new('--surprises', '--surprises', [CompletionResultType]::ParameterName, 'Number of surprising relationships in the report')
            [CompletionResult]::new('--questions', '--questions', [CompletionResultType]::ParameterName, 'Number of suggested questions in the report')
            [CompletionResult]::new('--prometheus', '--prometheus', [CompletionResultType]::ParameterName, 'Prometheus base URL for a public SLO report (no credentials in URL)')
            [CompletionResult]::new('--days', '--days', [CompletionResultType]::ParameterName, 'Public SLO report window in complete UTC days (1-90; default 30)')
            [CompletionResult]::new('--end', '--end', [CompletionResultType]::ParameterName, 'Public SLO report end at a past RFC3339 UTC midnight')
            [CompletionResult]::new('--public', '--public', [CompletionResultType]::ParameterName, 'Read public operational SLO history without opening the graph')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;reason' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--rules', '--rules', [CompletionResultType]::ParameterName, 'Rule set to load or evaluate')
            [CompletionResult]::new('--reactive', '--reactive', [CompletionResultType]::ParameterName, 'Use the reactive reasoner')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;demotions' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;episode' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--base-ns', '--base-ns', [CompletionResultType]::ParameterName, 'Base namespace for episode entities')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Valid-time timestamp for the operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;retract' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--predicate', '--predicate', [CompletionResultType]::ParameterName, 'Predicate IRI used to filter facts or edges')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Valid-time timestamp for the operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;shapes' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('list', 'list', [CompletionResultType]::ParameterValue, 'List the loaded SHACL shapes')
            [CompletionResult]::new('load', 'load', [CompletionResultType]::ParameterValue, 'Load a named SHACL shapes file; later writes are validated against it')
            [CompletionResult]::new('remove', 'remove', [CompletionResultType]::ParameterValue, 'Remove a named shapes file')
            break
        }
        'quipu;shapes;list' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;shapes;load' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;shapes;remove' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;namespaces' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('list', 'list', [CompletionResultType]::ParameterValue, 'List the effective owner namespace registry and predecessor hash')
            [CompletionResult]::new('apply', 'apply', [CompletionResultType]::ParameterValue, 'Apply the configured owner namespace registry to the store')
            [CompletionResult]::new('remove', 'remove', [CompletionResultType]::ParameterValue, 'Conditionally retract an exact unused owner-local namespace declaration')
            [CompletionResult]::new('apply-if', 'apply-if', [CompletionResultType]::ParameterValue, 'Conditionally apply an exact configured owner-local namespace declaration')
            break
        }
        'quipu;namespaces;list' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;namespaces;apply' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;namespaces;remove' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;namespaces;apply-if' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;entity-ref' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('mint', 'mint', [CompletionResultType]::ParameterValue, 'Mint a typed stable entity reference from a JSON request')
            [CompletionResult]::new('resolve', 'resolve', [CompletionResultType]::ParameterValue, 'Resolve a stable entity reference from a JSON request')
            [CompletionResult]::new('verify', 'verify', [CompletionResultType]::ParameterValue, 'Verify a current key IRI against its local key triples')
            break
        }
        'quipu;entity-ref;mint' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;entity-ref;resolve' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;entity-ref;verify' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;ontology' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('list', 'list', [CompletionResultType]::ParameterValue, 'List loaded OWL ontologies')
            [CompletionResult]::new('load', 'load', [CompletionResultType]::ParameterValue, 'Load an OWL ontology and materialize its entailments')
            [CompletionResult]::new('remove', 'remove', [CompletionResultType]::ParameterValue, 'Remove a loaded OWL ontology')
            break
        }
        'quipu;ontology;list' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;ontology;load' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;ontology;remove' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;validate' {
            [CompletionResult]::new('--shapes', '--shapes', [CompletionResultType]::ParameterName, 'Shapes used for validation or packaging')
            [CompletionResult]::new('--data', '--data', [CompletionResultType]::ParameterName, 'RDF data file to validate')
            [CompletionResult]::new('--format', '--format', [CompletionResultType]::ParameterName, 'Output or input format for this operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;repl' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;export' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--group-id', '--group-id', [CompletionResultType]::ParameterName, 'Select facts belonging to this group')
            [CompletionResult]::new('--construct', '--construct', [CompletionResultType]::ParameterName, 'SPARQL CONSTRUCT query selecting the share')
            [CompletionResult]::new('--format', '--format', [CompletionResultType]::ParameterName, 'Output or input format for this operation')
            [CompletionResult]::new('--read-only', '--read-only', [CompletionResultType]::ParameterName, 'Export a cold local snapshot without writes; refuses sidecars and attachments')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;databook' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('export', 'export', [CompletionResultType]::ParameterValue, 'Write one graph, current or as of a past point, as a DataBook')
            [CompletionResult]::new('import', 'import', [CompletionResultType]::ParameterValue, 'Load a DataBook''s graph blocks in one write; never runs its queries')
            break
        }
        'quipu;databook;export' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--tx', '--tx', [CompletionResultType]::ParameterName, 'Historical transaction to read')
            [CompletionResult]::new('--valid-at', '--valid-at', [CompletionResultType]::ParameterName, 'Valid-time instant to query')
            [CompletionResult]::new('--id', '--id', [CompletionResultType]::ParameterName, 'DataBook IRI written to its frontmatter')
            [CompletionResult]::new('--title', '--title', [CompletionResultType]::ParameterName, 'DataBook title written to its frontmatter')
            [CompletionResult]::new('--version', '--version', [CompletionResultType]::ParameterName, 'DataBook version, 1.0.0 when omitted')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Creation time recorded in the DataBook''s provenance')
            [CompletionResult]::new('--out', '--out', [CompletionResultType]::ParameterName, 'Output file')
            [CompletionResult]::new('--with-shapes', '--with-shapes', [CompletionResultType]::ParameterName, 'Also export the loaded SHACL shapes')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;databook;import' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Valid-time timestamp for the operation')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--source', '--source', [CompletionResultType]::ParameterName, 'Source identifier recorded in provenance')
            [CompletionResult]::new('--with-shapes', '--with-shapes', [CompletionResultType]::ParameterName, 'Also load the DataBook''s SHACL shape blocks')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;render' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--dest', '--dest', [CompletionResultType]::ParameterName, 'Render output destination')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--valid-at', '--valid-at', [CompletionResultType]::ParameterName, 'Valid-time instant to query')
            [CompletionResult]::new('--server', '--server', [CompletionResultType]::ParameterName, 'Render service URL')
            [CompletionResult]::new('--query', '--query', [CompletionResultType]::ParameterName, 'Query used for rendering')
            [CompletionResult]::new('--template', '--template', [CompletionResultType]::ParameterName, 'Render template')
            [CompletionResult]::new('--layout', '--layout', [CompletionResultType]::ParameterName, 'Render layout')
            [CompletionResult]::new('--path', '--path', [CompletionResultType]::ParameterName, 'Relative output path template')
            [CompletionResult]::new('--dry-run', '--dry-run', [CompletionResultType]::ParameterName, 'Preview the operation without applying it')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;stats' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;prime' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--section', '--section', [CompletionResultType]::ParameterName, 'Agent primer section to print')
            [CompletionResult]::new('--brief', '--brief', [CompletionResultType]::ParameterName, 'Print the short agent primer')
            [CompletionResult]::new('--static', '--static', [CompletionResultType]::ParameterName, 'Print the embedded primer without live context')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;search' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--mode', '--mode', [CompletionResultType]::ParameterName, 'Operation mode')
            [CompletionResult]::new('--limit', '--limit', [CompletionResultType]::ParameterName, 'Maximum number of results')
            [CompletionResult]::new('--alpha', '--alpha', [CompletionResultType]::ParameterName, 'Hybrid search semantic/keyword weighting')
            [CompletionResult]::new('--rrf-k', '--rrf-k', [CompletionResultType]::ParameterName, 'Reciprocal-rank fusion constant')
            [CompletionResult]::new('--decay', '--decay', [CompletionResultType]::ParameterName, 'Search recency decay factor')
            [CompletionResult]::new('--anchor', '--anchor', [CompletionResultType]::ParameterName, 'Entity IRI anchoring graph-aware search')
            [CompletionResult]::new('--anchor-mode', '--anchor-mode', [CompletionResultType]::ParameterName, 'How the anchor affects candidate selection')
            [CompletionResult]::new('--direction', '--direction', [CompletionResultType]::ParameterName, 'Traversal direction for graph-aware search')
            [CompletionResult]::new('--max-hops', '--max-hops', [CompletionResultType]::ParameterName, 'Maximum graph-search traversal hops')
            [CompletionResult]::new('--via', '--via', [CompletionResultType]::ParameterName, 'Predicate or path used for traversal')
            [CompletionResult]::new('--fusion', '--fusion', [CompletionResultType]::ParameterName, 'Search result fusion strategy')
            [CompletionResult]::new('--valid-at', '--valid-at', [CompletionResultType]::ParameterName, 'Valid-time instant to query')
            [CompletionResult]::new('--type', '--type', [CompletionResultType]::ParameterName, 'Entity type IRI to select')
            [CompletionResult]::new('--group', '--group', [CompletionResultType]::ParameterName, 'Group identifier for the operation')
            [CompletionResult]::new('--structured-query', '--structured-query', [CompletionResultType]::ParameterName, 'Structured search query as JSON')
            [CompletionResult]::new('--filters', '--filters', [CompletionResultType]::ParameterName, 'Structured search filters as JSON')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--graphs', '--graphs', [CompletionResultType]::ParameterName, 'Explicit graph selection for search')
            [CompletionResult]::new('--explain', '--explain', [CompletionResultType]::ParameterName, 'Include search ranking explanations')
            [CompletionResult]::new('--all-graphs', '--all-graphs', [CompletionResultType]::ParameterName, 'Search all permitted graphs explicitly')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;model' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('install', 'install', [CompletionResultType]::ParameterValue, 'Download and verify the default embedding model and tokenizer')
            [CompletionResult]::new('backfill', 'backfill', [CompletionResultType]::ParameterValue, 'Embed one bounded batch of existing ROOT subjects')
            break
        }
        'quipu;model;install' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;model;backfill' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--batch-size', '--batch-size', [CompletionResultType]::ParameterName, 'Number of entries per indexing batch')
            [CompletionResult]::new('--after', '--after', [CompletionResultType]::ParameterName, 'Resume after this cursor')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;search-index' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--kind', '--kind', [CompletionResultType]::ParameterName, 'Index or graph kind to select')
            [CompletionResult]::new('--batch-size', '--batch-size', [CompletionResultType]::ParameterName, 'Entries per backfill batch (default 500)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('status', 'status', [CompletionResultType]::ParameterValue, 'Report the state of a search index')
            [CompletionResult]::new('backfill', 'backfill', [CompletionResultType]::ParameterValue, 'Backfill one batch per invocation. Paused during UTC minutes 10 through 20 inclusive')
            [CompletionResult]::new('drop', 'drop', [CompletionResultType]::ParameterValue, 'Drop a search index')
            break
        }
        'quipu;search-index;status' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--kind', '--kind', [CompletionResultType]::ParameterName, 'Index or graph kind to select')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;search-index;backfill' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--kind', '--kind', [CompletionResultType]::ParameterName, 'Index or graph kind to select')
            [CompletionResult]::new('--batch-size', '--batch-size', [CompletionResultType]::ParameterName, 'Entries per backfill batch (default 500)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;search-index;drop' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--kind', '--kind', [CompletionResultType]::ParameterName, 'Index or graph kind to select')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;doctor' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('labels', 'labels', [CompletionResultType]::ParameterValue, 'Report graph-label drift and recommended floors')
            [CompletionResult]::new('search', 'search', [CompletionResultType]::ParameterValue, 'Report search backend readiness and remedies')
            break
        }
        'quipu;doctor;labels' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;doctor;search' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pack' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--verify', '--verify', [CompletionResultType]::ParameterName, 'Pack file to verify without creating a new pack')
            [CompletionResult]::new('--out', '--out', [CompletionResultType]::ParameterName, 'Output file')
            [CompletionResult]::new('--space', '--space', [CompletionResultType]::ParameterName, 'Namespace space recorded in pack metadata')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Name of the generated object')
            [CompletionResult]::new('--version', '--version', [CompletionResultType]::ParameterName, 'Version recorded in pack metadata')
            [CompletionResult]::new('--shapes', '--shapes', [CompletionResultType]::ParameterName, 'Shapes used for validation or packaging')
            [CompletionResult]::new('--queries', '--queries', [CompletionResultType]::ParameterName, 'Stored queries to include')
            [CompletionResult]::new('--repo', '--repo', [CompletionResultType]::ParameterName, 'Repository identity or source root for this operation')
            [CompletionResult]::new('--repo-sha', '--repo-sha', [CompletionResultType]::ParameterName, 'Repository commit recorded in pack provenance')
            [CompletionResult]::new('--model-id', '--model-id', [CompletionResultType]::ParameterName, 'Embedding model identifier')
            [CompletionResult]::new('--model-version', '--model-version', [CompletionResultType]::ParameterName, 'Embedding model version')
            [CompletionResult]::new('--destination', '--destination', [CompletionResultType]::ParameterName, 'Publication destination evaluated by policy')
            [CompletionResult]::new('--format', '--format', [CompletionResultType]::ParameterName, 'Output or input format for this operation')
            [CompletionResult]::new('--with-vectors', '--with-vectors', [CompletionResultType]::ParameterName, 'Include embedding vectors in the pack')
            [CompletionResult]::new('--full', '--full', [CompletionResultType]::ParameterName, 'Include the full store or full primer, as applicable')
            [CompletionResult]::new('--allow-missing-embedding-recipe', '--allow-missing-embedding-recipe', [CompletionResultType]::ParameterName, 'Allow a pack without the embedding provider recipe')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;unpack' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--into', '--into', [CompletionResultType]::ParameterName, 'Target store for unpacking')
            [CompletionResult]::new('--expect-repo', '--expect-repo', [CompletionResultType]::ParameterName, 'Expected repository identity in the pack')
            [CompletionResult]::new('--head-sha', '--head-sha', [CompletionResultType]::ParameterName, 'Expected repository head commit')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;restore' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--force', '--force', [CompletionResultType]::ParameterName, 'Permit replacement when restoring a store')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;share' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--output', '--output', [CompletionResultType]::ParameterName, 'Output directory for the share')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--group-id', '--group-id', [CompletionResultType]::ParameterName, 'Select facts belonging to this group')
            [CompletionResult]::new('--construct', '--construct', [CompletionResultType]::ParameterName, 'SPARQL CONSTRUCT query selecting the share')
            [CompletionResult]::new('--shapes', '--shapes', [CompletionResultType]::ParameterName, 'Shapes used for validation or packaging')
            [CompletionResult]::new('--queries', '--queries', [CompletionResultType]::ParameterName, 'Stored queries to include')
            [CompletionResult]::new('--competency', '--competency', [CompletionResultType]::ParameterName, 'Verbatim competency.toml to compile and seal with the share')
            [CompletionResult]::new('--alignments', '--alignments', [CompletionResultType]::ParameterName, 'Reviewed SSSOM/RDF alignment file to carry')
            [CompletionResult]::new('--parent-share', '--parent-share', [CompletionResultType]::ParameterName, 'Parent share for a delta export')
            [CompletionResult]::new('--since', '--since', [CompletionResultType]::ParameterName, 'Starting share or transaction for incremental output')
            [CompletionResult]::new('--destination', '--destination', [CompletionResultType]::ParameterName, 'Publication destination evaluated by policy')
            [CompletionResult]::new('--pack-dir', '--pack-dir', [CompletionResultType]::ParameterName, 'Existing pack directory to share')
            [CompletionResult]::new('--attest-key', '--attest-key', [CompletionResultType]::ParameterName, 'Ed25519 attestation signing key file')
            [CompletionResult]::new('--attest-issued-at', '--attest-issued-at', [CompletionResultType]::ParameterName, 'Attestation issue time as Unix seconds')
            [CompletionResult]::new('--attest-ttl', '--attest-ttl', [CompletionResultType]::ParameterName, 'Attestation lifetime in seconds')
            [CompletionResult]::new('--attest-agent', '--attest-agent', [CompletionResultType]::ParameterName, 'Attested agent identifier')
            [CompletionResult]::new('--attest-session', '--attest-session', [CompletionResultType]::ParameterName, 'Attested session identifier')
            [CompletionResult]::new('--attest-introducer', '--attest-introducer', [CompletionResultType]::ParameterName, 'Attestation introducer identifier')
            [CompletionResult]::new('--attest-nonce', '--attest-nonce', [CompletionResultType]::ParameterName, 'Unique attestation nonce')
            [CompletionResult]::new('--pointers', '--pointers', [CompletionResultType]::ParameterName, 'TOML file declaring external graph pointers')
            [CompletionResult]::new('--require-profile', '--require-profile', [CompletionResultType]::ParameterName, 'Exact recipient shapes registry reference to require; needs --require-profile-sha256')
            [CompletionResult]::new('--require-profile-sha256', '--require-profile-sha256', [CompletionResultType]::ParameterName, 'Lowercase sha256:<64 hex> of the reviewed profile Turtle bytes; needs --require-profile')
            [CompletionResult]::new('--no-shapes', '--no-shapes', [CompletionResultType]::ParameterName, 'Omit shapes from the share')
            [CompletionResult]::new('--no-queries', '--no-queries', [CompletionResultType]::ParameterName, 'Omit stored queries from the share')
            [CompletionResult]::new('--turtle', '--turtle', [CompletionResultType]::ParameterName, 'Include a human-readable Turtle export')
            [CompletionResult]::new('--attest', '--attest', [CompletionResultType]::ParameterName, 'Attach a signed agent attestation')
            [CompletionResult]::new('--project', '--project', [CompletionResultType]::ParameterName, 'Export this repository''s project graph to .quipu/graph')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('diff', 'diff', [CompletionResultType]::ParameterValue, 'Diff two packs by entity, or write a PR-review report')
            break
        }
        'quipu;share;diff' {
            [CompletionResult]::new('--format', '--format', [CompletionResultType]::ParameterName, 'Output or input format for this operation')
            [CompletionResult]::new('--old-shapes', '--old-shapes', [CompletionResultType]::ParameterName, 'Shapes used to validate the old share')
            [CompletionResult]::new('--new-shapes', '--new-shapes', [CompletionResultType]::ParameterName, 'Shapes used to validate the new share')
            [CompletionResult]::new('--decisions', '--decisions', [CompletionResultType]::ParameterName, 'Conflict decisions file')
            [CompletionResult]::new('--report', '--report', [CompletionResultType]::ParameterName, 'Print the validation diff report')
            [CompletionResult]::new('--fail-on-introduced', '--fail-on-introduced', [CompletionResultType]::ParameterName, 'Exit nonzero when the diff introduces violations')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;status' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;merge' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--emit-decisions', '--emit-decisions', [CompletionResultType]::ParameterName, 'Write merge decisions to this file')
            [CompletionResult]::new('--decisions', '--decisions', [CompletionResultType]::ParameterName, 'Conflict decisions file')
            [CompletionResult]::new('--reviewer', '--reviewer', [CompletionResultType]::ParameterName, 'With --decisions only: identity reviewing the decided rows')
            [CompletionResult]::new('--slot-scoped', '--slot-scoped', [CompletionResultType]::ParameterName, 'With --emit-decisions only: emit slot-scoped (v3) decision rows; refused alone')
            [CompletionResult]::new('--propose', '--propose', [CompletionResultType]::ParameterName, 'With --emit-decisions only: also fill a proposal per row; refused alone')
            [CompletionResult]::new('--dry-run', '--dry-run', [CompletionResultType]::ParameterName, 'With --decisions only: preview applying the decisions; refused alone')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('show', 'show', [CompletionResultType]::ParameterValue, 'Show a merge''s conflicts in the standard layout')
            [CompletionResult]::new('resolve', 'resolve', [CompletionResultType]::ParameterValue, 'Record one choice on one merge conflict')
            break
        }
        'quipu;merge;show' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--format', '--format', [CompletionResultType]::ParameterName, 'Output or input format for this operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;merge;resolve' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--choose', '--choose', [CompletionResultType]::ParameterName, 'Conflict side to choose')
            [CompletionResult]::new('--value', '--value', [CompletionResultType]::ParameterName, 'Explicit value for a conflict resolution')
            [CompletionResult]::new('--by', '--by', [CompletionResultType]::ParameterName, 'Identity recording a resolution')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;import' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--source', '--source', [CompletionResultType]::ParameterName, 'Source identifier recorded in provenance')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--destination', '--destination', [CompletionResultType]::ParameterName, 'Publication destination evaluated by policy')
            [CompletionResult]::new('--query-namespace', '--query-namespace', [CompletionResultType]::ParameterName, 'Namespace for imported stored queries')
            [CompletionResult]::new('--replace-queries', '--replace-queries', [CompletionResultType]::ParameterName, 'Replace imported query definitions on name conflicts')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('delta', 'delta', [CompletionResultType]::ParameterValue, 'Verify a delta share against its parent share')
            [CompletionResult]::new('promote', 'promote', [CompletionResultType]::ParameterValue, 'Promote a staged share into the store')
            [CompletionResult]::new('review', 'review', [CompletionResultType]::ParameterValue, 'Review staged shares awaiting promotion')
            break
        }
        'quipu;import;delta' {
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--query-namespace', '--query-namespace', [CompletionResultType]::ParameterName, 'Namespace for imported stored queries')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;import;promote' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--into', '--into', [CompletionResultType]::ParameterName, 'Named graph to move the staged subjects into instead of ROOT')
            [CompletionResult]::new('--retire-from', '--retire-from', [CompletionResultType]::ParameterName, 'With --into: retract the moved subjects'' facts from this graph')
            [CompletionResult]::new('--dry-run', '--dry-run', [CompletionResultType]::ParameterName, 'With --into: report the move''s counts and write nothing')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;import;review' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('pending', 'pending', [CompletionResultType]::ParameterValue, 'List staged shares awaiting review')
            [CompletionResult]::new('notify', 'notify', [CompletionResultType]::ParameterValue, 'Report staged shares older than an age threshold to a route')
            [CompletionResult]::new('rejected', 'rejected', [CompletionResultType]::ParameterValue, 'Mark a staged share rejected, with a reason')
            [CompletionResult]::new('expired', 'expired', [CompletionResultType]::ParameterValue, 'Mark a staged share expired, with a reason')
            [CompletionResult]::new('reopen', 'reopen', [CompletionResultType]::ParameterValue, 'Reopen a rejected or expired staged share')
            break
        }
        'quipu;import;review;pending' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--after', '--after', [CompletionResultType]::ParameterName, 'Resume after this cursor')
            [CompletionResult]::new('--limit', '--limit', [CompletionResultType]::ParameterName, 'Maximum number of results')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;import;review;notify' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--after', '--after', [CompletionResultType]::ParameterName, 'Resume after this cursor')
            [CompletionResult]::new('--limit', '--limit', [CompletionResultType]::ParameterName, 'Maximum number of results')
            [CompletionResult]::new('--age-seconds', '--age-seconds', [CompletionResultType]::ParameterName, 'Minimum notification age in seconds')
            [CompletionResult]::new('--route', '--route', [CompletionResultType]::ParameterName, 'Notification route for pending imports')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;import;review;rejected' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--reason', '--reason', [CompletionResultType]::ParameterName, 'Reason recorded for the operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;import;review;expired' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--reason', '--reason', [CompletionResultType]::ParameterName, 'Reason recorded for the operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;import;review;reopen' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--reason', '--reason', [CompletionResultType]::ParameterName, 'Reason recorded for the operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;compose' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--repo', '--repo', [CompletionResultType]::ParameterName, 'Repository identity or source root for this operation')
            [CompletionResult]::new('--shapes-from', '--shapes-from', [CompletionResultType]::ParameterName, 'Pack supplying the composition shapes')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--destination', '--destination', [CompletionResultType]::ParameterName, 'Publication destination evaluated by policy')
            [CompletionResult]::new('--revoke-tombstone', '--revoke-tombstone', [CompletionResultType]::ParameterName, 'Tombstone triple to revoke in the composition')
            [CompletionResult]::new('--pack-key', '--pack-key', [CompletionResultType]::ParameterName, 'Composition pack key')
            [CompletionResult]::new('--reason', '--reason', [CompletionResultType]::ParameterName, 'Reason recorded for the operation')
            [CompletionResult]::new('--use-pointer', '--use-pointer', [CompletionResultType]::ParameterName, 'Pointer to use in the composition')
            [CompletionResult]::new('--declaration', '--declaration', [CompletionResultType]::ParameterName, 'Composition declaration file')
            [CompletionResult]::new('--authority', '--authority', [CompletionResultType]::ParameterName, 'Authority identifier for the operation')
            [CompletionResult]::new('--repo-remote', '--repo-remote', [CompletionResultType]::ParameterName, 'Repository remote used to resolve a pointer')
            [CompletionResult]::new('--pointer-cache', '--pointer-cache', [CompletionResultType]::ParameterName, 'Local directory for resolved pack pointers')
            [CompletionResult]::new('--rollback', '--rollback', [CompletionResultType]::ParameterName, 'Restore the previous CURRENT composition snapshot')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;changes' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--from', '--from', [CompletionResultType]::ParameterName, 'Exclusive cursor (default 0). Pass next_tx as --from to resume')
            [CompletionResult]::new('--capture', '--capture', [CompletionResultType]::ParameterName, 'Change-feed row capture mode')
            [CompletionResult]::new('--limit', '--limit', [CompletionResultType]::ParameterName, 'Whole transactions per page (default 100, clamped to 1..=10000)')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;follow' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--primary', '--primary', [CompletionResultType]::ParameterName, 'Primary server URL to follow')
            [CompletionResult]::new('--page-txs', '--page-txs', [CompletionResultType]::ParameterName, 'Transactions per follower page')
            [CompletionResult]::new('--page-gap-ms', '--page-gap-ms', [CompletionResultType]::ParameterName, 'Delay between follower pages in milliseconds')
            [CompletionResult]::new('--from-backup', '--from-backup', [CompletionResultType]::ParameterName, 'Backup file of the primary to create a new follower from. Needs --receipt')
            [CompletionResult]::new('--receipt', '--receipt', [CompletionResultType]::ParameterName, 'Receipt of the backup named by --from-backup')
            [CompletionResult]::new('--bootstrap-only', '--bootstrap-only', [CompletionResultType]::ParameterName, 'Bootstrap a follower and exit without polling')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;asof-rdf' {
            [CompletionResult]::new('--binding', '--binding', [CompletionResultType]::ParameterName, 'Private JSON cut/profile binding and finite resource limits')
            [CompletionResult]::new('--frames', '--frames', [CompletionResultType]::ParameterName, 'Private retained event/data JSONL file, with exact transport data strings')
            [CompletionResult]::new('--scratch', '--scratch', [CompletionResultType]::ParameterName, 'Empty canonical private directory matching SQLITE_TMPDIR')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;acquire' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('scope', 'scope', [CompletionResultType]::ParameterValue, 'Report the bounded row and byte scope of a direct-main acquisition')
            break
        }
        'quipu;acquire;scope' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--source-store-id', '--source-store-id', [CompletionResultType]::ParameterName, 'Identity of the source store being acquired')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--tx', '--tx', [CompletionResultType]::ParameterName, 'Historical transaction to read')
            [CompletionResult]::new('--max-vm-steps', '--max-vm-steps', [CompletionResultType]::ParameterName, 'Maximum SPARQL virtual-machine steps')
            [CompletionResult]::new('--deadline-ms', '--deadline-ms', [CompletionResultType]::ParameterName, 'Acquisition query deadline in milliseconds')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;migrate-vectors' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--from', '--from', [CompletionResultType]::ParameterName, 'Source vector backend')
            [CompletionResult]::new('--to', '--to', [CompletionResultType]::ParameterName, 'Destination vector backend')
            [CompletionResult]::new('--dry-run', '--dry-run', [CompletionResultType]::ParameterName, 'Preview the operation without applying it')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;git-mergetool' {
            [CompletionResult]::new('--by', '--by', [CompletionResultType]::ParameterName, 'Identity recording a resolution')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;git-merge' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('show', 'show', [CompletionResultType]::ParameterValue, 'Show a pendant''s pending merge decisions in the standard layout')
            [CompletionResult]::new('resolve', 'resolve', [CompletionResultType]::ParameterValue, 'Record one choice in the Git merge in progress and rewrite the pendant')
            break
        }
        'quipu;git-merge;show' {
            [CompletionResult]::new('--format', '--format', [CompletionResultType]::ParameterName, 'Output or input format for this operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;git-merge;resolve' {
            [CompletionResult]::new('--choose', '--choose', [CompletionResultType]::ParameterName, 'Conflict side to choose')
            [CompletionResult]::new('--by', '--by', [CompletionResultType]::ParameterName, 'Identity recording a resolution')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;merge-driver' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;databook-merge-driver' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;databook-check' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pendant-resolve' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pendant-check' {
            [CompletionResult]::new('--history', '--history', [CompletionResultType]::ParameterName, 'Check the pendant merge history')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;diff-textconv' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mcp' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--mcp-token-file', '--mcp-token-file', [CompletionResultType]::ParameterName, 'File containing the MCP authentication token')
            [CompletionResult]::new('--bind', '--bind', [CompletionResultType]::ParameterName, 'MCP HTTP listen address')
            [CompletionResult]::new('--primary-url', '--primary-url', [CompletionResultType]::ParameterName, 'Primary server URL used by a read-only MCP follower')
            [CompletionResult]::new('--read-only', '--read-only', [CompletionResultType]::ParameterName, 'Serve MCP in read-only mode')
            [CompletionResult]::new('--embed-backfill', '--embed-backfill', [CompletionResultType]::ParameterName, 'Enable embedding backfill in the MCP server')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;hook' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('session-capture', 'session-capture', [CompletionResultType]::ParameterValue, 'Stop hook: solicit one knowledge episode per session from stdin JSON')
            break
        }
        'quipu;hook;session-capture' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;hooks' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('bundle', 'bundle', [CompletionResultType]::ParameterValue, 'Print quipu''s hook bundle (st.hook-bundle/1)')
            [CompletionResult]::new('install', 'install', [CompletionResultType]::ParameterValue, 'Install quipu''s hooks into Claude Code or Codex')
            [CompletionResult]::new('uninstall', 'uninstall', [CompletionResultType]::ParameterValue, 'Remove quipu''s hooks from Claude Code or Codex')
            [CompletionResult]::new('status', 'status', [CompletionResultType]::ParameterValue, 'Report whether quipu''s hooks are installed')
            break
        }
        'quipu;hooks;bundle' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;hooks;install' {
            [CompletionResult]::new('--harness', '--harness', [CompletionResultType]::ParameterName, 'Agent harness: claude or codex')
            [CompletionResult]::new('--project', '--project', [CompletionResultType]::ParameterName, 'Use this repository''s project graph or project-local hooks')
            [CompletionResult]::new('--no-st', '--no-st', [CompletionResultType]::ParameterName, 'Do not integrate hooks with the crew orchestrator')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;hooks;uninstall' {
            [CompletionResult]::new('--harness', '--harness', [CompletionResultType]::ParameterName, 'Agent harness: claude or codex')
            [CompletionResult]::new('--project', '--project', [CompletionResultType]::ParameterName, 'Use this repository''s project graph or project-local hooks')
            [CompletionResult]::new('--no-st', '--no-st', [CompletionResultType]::ParameterName, 'Do not integrate hooks with the crew orchestrator')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;hooks;status' {
            [CompletionResult]::new('--harness', '--harness', [CompletionResultType]::ParameterName, 'Agent harness: claude or codex')
            [CompletionResult]::new('--project', '--project', [CompletionResultType]::ParameterName, 'Use this repository''s project graph or project-local hooks')
            [CompletionResult]::new('--no-st', '--no-st', [CompletionResultType]::ParameterName, 'Do not integrate hooks with the crew orchestrator')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;policy' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('draft', 'draft', [CompletionResultType]::ParameterValue, 'Draft advisory policy Turtle from an exemplar and an intent')
            [CompletionResult]::new('backtest', 'backtest', [CompletionResultType]::ParameterValue, 'Backtest a candidate policy over recorded transactions')
            break
        }
        'quipu;policy;draft' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--exemplar', '--exemplar', [CompletionResultType]::ParameterName, 'Source exemplar for a policy draft')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Name of the generated object')
            [CompletionResult]::new('--label', '--label', [CompletionResultType]::ParameterName, 'Human-readable label for the draft')
            [CompletionResult]::new('--targets', '--targets', [CompletionResultType]::ParameterName, 'Target class IRI for the policy')
            [CompletionResult]::new('--claim', '--claim', [CompletionResultType]::ParameterName, 'ASK query expressing the proposed policy claim')
            [CompletionResult]::new('--class', '--class', [CompletionResultType]::ParameterName, 'Policy classification: soft or hard')
            [CompletionResult]::new('--point', '--point', [CompletionResultType]::ParameterName, 'Policy verification point')
            [CompletionResult]::new('--layer', '--layer', [CompletionResultType]::ParameterName, 'Policy enforcement layer')
            [CompletionResult]::new('--authority', '--authority', [CompletionResultType]::ParameterName, 'Authority identifier for the operation')
            [CompletionResult]::new('--out', '--out', [CompletionResultType]::ParameterName, 'Output file')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;policy;backtest' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--last-txs', '--last-txs', [CompletionResultType]::ParameterName, 'Number of recent transactions to evaluate')
            [CompletionResult]::new('--from-tx', '--from-tx', [CompletionResultType]::ParameterName, 'First transaction in the selected interval')
            [CompletionResult]::new('--to-tx', '--to-tx', [CompletionResultType]::ParameterName, 'Last transaction in the selected interval')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;gate' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('shadow', 'shadow', [CompletionResultType]::ParameterValue, 'Judge a candidate policy set over recorded history on a quiescent copy')
            break
        }
        'quipu;gate;shadow' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--rules', '--rules', [CompletionResultType]::ParameterName, 'Rule set to load or evaluate')
            [CompletionResult]::new('--since', '--since', [CompletionResultType]::ParameterName, 'Starting share or transaction for incremental output')
            [CompletionResult]::new('--from-tx', '--from-tx', [CompletionResultType]::ParameterName, 'First transaction in the selected interval')
            [CompletionResult]::new('--to-tx', '--to-tx', [CompletionResultType]::ParameterName, 'Last transaction in the selected interval')
            [CompletionResult]::new('--last-txs', '--last-txs', [CompletionResultType]::ParameterName, 'Number of recent transactions to evaluate')
            [CompletionResult]::new('--mode', '--mode', [CompletionResultType]::ParameterName, 'Operation mode')
            [CompletionResult]::new('--max-txs', '--max-txs', [CompletionResultType]::ParameterName, 'Maximum transactions to evaluate')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;path' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('cone', 'cone', [CompletionResultType]::ParameterValue, 'Compute the provenance cone of a trajectory')
            [CompletionResult]::new('backtest', 'backtest', [CompletionResultType]::ParameterValue, 'Backtest a pruned trajectory over recorded history')
            [CompletionResult]::new('draft', 'draft', [CompletionResultType]::ParameterValue, 'Print a golden-path grammar as Turtle without writing to the store')
            break
        }
        'quipu;path;cone' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--via', '--via', [CompletionResultType]::ParameterName, 'Predicate or path used for traversal')
            [CompletionResult]::new('--hops', '--hops', [CompletionResultType]::ParameterName, 'Maximum traversal hops')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;path;backtest' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--omit', '--omit', [CompletionResultType]::ParameterName, 'Trajectory step to omit in a counterfactual')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;path;draft' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required local name for the grammar')
            [CompletionResult]::new('--label', '--label', [CompletionResultType]::ParameterName, 'Required human-readable label for the grammar')
            [CompletionResult]::new('--via', '--via', [CompletionResultType]::ParameterName, 'Predicate or path used for traversal')
            [CompletionResult]::new('--omit', '--omit', [CompletionResultType]::ParameterName, 'Step IRI to omit. Supply one --by per omission, in order')
            [CompletionResult]::new('--by', '--by', [CompletionResultType]::ParameterName, 'Decision IRI authorizing the corresponding --omit')
            [CompletionResult]::new('--dead-end', '--dead-end', [CompletionResultType]::ParameterName, 'Step to mark as a dead end in the drafted path grammar')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print a JSON report with the draft in the turtle field')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;align' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('propose', 'propose', [CompletionResultType]::ParameterValue, 'Propose scored alignments between two named graphs as an SSSOM set')
            [CompletionResult]::new('decide', 'decide', [CompletionResultType]::ParameterValue, 'Apply reviewer accept and negate decisions to a mapping set')
            [CompletionResult]::new('apply', 'apply', [CompletionResultType]::ParameterValue, 'Materialize decided alignments into a derived alignment graph')
            [CompletionResult]::new('export', 'export', [CompletionResultType]::ParameterValue, 'Export a mapping set as standard SSSOM TSV or RDF Turtle')
            break
        }
        'quipu;align;propose' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--set-id', '--set-id', [CompletionResultType]::ParameterName, 'Identifier for the proposed alignment set')
            [CompletionResult]::new('--out', '--out', [CompletionResultType]::ParameterName, 'Output file')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;align;decide' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--decisions', '--decisions', [CompletionResultType]::ParameterName, 'Conflict decisions file')
            [CompletionResult]::new('--reviewer', '--reviewer', [CompletionResultType]::ParameterName, 'Identity reviewing the merge')
            [CompletionResult]::new('--out', '--out', [CompletionResultType]::ParameterName, 'Output file')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;align;apply' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--graph-a', '--graph-a', [CompletionResultType]::ParameterName, 'First graph in the alignment pair')
            [CompletionResult]::new('--graph-b', '--graph-b', [CompletionResultType]::ParameterName, 'Second graph in the alignment pair')
            [CompletionResult]::new('--expected-version', '--expected-version', [CompletionResultType]::ParameterName, 'Expected version for the compare-and-swap operation')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;align;export' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--license', '--license', [CompletionResultType]::ParameterName, 'License IRI for the mapping set; required')
            [CompletionResult]::new('--format', '--format', [CompletionResultType]::ParameterName, 'Output or input format for this operation')
            [CompletionResult]::new('--prefix', '--prefix', [CompletionResultType]::ParameterName, 'Extra CURIE prefix as name=<namespace>; repeatable')
            [CompletionResult]::new('--author-prefix', '--author-prefix', [CompletionResultType]::ParameterName, 'Declared prefix that turns a bare reviewer into an author_id')
            [CompletionResult]::new('--out', '--out', [CompletionResultType]::ParameterName, 'Output file')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;propose' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--status', '--status', [CompletionResultType]::ParameterName, 'Status to record or filter')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('list', 'list', [CompletionResultType]::ParameterValue, 'List schema change proposals, optionally by status')
            [CompletionResult]::new('submit', 'submit', [CompletionResultType]::ParameterValue, 'Submit a schema change proposal')
            [CompletionResult]::new('plan', 'plan', [CompletionResultType]::ParameterValue, 'Report a pending proposal''s blast radius and 0-100 risk score without writing; exit 0 pass, 1 over threshold, 2 not determined')
            [CompletionResult]::new('accept', 'accept', [CompletionResultType]::ParameterValue, 'Accept a pending proposal; refused when its plan is over the risk threshold unless --accept-risk --reason')
            [CompletionResult]::new('reject', 'reject', [CompletionResultType]::ParameterValue, 'Reject a pending proposal')
            break
        }
        'quipu;propose;list' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--status', '--status', [CompletionResultType]::ParameterName, 'Status to record or filter')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;propose;submit' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--proposer', '--proposer', [CompletionResultType]::ParameterName, 'Identity submitting the schema-change proposal')
            [CompletionResult]::new('--rationale', '--rationale', [CompletionResultType]::ParameterName, 'Reason recorded with the schema-change proposal')
            [CompletionResult]::new('--trigger', '--trigger', [CompletionResultType]::ParameterName, 'Trigger identifier')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;propose;plan' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--format', '--format', [CompletionResultType]::ParameterName, 'Plan output format: text or json')
            [CompletionResult]::new('--risk-threshold', '--risk-threshold', [CompletionResultType]::ParameterName, 'Fail the plan above this 0-100 risk score (default: the deployment threshold)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;propose;accept' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--decided-by', '--decided-by', [CompletionResultType]::ParameterName, 'Identity recorded as the decider (default cli:$QUIPU_AGENT, else cli:$USER)')
            [CompletionResult]::new('--note', '--note', [CompletionResultType]::ParameterName, 'Explanatory note recorded with the operation')
            [CompletionResult]::new('--reason', '--reason', [CompletionResultType]::ParameterName, 'Why an over-threshold plan is accepted; recorded with the decision')
            [CompletionResult]::new('--risk-threshold', '--risk-threshold', [CompletionResultType]::ParameterName, 'Refuse acceptance above this 0-100 risk score (default: the deployment threshold)')
            [CompletionResult]::new('--accept-risk', '--accept-risk', [CompletionResultType]::ParameterName, 'Accept despite a plan over the risk threshold; requires --reason')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;propose;reject' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--decided-by', '--decided-by', [CompletionResultType]::ParameterName, 'Identity recorded as the decider (default cli:$QUIPU_AGENT, else cli:$USER)')
            [CompletionResult]::new('--note', '--note', [CompletionResultType]::ParameterName, 'Explanatory note recorded with the operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;attest' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('register', 'register', [CompletionResultType]::ParameterValue, 'Register a session binding for attested writes')
            [CompletionResult]::new('list', 'list', [CompletionResultType]::ParameterValue, 'List registered session bindings')
            [CompletionResult]::new('allow-write', 'allow-write', [CompletionResultType]::ParameterValue, 'Allow a session to write')
            [CompletionResult]::new('deny-write', 'deny-write', [CompletionResultType]::ParameterValue, 'Stop a session from writing')
            [CompletionResult]::new('require-v2', 'require-v2', [CompletionResultType]::ParameterValue, 'Require write-v2 signatures for a session')
            [CompletionResult]::new('allow-v1', 'allow-v1', [CompletionResultType]::ParameterValue, 'Allow write-v1 signatures for a session again')
            [CompletionResult]::new('revoke', 'revoke', [CompletionResultType]::ParameterValue, 'Revoke a session binding')
            break
        }
        'quipu;attest;register' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--agent', '--agent', [CompletionResultType]::ParameterName, 'Agent identifier for the binding')
            [CompletionResult]::new('--session', '--session', [CompletionResultType]::ParameterName, 'Session identifier on the statement')
            [CompletionResult]::new('--public-key', '--public-key', [CompletionResultType]::ParameterName, 'Verifier public key')
            [CompletionResult]::new('--introducer', '--introducer', [CompletionResultType]::ParameterName, 'Identifier of the binding introducer')
            [CompletionResult]::new('--issued-at', '--issued-at', [CompletionResultType]::ParameterName, 'Issue time as Unix seconds')
            [CompletionResult]::new('--expires-at', '--expires-at', [CompletionResultType]::ParameterName, 'Expiration time as Unix seconds')
            [CompletionResult]::new('--allow-write', '--allow-write', [CompletionResultType]::ParameterName, 'Grant write permission to the attested binding')
            [CompletionResult]::new('--require-v2', '--require-v2', [CompletionResultType]::ParameterName, 'Require version 2 attestations')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;attest;list' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;attest;allow-write' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;attest;deny-write' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;attest;require-v2' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;attest;allow-v1' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;attest;revoke' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;signer' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('enroll', 'enroll', [CompletionResultType]::ParameterValue, 'Enroll a hardware signer credential')
            [CompletionResult]::new('gateway-grant', 'gateway-grant', [CompletionResultType]::ParameterValue, 'Apply an exact-proposal transport grant or revocation')
            [CompletionResult]::new('gateway-status', 'gateway-status', [CompletionResultType]::ParameterValue, 'Read retained gateway policy without resending')
            [CompletionResult]::new('status', 'status', [CompletionResultType]::ParameterValue, 'Show signer enrollment and enforcement state')
            [CompletionResult]::new('enable', 'enable', [CompletionResultType]::ParameterValue, 'Enable signer enforcement')
            [CompletionResult]::new('disable', 'disable', [CompletionResultType]::ParameterValue, 'Disable signer enforcement')
            [CompletionResult]::new('revoke', 'revoke', [CompletionResultType]::ParameterValue, 'Revoke a signer credential')
            [CompletionResult]::new('protect-graph', 'protect-graph', [CompletionResultType]::ParameterValue, 'Permanently require attested writes for a graph')
            break
        }
        'quipu;signer;enroll' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--credential-id', '--credential-id', [CompletionResultType]::ParameterName, 'Base64url-encoded WebAuthn credential ID')
            [CompletionResult]::new('--cose-key', '--cose-key', [CompletionResultType]::ParameterName, 'Base64url-encoded COSE public key')
            [CompletionResult]::new('--scheme', '--scheme', [CompletionResultType]::ParameterName, 'Signature scheme')
            [CompletionResult]::new('--origin', '--origin', [CompletionResultType]::ParameterName, 'WebAuthn origin URL')
            [CompletionResult]::new('--rp-id', '--rp-id', [CompletionResultType]::ParameterName, 'WebAuthn relying-party ID')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--expires-at', '--expires-at', [CompletionResultType]::ParameterName, 'Expiration time as Unix seconds')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;signer;gateway-grant' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;signer;gateway-status' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;signer;status' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;signer;enable' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;signer;disable' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;signer;revoke' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;signer;protect-graph' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;deck' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('configure', 'configure', [CompletionResultType]::ParameterValue, 'Configure the Decision Deck scope (starts disabled)')
            [CompletionResult]::new('enroll', 'enroll', [CompletionResultType]::ParameterValue, 'Enroll a Decision Deck credential')
            [CompletionResult]::new('enable', 'enable', [CompletionResultType]::ParameterValue, 'Enable the Decision Deck')
            [CompletionResult]::new('disable', 'disable', [CompletionResultType]::ParameterValue, 'Disable the Decision Deck')
            [CompletionResult]::new('revoke', 'revoke', [CompletionResultType]::ParameterValue, 'Revoke a Decision Deck credential')
            [CompletionResult]::new('status', 'status', [CompletionResultType]::ParameterValue, 'Show Decision Deck configuration and state')
            break
        }
        'quipu;deck;configure' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--origin', '--origin', [CompletionResultType]::ParameterName, 'WebAuthn origin URL')
            [CompletionResult]::new('--rp-id', '--rp-id', [CompletionResultType]::ParameterName, 'WebAuthn relying-party ID')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--author', '--author', [CompletionResultType]::ParameterName, 'Author identifier on the signed statement')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;deck;enroll' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--credential-id', '--credential-id', [CompletionResultType]::ParameterName, 'Base64url-encoded WebAuthn credential ID')
            [CompletionResult]::new('--cose-key', '--cose-key', [CompletionResultType]::ParameterName, 'Base64url-encoded COSE public key')
            [CompletionResult]::new('--scheme', '--scheme', [CompletionResultType]::ParameterName, 'Signature scheme')
            [CompletionResult]::new('--expires-at', '--expires-at', [CompletionResultType]::ParameterName, 'Expiration time as Unix seconds')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;deck;enable' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;deck;disable' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;deck;revoke' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;deck;status' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;trust-root' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('challenge', 'challenge', [CompletionResultType]::ParameterValue, 'Issue the proof-of-possession challenge for a first verifier key')
            [CompletionResult]::new('bootstrap', 'bootstrap', [CompletionResultType]::ParameterValue, 'Enroll the first verifier key with its signed challenge')
            [CompletionResult]::new('status', 'status', [CompletionResultType]::ParameterValue, 'Show the root-of-trust state')
            break
        }
        'quipu;trust-root;challenge' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--verifier', '--verifier', [CompletionResultType]::ParameterName, 'Verifier identifier for a signed statement')
            [CompletionResult]::new('--public-key', '--public-key', [CompletionResultType]::ParameterName, 'Verifier public key')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;trust-root;bootstrap' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--verifier', '--verifier', [CompletionResultType]::ParameterName, 'Verifier identifier for a signed statement')
            [CompletionResult]::new('--public-key', '--public-key', [CompletionResultType]::ParameterName, 'Verifier public key')
            [CompletionResult]::new('--pop-signature', '--pop-signature', [CompletionResultType]::ParameterName, 'Proof-of-possession signature')
            [CompletionResult]::new('--attests', '--attests', [CompletionResultType]::ParameterName, 'IRI of the object being attested')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;trust-root;status' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('writer-instance', 'writer-instance', [CompletionResultType]::ParameterValue, 'Read a local committed graph instance pin for owner enrollment')
            [CompletionResult]::new('writer-grant', 'writer-grant', [CompletionResultType]::ParameterValue, 'Apply an owner-local scoped writer grant revision or revocation')
            [CompletionResult]::new('create', 'create', [CompletionResultType]::ParameterValue, 'Register a committed named graph')
            [CompletionResult]::new('label', 'label', [CompletionResultType]::ParameterValue, 'Declare lattice labels on a registered graph')
            [CompletionResult]::new('list', 'list', [CompletionResultType]::ParameterValue, 'List registered named graphs')
            [CompletionResult]::new('import', 'import', [CompletionResultType]::ParameterValue, 'Import another store file as a named graph')
            [CompletionResult]::new('freeze', 'freeze', [CompletionResultType]::ParameterValue, 'Freeze a graph''s full history into a read-only archive pack')
            [CompletionResult]::new('thaw', 'thaw', [CompletionResultType]::ParameterValue, 'Restore a frozen graph from its archive pack')
            [CompletionResult]::new('overlay-create', 'overlay-create', [CompletionResultType]::ParameterValue, 'Create an overlay graph bound to a committed parent')
            [CompletionResult]::new('overlay-write', 'overlay-write', [CompletionResultType]::ParameterValue, 'Assert, retract or tombstone a triple in an overlay')
            [CompletionResult]::new('overlay-compose', 'overlay-compose', [CompletionResultType]::ParameterValue, 'Resolve an overlay''s composed view over its parent')
            break
        }
        'quipu;graph;writer-instance' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph;writer-grant' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph;create' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Valid-time timestamp for the operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph;label' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--label', '--label', [CompletionResultType]::ParameterName, 'Human-readable label for the draft')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Valid-time timestamp for the operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph;list' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--kind', '--kind', [CompletionResultType]::ParameterName, 'Index or graph kind to select')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--frozen', '--frozen', [CompletionResultType]::ParameterName, 'List only frozen graphs')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph;import' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--as', '--as', [CompletionResultType]::ParameterName, 'IRI under which to import the graph')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph;freeze' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--out', '--out', [CompletionResultType]::ParameterName, 'Output file')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph;thaw' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'Actor recorded in operation provenance')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph;overlay-create' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--input', '--input', [CompletionResultType]::ParameterName, 'Input file for this operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph;overlay-write' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--input', '--input', [CompletionResultType]::ParameterName, 'Input file for this operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;graph;overlay-compose' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--input', '--input', [CompletionResultType]::ParameterName, 'Input file for this operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;db' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('respace', 'respace', [CompletionResultType]::ParameterValue, 'Copy the store into a term space')
            [CompletionResult]::new('attach', 'attach', [CompletionResultType]::ParameterValue, 'List the databases mounted alongside this store')
            [CompletionResult]::new('migrate-inferred', 'migrate-inferred', [CompletionResultType]::ParameterValue, 'Move engine-derived facts into their companion inferred graphs')
            break
        }
        'quipu;db;respace' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--into', '--into', [CompletionResultType]::ParameterName, 'New integer namespace space number')
            [CompletionResult]::new('--out', '--out', [CompletionResultType]::ParameterName, 'Output file')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;db;attach' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--list', '--list', [CompletionResultType]::ParameterName, 'List mounted read-only databases')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;db;migrate-inferred' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;events' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('refusals', 'refusals', [CompletionResultType]::ParameterValue, 'List recorded write refusals')
            break
        }
        'quipu;events;refusals' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('register', 'register', [CompletionResultType]::ParameterValue, 'Materialize a fresh mini and emit its descriptor')
            [CompletionResult]::new('materialize', 'materialize', [CompletionResultType]::ParameterValue, 'Materialize a fresh mini and emit its descriptor')
            [CompletionResult]::new('status', 'status', [CompletionResultType]::ParameterValue, 'Read a mini head, registry and retirement without modifying it')
            [CompletionResult]::new('list', 'list', [CompletionResultType]::ParameterValue, 'List owner-bound registrations with lifecycle and coverage evidence')
            [CompletionResult]::new('recover', 'recover', [CompletionResultType]::ParameterValue, 'Acquire an exclusive expiring recovery lease on a registration')
            [CompletionResult]::new('hold', 'hold', [CompletionResultType]::ParameterValue, 'Record a recovery hold receipt and release the lease')
            [CompletionResult]::new('plan', 'plan', [CompletionResultType]::ParameterValue, 'Preview a merge through the owner''s home store without writing')
            [CompletionResult]::new('merge', 'merge', [CompletionResultType]::ParameterValue, 'Merge through native owner authority, optionally with a decisions file')
            [CompletionResult]::new('receipt', 'receipt', [CompletionResultType]::ParameterValue, 'Verify a receipt by ID or frozen identity-qualified incoming cursor')
            [CompletionResult]::new('retire', 'retire', [CompletionResultType]::ParameterValue, 'Fence and retire a mini with an explicit reason; never delete its file')
            [CompletionResult]::new('refresh', 'refresh', [CompletionResultType]::ParameterValue, 'Refresh a mini from its home feed behind a persistent writer fence')
            [CompletionResult]::new('bind', 'bind', [CompletionResultType]::ParameterValue, 'Reserved verb: bound local exit 64 (unsupported-mini-operation), standalone exit 47 (catalog-unbound)')
            [CompletionResult]::new('promote', 'promote', [CompletionResultType]::ParameterValue, 'Promote a signed frozen head and verify the receipt with a remote owner; bound local exit 64, standalone exit 47')
            [CompletionResult]::new('release', 'release', [CompletionResultType]::ParameterValue, 'Reserved verb: bound local exit 64 (unsupported-mini-operation), standalone exit 47 (catalog-unbound)')
            break
        }
        'quipu;mini;register' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--mini', '--mini', [CompletionResultType]::ParameterName, 'One relative filename under the configured private mini directory')
            [CompletionResult]::new('--writable', '--writable', [CompletionResultType]::ParameterName, 'Required writable graph IRI. Repeat for additional graphs')
            [CompletionResult]::new('--reference', '--reference', [CompletionResultType]::ParameterName, 'Exact same-owner reference graph IRI; repeatable')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Required RFC 3339 timestamp; keep identical for plan and merge')
            [CompletionResult]::new('--base-row-budget', '--base-row-budget', [CompletionResultType]::ParameterName, 'Maximum transaction-visible rows per member; overrides owner configuration (default 10000)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;materialize' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--mini', '--mini', [CompletionResultType]::ParameterName, 'One relative filename under the configured private mini directory')
            [CompletionResult]::new('--writable', '--writable', [CompletionResultType]::ParameterName, 'Required writable graph IRI. Repeat for additional graphs')
            [CompletionResult]::new('--reference', '--reference', [CompletionResultType]::ParameterName, 'Exact same-owner reference graph IRI; repeatable')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Required RFC 3339 timestamp; keep identical for plan and merge')
            [CompletionResult]::new('--base-row-budget', '--base-row-budget', [CompletionResultType]::ParameterName, 'Maximum transaction-visible rows per member; overrides owner configuration (default 10000)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;status' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--mini', '--mini', [CompletionResultType]::ParameterName, 'One relative filename under the configured private mini directory')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;list' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;recover' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--lease-seconds', '--lease-seconds', [CompletionResultType]::ParameterName, 'Recovery lease lifetime in server-clock seconds (1..3600; default 300)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;hold' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--lease-token', '--lease-token', [CompletionResultType]::ParameterName, 'Opaque token returned by recover; required for a hold receipt')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;plan' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--mini', '--mini', [CompletionResultType]::ParameterName, 'One relative filename under the configured private mini directory')
            [CompletionResult]::new('--mode', '--mode', [CompletionResultType]::ParameterName, 'atomic (default), partial-entity or partial-slot')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Required RFC 3339 timestamp; keep identical for plan and merge')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;merge' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--mini', '--mini', [CompletionResultType]::ParameterName, 'One relative filename under the configured private mini directory')
            [CompletionResult]::new('--mode', '--mode', [CompletionResultType]::ParameterName, 'atomic (default), partial-entity or partial-slot')
            [CompletionResult]::new('--decisions', '--decisions', [CompletionResultType]::ParameterName, 'Portable JSON decisions bound to plan_digest (merge or incoming receipt)')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Required RFC 3339 timestamp; keep identical for plan and merge')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;receipt' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--merge-id', '--merge-id', [CompletionResultType]::ParameterName, 'Supply either the exact native merge ID or --incoming')
            [CompletionResult]::new('--incoming', '--incoming', [CompletionResultType]::ParameterName, 'Supply either a frozen STORE@EPOCH#TX cursor or --merge-id')
            [CompletionResult]::new('--mode', '--mode', [CompletionResultType]::ParameterName, 'atomic (default), partial-entity or partial-slot')
            [CompletionResult]::new('--decisions', '--decisions', [CompletionResultType]::ParameterName, 'Portable JSON decisions bound to plan_digest (merge or incoming receipt)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;retire' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--mini', '--mini', [CompletionResultType]::ParameterName, 'One relative filename under the configured private mini directory')
            [CompletionResult]::new('--reason', '--reason', [CompletionResultType]::ParameterName, 'Required final-merge, promoted or abandoned retirement reason')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Required RFC 3339 timestamp; keep identical for plan and merge')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;refresh' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--mini', '--mini', [CompletionResultType]::ParameterName, 'One relative filename under the configured private mini directory')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Required RFC 3339 timestamp; keep identical for plan and merge')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;bind' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--mini', '--mini', [CompletionResultType]::ParameterName, 'One relative filename under the configured private mini directory')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;promote' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--mini', '--mini', [CompletionResultType]::ParameterName, 'One relative filename under the configured private mini directory')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;mini;release' {
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Required opaque key in the protected local owner map')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Required confined fork name')
            [CompletionResult]::new('--mini', '--mini', [CompletionResultType]::ParameterName, 'One relative filename under the configured private mini directory')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;fork' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--name', '--name', [CompletionResultType]::ParameterName, 'Name of the generated object')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Valid-time timestamp for the operation')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('list', 'list', [CompletionResultType]::ParameterValue, 'List named forks')
            [CompletionResult]::new('diff', 'diff', [CompletionResultType]::ParameterValue, 'Diff two forks')
            [CompletionResult]::new('drop', 'drop', [CompletionResultType]::ParameterValue, 'Drop a named fork')
            [CompletionResult]::new('promote', 'promote', [CompletionResultType]::ParameterValue, 'Promote a fork to ROOT, with reviewable conflict decisions')
            break
        }
        'quipu;fork;list' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;fork;diff' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;fork;drop' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;fork;promote' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--timestamp', '--timestamp', [CompletionResultType]::ParameterName, 'Valid-time timestamp for the operation')
            [CompletionResult]::new('--emit-decisions', '--emit-decisions', [CompletionResultType]::ParameterName, 'Write merge decisions to this file')
            [CompletionResult]::new('--decisions', '--decisions', [CompletionResultType]::ParameterName, 'Conflict decisions file')
            [CompletionResult]::new('--reviewer', '--reviewer', [CompletionResultType]::ParameterName, 'With --decisions only: identity reviewing the decided rows')
            [CompletionResult]::new('--actor', '--actor', [CompletionResultType]::ParameterName, 'With --decisions only: actor recorded in the promotion''s provenance')
            [CompletionResult]::new('--propose', '--propose', [CompletionResultType]::ParameterName, 'With --emit-decisions only: also fill a proposal per row; refused alone')
            [CompletionResult]::new('--dry-run', '--dry-run', [CompletionResultType]::ParameterName, 'With --decisions only: preview applying the decisions; refused alone')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;audit' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--repo', '--repo', [CompletionResultType]::ParameterName, 'Repository identity or source root for this operation')
            [CompletionResult]::new('--from', '--from', [CompletionResultType]::ParameterName, 'Base Git revision for the audit')
            [CompletionResult]::new('--to', '--to', [CompletionResultType]::ParameterName, 'Tip Git revision for the audit')
            [CompletionResult]::new('--yupana', '--yupana', [CompletionResultType]::ParameterName, 'Yupana executable used for the audit')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('inventory', 'inventory', [CompletionResultType]::ParameterValue, 'Check dispatch-graph enforcement completeness (SARC I7)')
            [CompletionResult]::new('namespace', 'namespace', [CompletionResultType]::ParameterValue, 'Report base-namespace drift')
            [CompletionResult]::new('replay', 'replay', [CompletionResultType]::ParameterValue, 'Replay a trace window for promotion readiness, or re-derive one verdict')
            [CompletionResult]::new('tree', 'tree', [CompletionResultType]::ParameterValue, 'Reassemble the dispatch forest from a trace''s principal chains')
            [CompletionResult]::new('inheritance', 'inheritance', [CompletionResultType]::ParameterValue, 'Check whether inherited constraints stopped applying under delegation')
            [CompletionResult]::new('quarantine', 'quarantine', [CompletionResultType]::ParameterValue, 'List refused-attempt evidence behind verdicts')
            break
        }
        'quipu;audit;inventory' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;audit;namespace' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;audit;replay' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--delta', '--delta', [CompletionResultType]::ParameterName, 'Refused-delta file for verdict replay')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;audit;tree' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;audit;inheritance' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;audit;quarantine' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--verdict', '--verdict', [CompletionResultType]::ParameterName, 'Verdict identifier to inspect')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('list', 'list', [CompletionResultType]::ParameterValue, 'List refused-attempt evidence, optionally for one verdict')
            [CompletionResult]::new('purge', 'purge', [CompletionResultType]::ParameterValue, 'Erase sealed attempts by graph or age. An unscoped purge requires --all')
            break
        }
        'quipu;audit;quarantine;list' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--verdict', '--verdict', [CompletionResultType]::ParameterName, 'Verdict identifier to inspect')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print machine-readable JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;audit;quarantine;purge' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file (default: .bobbin/quipu/quipu.db; configuration may override it)')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Explicit graph IRI for this operation')
            [CompletionResult]::new('--before', '--before', [CompletionResultType]::ParameterName, 'Purge entries older than this timestamp. Overrides --older-than')
            [CompletionResult]::new('--older-than', '--older-than', [CompletionResultType]::ParameterName, 'Purge entries older than this many days')
            [CompletionResult]::new('--all', '--all', [CompletionResultType]::ParameterName, 'Allow an unscoped purge. Graph and age filters still apply')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Report the purge count, time, scope and retained evidence in JSON')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('fence', 'fence', [CompletionResultType]::ParameterValue, 'Fence a routed graph in the legacy store, or verify an existing fence')
            [CompletionResult]::new('export-slice', 'export-slice', [CompletionResultType]::ParameterValue, 'Export one tagged graph slice from the legacy store to a new file')
            [CompletionResult]::new('import-slice', 'import-slice', [CompletionResultType]::ParameterValue, 'Import an exported slice into the owner file, optionally into another graph')
            [CompletionResult]::new('cutover', 'cutover', [CompletionResultType]::ParameterValue, 'Cut a tagged routed source over to its owner at a fenced revision')
            [CompletionResult]::new('catalog', 'catalog', [CompletionResultType]::ParameterValue, 'Validate a graph catalog file, or write a new one from JSON input')
            [CompletionResult]::new('set-prepare', 'set-prepare', [CompletionResultType]::ParameterValue, 'Prepare one member of a graph set in an empty owner file')
            [CompletionResult]::new('set-reverse', 'set-reverse', [CompletionResultType]::ParameterValue, 'Reverse the complete graph set to the legacy store')
            [CompletionResult]::new('set-retire', 'set-retire', [CompletionResultType]::ParameterValue, 'Retire a reversed graph-set owner through its witness')
            [CompletionResult]::new('set-status', 'set-status', [CompletionResultType]::ParameterValue, 'Inspect preparation or the offline coordinator journal')
            [CompletionResult]::new('set-recover', 'set-recover', [CompletionResultType]::ParameterValue, 'Recover preparation or resume an explicit offline graph-set phase')
            [CompletionResult]::new('set-cutover', 'set-cutover', [CompletionResultType]::ParameterValue, 'Cut a prepared graph set over with authenticated witness receipts')
            [CompletionResult]::new('set-cutover-status', 'set-cutover-status', [CompletionResultType]::ParameterValue, 'Read graph-set cutover state with the set-cutover flags; never writes')
            [CompletionResult]::new('set-admit', 'set-admit', [CompletionResultType]::ParameterValue, 'Admit and fence the complete graph set with witness receipts')
            [CompletionResult]::new('set-move', 'set-move', [CompletionResultType]::ParameterValue, 'Admit, fence and cut over the complete graph set in one stop')
            [CompletionResult]::new('read-policy', 'read-policy', [CompletionResultType]::ParameterValue, 'Build a local owner read policy from a protected grant file')
            [CompletionResult]::new('enroll', 'enroll', [CompletionResultType]::ParameterValue, 'Enroll a full store under a witness-backed owner principal')
            [CompletionResult]::new('reverse', 'reverse', [CompletionResultType]::ParameterValue, 'Reverse a cut-over graph back to the legacy store')
            [CompletionResult]::new('set-activate', 'set-activate', [CompletionResultType]::ParameterValue, 'Activate a retired graph set at its witnessed destination')
            [CompletionResult]::new('set-write', 'set-write', [CompletionResultType]::ParameterValue, 'Assert a string under a graph-set successor authority')
            [CompletionResult]::new('retire', 'retire', [CompletionResultType]::ParameterValue, 'Retire a pilot owner and publish the next catalog')
            break
        }
        'quipu;pilot;fence' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Exact routed graph IRI')
            [CompletionResult]::new('--revision', '--revision', [CompletionResultType]::ParameterName, 'Catalog revision the fence or reversal is bound to')
            [CompletionResult]::new('--generation', '--generation', [CompletionResultType]::ParameterName, 'Owner generation the fence or reversal is bound to')
            [CompletionResult]::new('--verify', '--verify', [CompletionResultType]::ParameterName, 'Verify the existing fence read-only instead of writing one')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;export-slice' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--tag', '--tag', [CompletionResultType]::ParameterName, 'Snapshot tag, written snapshot:KEY')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Exact routed graph IRI')
            [CompletionResult]::new('--out', '--out', [CompletionResultType]::ParameterName, 'New slice file; an existing file is never overwritten')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;import-slice' {
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--in', '--in', [CompletionResultType]::ParameterName, 'Slice file written by export-slice')
            [CompletionResult]::new('--into', '--into', [CompletionResultType]::ParameterName, 'Graph IRI to land the slice in; given together with --legacy-db')
            [CompletionResult]::new('--legacy-db', '--legacy-db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--at', '--at', [CompletionResultType]::ParameterName, 'RFC 3339 transaction timestamp')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;cutover' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--tag', '--tag', [CompletionResultType]::ParameterName, 'Snapshot tag, written snapshot:KEY')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Exact routed graph IRI')
            [CompletionResult]::new('--revision', '--revision', [CompletionResultType]::ParameterName, 'Catalog revision the fence or reversal is bound to')
            [CompletionResult]::new('--generation', '--generation', [CompletionResultType]::ParameterName, 'Owner generation the fence or reversal is bound to')
            [CompletionResult]::new('--at', '--at', [CompletionResultType]::ParameterName, 'RFC 3339 transaction timestamp')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;catalog' {
            [CompletionResult]::new('--validate', '--validate', [CompletionResultType]::ParameterName, 'Catalog file to validate read-only')
            [CompletionResult]::new('--write', '--write', [CompletionResultType]::ParameterName, 'New catalog file to write; never overwritten')
            [CompletionResult]::new('--from', '--from', [CompletionResultType]::ParameterName, 'Catalog JSON input for --write')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-prepare' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--graph-set', '--graph-set', [CompletionResultType]::ParameterName, 'Graph-set planning catalog')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Exact member graph IRI')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-reverse' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Exact member graph IRI')
            [CompletionResult]::new('--graph-set', '--graph-set', [CompletionResultType]::ParameterName, 'Current graph-set catalog')
            [CompletionResult]::new('--catalog', '--catalog', [CompletionResultType]::ParameterName, 'Live graph catalog file')
            [CompletionResult]::new('--next-catalog', '--next-catalog', [CompletionResultType]::ParameterName, 'Next graph catalog file')
            [CompletionResult]::new('--set-journal', '--set-journal', [CompletionResultType]::ParameterName, 'Graph-set journal file')
            [CompletionResult]::new('--witness-config', '--witness-config', [CompletionResultType]::ParameterName, 'Witness configuration file; credentials live in its 0600 file')
            [CompletionResult]::new('--legacy-witness-config', '--legacy-witness-config', [CompletionResultType]::ParameterName, 'Legacy witness configuration file')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-retire' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--legacy-db', '--legacy-db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--graph-set', '--graph-set', [CompletionResultType]::ParameterName, 'Graph-set planning catalog')
            [CompletionResult]::new('--catalog', '--catalog', [CompletionResultType]::ParameterName, 'Live catalog with --set-journal, original routed plan with --legacy-db')
            [CompletionResult]::new('--next-catalog', '--next-catalog', [CompletionResultType]::ParameterName, 'Successor after reverse')
            [CompletionResult]::new('--set-journal', '--set-journal', [CompletionResultType]::ParameterName, 'Graph-set journal file')
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Protected owner enrollment journal')
            [CompletionResult]::new('--witness-config', '--witness-config', [CompletionResultType]::ParameterName, 'Witness configuration file; credentials live in its 0600 file')
            [CompletionResult]::new('--root-principal', '--root-principal', [CompletionResultType]::ParameterName, 'Root principal authorizing retirement')
            [CompletionResult]::new('--operator', '--operator', [CompletionResultType]::ParameterName, 'Operator principal performing retirement')
            [CompletionResult]::new('--identity-registry', '--identity-registry', [CompletionResultType]::ParameterName, 'Credential registry that verifies the principals')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-status' {
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--graph-set', '--graph-set', [CompletionResultType]::ParameterName, 'Optional planning catalog; refuses when the recorded set changed')
            [CompletionResult]::new('--set-journal', '--set-journal', [CompletionResultType]::ParameterName, 'Graph-set journal file')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-recover' {
            [CompletionResult]::new('--resume', '--resume', [CompletionResultType]::ParameterName, 'First flag, followed by set-admit, set-cutover, set-move, set-reverse or set-retire and its flags')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--graph-set', '--graph-set', [CompletionResultType]::ParameterName, 'Graph-set planning catalog')
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Exact routed graph IRI')
            [CompletionResult]::new('--members', '--members', [CompletionResultType]::ParameterName, 'Member list file')
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Journal file')
            [CompletionResult]::new('--set-journal', '--set-journal', [CompletionResultType]::ParameterName, 'Graph-set journal file')
            [CompletionResult]::new('--catalog', '--catalog', [CompletionResultType]::ParameterName, 'Live graph catalog file')
            [CompletionResult]::new('--next-catalog', '--next-catalog', [CompletionResultType]::ParameterName, 'Next graph catalog file')
            [CompletionResult]::new('--publish-catalog', '--publish-catalog', [CompletionResultType]::ParameterName, 'Catalog file published at cutover')
            [CompletionResult]::new('--legacy-inventory', '--legacy-inventory', [CompletionResultType]::ParameterName, 'Legacy inventory file')
            [CompletionResult]::new('--owner-inventory', '--owner-inventory', [CompletionResultType]::ParameterName, 'Owner inventory file')
            [CompletionResult]::new('--legacy-witness-config', '--legacy-witness-config', [CompletionResultType]::ParameterName, 'Legacy witness configuration file')
            [CompletionResult]::new('--owner-witness-config', '--owner-witness-config', [CompletionResultType]::ParameterName, 'Owner witness configuration file')
            [CompletionResult]::new('--witness-config', '--witness-config', [CompletionResultType]::ParameterName, 'Witness configuration file; credentials live in its 0600 file')
            [CompletionResult]::new('--root-principal', '--root-principal', [CompletionResultType]::ParameterName, 'Root principal authorizing retirement')
            [CompletionResult]::new('--operator', '--operator', [CompletionResultType]::ParameterName, 'Operator principal performing retirement')
            [CompletionResult]::new('--identity-registry', '--identity-registry', [CompletionResultType]::ParameterName, 'Credential registry that verifies the principals')
            [CompletionResult]::new('--abort', '--abort', [CompletionResultType]::ParameterName, 'Abort the interrupted prepare instead of completing it')
            [CompletionResult]::new('--compact-vectors', '--compact-vectors', [CompletionResultType]::ParameterName, 'Refuse an owner file without the mirror that [quipu.search] compact_vectors = true needs')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-cutover' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--graph-set', '--graph-set', [CompletionResultType]::ParameterName, 'Graph-set planning catalog')
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Journal file')
            [CompletionResult]::new('--publish-catalog', '--publish-catalog', [CompletionResultType]::ParameterName, 'Catalog file published at cutover')
            [CompletionResult]::new('--legacy-inventory', '--legacy-inventory', [CompletionResultType]::ParameterName, 'Legacy inventory file')
            [CompletionResult]::new('--owner-inventory', '--owner-inventory', [CompletionResultType]::ParameterName, 'Owner inventory file')
            [CompletionResult]::new('--legacy-witness-config', '--legacy-witness-config', [CompletionResultType]::ParameterName, 'Legacy witness configuration file')
            [CompletionResult]::new('--owner-witness-config', '--owner-witness-config', [CompletionResultType]::ParameterName, 'Owner witness configuration file')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-cutover-status' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--graph-set', '--graph-set', [CompletionResultType]::ParameterName, 'Graph-set planning catalog')
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Journal file')
            [CompletionResult]::new('--publish-catalog', '--publish-catalog', [CompletionResultType]::ParameterName, 'Catalog file published at cutover')
            [CompletionResult]::new('--legacy-inventory', '--legacy-inventory', [CompletionResultType]::ParameterName, 'Legacy inventory file')
            [CompletionResult]::new('--owner-inventory', '--owner-inventory', [CompletionResultType]::ParameterName, 'Owner inventory file')
            [CompletionResult]::new('--legacy-witness-config', '--legacy-witness-config', [CompletionResultType]::ParameterName, 'Legacy witness configuration file')
            [CompletionResult]::new('--owner-witness-config', '--owner-witness-config', [CompletionResultType]::ParameterName, 'Owner witness configuration file')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-admit' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--graph-set', '--graph-set', [CompletionResultType]::ParameterName, 'Graph-set planning catalog')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Exact member graph IRI')
            [CompletionResult]::new('--members', '--members', [CompletionResultType]::ParameterName, 'Member list file')
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Journal file')
            [CompletionResult]::new('--legacy-inventory', '--legacy-inventory', [CompletionResultType]::ParameterName, 'Legacy inventory file')
            [CompletionResult]::new('--owner-inventory', '--owner-inventory', [CompletionResultType]::ParameterName, 'Owner inventory file')
            [CompletionResult]::new('--legacy-witness-config', '--legacy-witness-config', [CompletionResultType]::ParameterName, 'Legacy witness configuration file')
            [CompletionResult]::new('--owner-witness-config', '--owner-witness-config', [CompletionResultType]::ParameterName, 'Owner witness configuration file')
            [CompletionResult]::new('--compact-vectors', '--compact-vectors', [CompletionResultType]::ParameterName, 'Refuse an owner file without the mirror that [quipu.search] compact_vectors = true needs')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-move' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--graph-set', '--graph-set', [CompletionResultType]::ParameterName, 'Graph-set planning catalog')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Exact member graph IRI')
            [CompletionResult]::new('--members', '--members', [CompletionResultType]::ParameterName, 'Member list file')
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Journal file')
            [CompletionResult]::new('--publish-catalog', '--publish-catalog', [CompletionResultType]::ParameterName, 'Catalog file published at cutover')
            [CompletionResult]::new('--legacy-inventory', '--legacy-inventory', [CompletionResultType]::ParameterName, 'Legacy inventory file')
            [CompletionResult]::new('--owner-inventory', '--owner-inventory', [CompletionResultType]::ParameterName, 'Owner inventory file')
            [CompletionResult]::new('--legacy-witness-config', '--legacy-witness-config', [CompletionResultType]::ParameterName, 'Legacy witness configuration file')
            [CompletionResult]::new('--owner-witness-config', '--owner-witness-config', [CompletionResultType]::ParameterName, 'Owner witness configuration file')
            [CompletionResult]::new('--compact-vectors', '--compact-vectors', [CompletionResultType]::ParameterName, 'Refuse an owner file without the mirror that [quipu.search] compact_vectors = true needs')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;read-policy' {
            [CompletionResult]::new('--file', '--file', [CompletionResultType]::ParameterName, 'Absolute policy file in a private owner directory')
            [CompletionResult]::new('--owner', '--owner', [CompletionResultType]::ParameterName, 'Owner IRI the policy belongs to')
            [CompletionResult]::new('--grant-file', '--grant-file', [CompletionResultType]::ParameterName, 'Protected absolute 0600 read-grant JSON file')
            [CompletionResult]::new('--source', '--source', [CompletionResultType]::ParameterName, 'Provenance source recorded with the grant')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;enroll' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Store file to enroll')
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Journal file')
            [CompletionResult]::new('--unit', '--unit', [CompletionResultType]::ParameterName, 'Enrollment unit; full-store')
            [CompletionResult]::new('--principal', '--principal', [CompletionResultType]::ParameterName, 'Owner principal to enroll')
            [CompletionResult]::new('--witness-config', '--witness-config', [CompletionResultType]::ParameterName, 'Witness configuration file; credentials live in its 0600 file')
            [CompletionResult]::new('--identity-registry', '--identity-registry', [CompletionResultType]::ParameterName, 'Credential registry that verifies the principals')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;reverse' {
            [CompletionResult]::new('--db', '--db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Exact routed graph IRI')
            [CompletionResult]::new('--revision', '--revision', [CompletionResultType]::ParameterName, 'Catalog revision the fence or reversal is bound to')
            [CompletionResult]::new('--generation', '--generation', [CompletionResultType]::ParameterName, 'Owner generation the fence or reversal is bound to')
            [CompletionResult]::new('--catalog', '--catalog', [CompletionResultType]::ParameterName, 'Live graph catalog file')
            [CompletionResult]::new('--next-catalog', '--next-catalog', [CompletionResultType]::ParameterName, 'Next graph catalog file')
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Journal file')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-activate' {
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Protected owner enrollment journal')
            [CompletionResult]::new('--legacy-db', '--legacy-db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--root-principal', '--root-principal', [CompletionResultType]::ParameterName, 'Root principal authorizing retirement')
            [CompletionResult]::new('--operator', '--operator', [CompletionResultType]::ParameterName, 'Operator principal performing retirement')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--catalog', '--catalog', [CompletionResultType]::ParameterName, 'Original routed graph-set plan')
            [CompletionResult]::new('--next-catalog', '--next-catalog', [CompletionResultType]::ParameterName, 'Published successor after reverse')
            [CompletionResult]::new('--witness-config', '--witness-config', [CompletionResultType]::ParameterName, 'Witness configuration file; credentials live in its 0600 file')
            [CompletionResult]::new('--identity-registry', '--identity-registry', [CompletionResultType]::ParameterName, 'Credential registry that verifies the principals')
            [CompletionResult]::new('--legacy-witness-config', '--legacy-witness-config', [CompletionResultType]::ParameterName, 'Legacy witness configuration file')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;set-write' {
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Protected owner enrollment journal')
            [CompletionResult]::new('--legacy-db', '--legacy-db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--root-principal', '--root-principal', [CompletionResultType]::ParameterName, 'Root principal authorizing retirement')
            [CompletionResult]::new('--operator', '--operator', [CompletionResultType]::ParameterName, 'Operator principal performing retirement')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--catalog', '--catalog', [CompletionResultType]::ParameterName, 'Original routed graph-set plan')
            [CompletionResult]::new('--next-catalog', '--next-catalog', [CompletionResultType]::ParameterName, 'Published successor after reverse')
            [CompletionResult]::new('--witness-config', '--witness-config', [CompletionResultType]::ParameterName, 'Witness configuration file; credentials live in its 0600 file')
            [CompletionResult]::new('--identity-registry', '--identity-registry', [CompletionResultType]::ParameterName, 'Credential registry that verifies the principals')
            [CompletionResult]::new('--legacy-witness-config', '--legacy-witness-config', [CompletionResultType]::ParameterName, 'Legacy witness configuration file')
            [CompletionResult]::new('--authority', '--authority', [CompletionResultType]::ParameterName, 'File containing the expected ownership tuple')
            [CompletionResult]::new('--graph', '--graph', [CompletionResultType]::ParameterName, 'Exact routed graph IRI')
            [CompletionResult]::new('--subject', '--subject', [CompletionResultType]::ParameterName, 'Existing subject IRI')
            [CompletionResult]::new('--predicate', '--predicate', [CompletionResultType]::ParameterName, 'Existing predicate IRI')
            [CompletionResult]::new('--value', '--value', [CompletionResultType]::ParameterName, 'String literal to assert')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'quipu;pilot;retire' {
            [CompletionResult]::new('--journal', '--journal', [CompletionResultType]::ParameterName, 'Journal file')
            [CompletionResult]::new('--legacy-db', '--legacy-db', [CompletionResultType]::ParameterName, 'Legacy store file')
            [CompletionResult]::new('--root-principal', '--root-principal', [CompletionResultType]::ParameterName, 'Root principal authorizing retirement')
            [CompletionResult]::new('--operator', '--operator', [CompletionResultType]::ParameterName, 'Operator principal performing retirement')
            [CompletionResult]::new('--owner-file', '--owner-file', [CompletionResultType]::ParameterName, 'Owner store file')
            [CompletionResult]::new('--catalog', '--catalog', [CompletionResultType]::ParameterName, 'Live graph catalog file')
            [CompletionResult]::new('--next-catalog', '--next-catalog', [CompletionResultType]::ParameterName, 'Next graph catalog file')
            [CompletionResult]::new('--witness-config', '--witness-config', [CompletionResultType]::ParameterName, 'Witness configuration file; credentials live in its 0600 file')
            [CompletionResult]::new('--identity-registry', '--identity-registry', [CompletionResultType]::ParameterName, 'Credential registry that verifies the principals')
            [CompletionResult]::new('--execute', '--execute', [CompletionResultType]::ParameterName, 'Write; without it the verb is a read-only dry run')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
    })

    $completions.Where{ $_.CompletionText -like "$wordToComplete*" } |
        Sort-Object -Property ListItemText
}
