# Summary

[Introduction](README.md)
[Why Quipu](why-quipu.md)

# Getting Started

- [Installation](getting-started/installation.md)
- [Quick Start](getting-started/quick-start.md)
- [Agent Setup](getting-started/agent-setup.md)
- [Agent Primer](getting-started/agent-primer.md)
- [Configuration](getting-started/configuration.md)
- [Coming from TerminusDB](getting-started/coming-from-terminusdb.md)
- [Stable Entity References](reference/namespaces.md)

# Concepts

- [Triples and the Knowledge Graph](concepts/triples.md)
- [The Temporal Model](concepts/temporal-model.md)
- [Named Graphs, Overlays & Datasets](concepts/named-graphs.md)
- [Named graph MCP recipe](recipes/named-graph-mcp.md)
- [Per-graph stores](recipes/per-graph-stores.md)
  - [Pack composition](concepts/pack-composition.md)
- [Graph Labels & the Trust Lattice](concepts/graph-labels.md)
- [Graph Kinds & Deep Freeze](concepts/graph-kinds.md)
- [Governance: Policies, Verdicts & the Write Gate](concepts/governance.md)
- [Security and Access Model](concepts/security-and-access.md)
- [Knowledge Packs](concepts/knowledge-packs.md)
- [Contributor Constellation](concepts/contributor-constellation.md)
- [SHACL Validation](concepts/shacl-validation.md)
- [Domain shapes in practice](concepts/domain-shapes.md)
- [Schema Evolution](concepts/schema-evolution.md)
- [OWL Ontology Layer](concepts/owl.md)
- [The Reasoner](concepts/reasoning.md)
- [Four-valued rule answers](concepts/rule-answers.md)
- [Embeddings and Semantic Search](concepts/embeddings.md)

# Guides

- [Per-identity stores with a shared read-only commons](guides/identity-commons.md)

# Tutorials

- [SPARQL from Zero](tutorials/sparql.md)
- [The Homelab Operator](tutorials/homelab-operator.md)
- [The AI Agent Builder](tutorials/agent-builder.md)
- [The Code Archaeologist](tutorials/code-archaeologist.md)
- [The Knowledge Gardener](tutorials/knowledge-gardener.md)
- [The Rule Builder](tutorials/rule-builder.md)

# Reference

- [Breaking changes and corrections](reference/breaking-changes.md)
- [CLI Commands](reference/cli.md)
  - [Competency contracts](reference/competency.md)
  - [CLI Command Index](reference/cli-commands.md)
- [CLI: Sharing & Legacy Packs](reference/cli-sharing.md)
- [DataBooks](reference/databooks.md)
- [Render graph data into files](reference/render.md)
- [REST API](reference/rest-api.md)
- [Strict RDF Term Responses (v2)](reference/rdf-terms-v2.md)
- [Scoped machine writers](reference/scoped-writers.md)
  - [Scoped current reads](reference/scoped-reads.md)
  - [Central composed reads](reference/central-composed-reads.md)
- [Required session keys](reference/session-keys.md)
- [Atomic source acquisition](reference/acquisition.md)
- [Explicit substring search](reference/substring-search.md)
- [Ranked text matching](reference/text-match.md)
- [Python Client](reference/python-client.md)
- [Typed Query Builders](reference/query-builder.md)
- [MCP Tools](reference/mcp-tools.md)
  - [MCP Tool Index](reference/mcp-tool-index.md)
- [Reasoner](reference/reasoner.md)
- [Rust API](reference/api.md)

# Sharing & Federation

- [Sharing & Federation](sharing/index.md)
  - [Aligning concepts across graphs](sharing/align.md)
  - [Reconciling a failed merge](sharing/reconcile.md)
  - [Mini transaction declarations](sharing/mini.md)

# Architecture

- [EAVT Fact Log](architecture/eavt.md)
- [Change Feed](architecture/change-feed.md)
- [Committed Feed Streams](architecture/event-stream.md)
- [RDF Data Model](architecture/rdf.md)
- [SPARQL Engine](architecture/sparql.md)
- [The In-Memory Read Model](architecture/read-model.md)
- [SHACL Validation](architecture/shacl.md)
- [Episode Ingestion](architecture/episodes.md)
- [Vector Search](architecture/vector-search.md)
- [LanceDB Vector Backend](architecture/lancedb.md)
- [Context Pipeline](architecture/context-pipeline.md)
- [Graph Projection](architecture/graph-projection.md)
- [Entity Resolution](architecture/entity-resolution.md)
- [Multi-DB Composition](architecture/multi-db.md)
- [Federation](architecture/federation.md)

# Recipes

- [Impact Analysis](recipes/impact-analysis.md)
- [Incident Correlation](recipes/incident-correlation.md)
- [Knowledge Ingestion](recipes/knowledge-ingestion.md)
- [Bulk Loads & Migrations](recipes/bulk-loads.md)
- [Offline Graph-set Preparation](recipes/graph-set-preparation.md)
- [Coherent RDF Chunks](recipes/asof-rdf-chunks.md)

# Benchmarks

- [Public Benchmarks](benchmarks/README.md)
  - [SPARQL 1.1 Conformance](benchmarks/conformance.md)
  - [Agent-run branches](benchmarks/agent-branches.md)

# Operations

- [Read concurrency: pool, processes, replicas](reference/read-concurrency.md)
- [Write refusal accounting](reference/write-refusals.md)
- [Strict neighborhood search](reference/neighborhood-search.md)
- [Search outcome accounting](reference/search-outcomes.md)
- [CI/CD and Releases](architecture/ci-cd.md)
- [Contributing](reference/contributing.md)
  - [Your first contribution](reference/first-contribution.md)
- [Related work](reference/related-work.md)

# Map

- [Docs map](docs-map.md)

- [Workflow processing](reference/workflow-processing.md)
