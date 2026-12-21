# Example: a homelab knowledge graph

A small, **fully synthetic** homelab graph that shows the kinds of questions a Quipu
knowledge graph answers. No real hosts, IPs, credentials, or people — safe to read and run.

Three hosts run six services. Five services have recorded owners. The sixth,
`watchtower`, has none. Two policies document a change in deployment practice.
You can ask about **ownership**, **topology**, **dependency/impact**,
**time-aware policy supersession**, **inventory**, and **provenance**.

## Load it

```bash
quipu episode examples/homelab-graph/episode.json \
  --base-ns http://example.org/homelab/
```

`--base-ns` matters: Quipu has no default namespace. Without the flag the CLI uses
`[quipu] base_ns` from your configuration, and with neither it refuses the write rather
than guess. The queries below assume `http://example.org/homelab/`, so pass that value
even when a configured namespace exists.

Alternatively, start a scratch server with `[quipu] base_ns` set to
`http://example.org/homelab/` and authorize the episode write. This example uses
the default port and a write token in `QUIPU_AUTH_TOKEN` for a server accepting
[bearer authentication](../../docs/book/src/reference/rest-api.md#authentication).

```bash
curl -fsS http://localhost:3030/episode -H "Content-Type: application/json" \
  -H "Authorization: Bearer $QUIPU_AUTH_TOKEN" \
  --data @examples/homelab-graph/episode.json
```

The request body carries no namespace. If the server uses another namespace,
change the `ex:` prefix below to match.

Both methods load the episode into `group_id: example-homelab`. Query the same
store via `POST /query` (`{"query": "..."}`). Prepend these prefixes to each query.

```sparql
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX ex:   <http://example.org/homelab/>
```

## What you can ask

### 1. Ownership — "who owns / who do I ask about X?"

```sparql
SELECT ?owner ?thing WHERE {
  ?o ?p ?t . ?o rdfs:label ?owner . ?t rdfs:label ?thing .
  FILTER(regex(str(?p), "owns"))
}
```

→ 6 rows: `evan` owns photo-app, media-hub, ledger-db; `dana` owns edge-proxy, archive-fs;
`fern` owns policy-gitops-deploys.

Note `fern` owns a **policy**, not a service — ownership here spans both, which is the point:
one question, one answer, no special-casing by kind.

### 2. Topology — "what runs on this host?"

```sparql
SELECT DISTINCT ?svc WHERE {
  ?s ?p ?o . ?s rdfs:label ?svc . ?o rdfs:label ?h .
  FILTER(regex(str(?p), "runs_on")) FILTER(regex(?h, "^aurora$"))
}
```

→ `photo-app`, `media-hub`.

### 3. Dependency / impact — "what breaks if X goes down?"

```sparql
SELECT ?dependent WHERE {
  ?s ?p ?o . ?s rdfs:label ?dependent . ?o rdfs:label ?target .
  FILTER(regex(str(?p), "depends_on")) FILTER(regex(?target, "^ledger-db$"))
}
```

→ `photo-app` depends on `ledger-db` (so a ledger-db outage takes photo-app with it).

### 4. Temporal — "which policy supersedes the old one?"

```sparql
SELECT ?current ?retired WHERE {
  ?a ?p ?b . ?a rdfs:label ?current . ?b rdfs:label ?retired .
  FILTER(regex(str(?p), "supersedes"))
}
```

→ `policy-gitops-deploys` **supersedes** `policy-manual-deploys` according to an explicit edge.

You can also sort the two policies by issue date.

```sparql
SELECT ?policy ?issued WHERE {
  ?p ex:issued_on ?issued . ?p rdfs:label ?policy .
} ORDER BY DESC(?issued)
```

→ 2 rows, newest first: `policy-gitops-deploys` (2025-09-01), then
`policy-manual-deploys` (2025-02-01). Add `LIMIT 1` to see only
the most recently issued policy. It matches the superseding policy in this example.
Sorting by date alone cannot establish which policy is in force.

### 5. Inventory / classification — "list everything of a kind"

```sparql
SELECT DISTINCT ?policy WHERE { ?s ?p ?o . ?s rdfs:label ?policy . FILTER(regex(?policy, "^policy-")) }
```

→ 2 rows: `policy-manual-deploys`, `policy-gitops-deploys`.

The pattern matches each outgoing triple on a policy node. `DISTINCT` collapses
the repeated labels into one row per policy name.

### 6. Provenance — "where did this come from?"

The [episode](episode.json) records `quipu examples/homelab-graph (synthetic)`
as its `source`. The policy issue dates come from the nodes’ `issued_on` properties.

## Why a graph (vs. grep / a wiki)

Ownership, topology, and dependencies are *relationships*. A graph answers "who owns MCP",
"what runs on aurora", and "what supersedes the old policy" directly — instead of hoping a
doc is current and greppable. Add facts as episodes; the answers stay live.
