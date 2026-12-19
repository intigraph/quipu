# Incident Correlation

Recipes for linking incidents to infrastructure, code, and time.

The examples assume a server whose episodes mint IRIs under
`base_ns = "http://aegis.gastown.local/ontology/"` (set under `[quipu]`; see
[Configuration](../getting-started/configuration.md)). Quipu has no default
namespace, and the `ont:` IRIs in the queries below are only correct if
they match the configured one.

## Record the Services

An edge to a name that no node in the store has yet still writes the edge,
to an IRI with no type and no label. Queries that print a service's label
then skip it. Record the services first (or include them as nodes in the
incident episode):

```bash
curl -s localhost:3030/episode -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "name": "service-inventory",
    "source": "inventory-agent",
    "nodes": [
      {"name": "pihole", "type": "Service", "description": "DNS resolver"},
      {"name": "traefik", "type": "Service", "description": "Reverse proxy"},
      {"name": "grafana", "type": "Service", "description": "Dashboards"}
    ],
    "edges": []
  }'
```

## Record an Incident

Ingest an incident as an episode with edges to affected services:

```bash
curl -s localhost:3030/episode -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "name": "inc-2026-04-02-dns",
    "source": "pagerduty-agent",
    "group_id": "incidents",
    "nodes": [
      {
        "name": "inc-dns-outage",
        "type": "Incident",
        "description": "DNS resolution failures across all services",
        "properties": {
          "severity": "P1",
          "started": "2026-04-02T14:30:00Z",
          "resolved": "2026-04-02T16:00:00Z",
          "root_cause": "pihole OOM after update"
        }
      }
    ],
    "edges": [
      {"source": "inc-dns-outage", "target": "pihole", "relation": "causedBy"},
      {"source": "inc-dns-outage", "target": "traefik", "relation": "affected"},
      {"source": "inc-dns-outage", "target": "grafana", "relation": "affected"}
    ]
  }'
```

`started` and `resolved` are stored as plain string properties on the
incident. They say nothing to Quipu's clocks: every fact in the episode
becomes valid at the moment the server accepts the write.

## Query: What Caused This Incident?

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?incident ?cause ?description
WHERE {
  ?incident a ont:Incident .
  ?incident ont:causedBy ?cause .
  ?incident rdfs:comment ?description .
}
```

## Query: What Has Pihole Caused?

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?incident ?desc
WHERE {
  ?incident ont:causedBy <http://aegis.gastown.local/ontology/pihole> .
  ?incident rdfs:comment ?desc .
}
```

## Query: Incident History for a Service

"Show me every incident that affected grafana":

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?incident ?description ?cause
WHERE {
  ?incident ont:affected <http://aegis.gastown.local/ontology/grafana> .
  ?incident rdfs:comment ?description .
  OPTIONAL { ?incident ont:causedBy ?c . ?c rdfs:label ?cause . }
}
```

`?cause` stays unbound when the cause has no label, which is why the
services were recorded first.

## Correlate Incidents with Deployments

If you track deployments as episodes (see [Agent Builder](../tutorials/agent-builder.md)),
you can join an incident to the deployments of the service that caused it.
The join only finds something when both point at the **same** service
node: the Agent Builder deploys `api-service`, so an incident whose
`causedBy` edge targets `api-service` correlates, while the DNS incident
above (caused by `pihole`) does not.

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?incLabel ?deployLabel ?svc
WHERE {
  ?incident a ont:Incident .
  ?incident ont:causedBy ?svc .
  ?deploy a ont:Deployment .
  ?deploy ont:deploys ?svc .
  ?incident rdfs:label ?incLabel .
  ?deploy rdfs:label ?deployLabel .
}
```

Keep the label in its own variable (`?deployLabel`). Binding `?deploy` to
both the deployment IRI and its label literal can never match, so the
query would return no rows.

## Time-Travel: State Before the Incident

"What did the infrastructure look like before things broke?"

```bash
curl -s localhost:3030/query -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "query": "PREFIX ont: <http://aegis.gastown.local/ontology/> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> SELECT ?svc ?host WHERE { ?svc ont:runsOn ?host }",
    "valid_at": "2026-04-02T14:00:00Z"
  }'
```

`valid_at` filters on **valid time**, and an episode's facts become valid
when the server accepts the write. The query therefore returns the
`runsOn` edges that had been recorded through episodes by 14:00 on
April 2, not whatever the incident's `started` property says. Compare this
with the current state to see what changed. To pin "before" to the
incident report itself rather than a clock time, pass `tx` (the
transaction just before the incident episode's `tx_id`) instead of
`valid_at`.

An episode's facts can be written with an earlier valid time only through
the CLI, which accepts `quipu episode --timestamp <ISO-8601>` for backfills.

## Provenance: Which Agent Reported This?

```sparql
PREFIX prov: <http://www.w3.org/ns/prov#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?entity ?episode ?source ?recorded
WHERE {
  ?entity prov:wasGeneratedBy ?ep .
  ?ep rdfs:label ?episode .
  ?ep prov:wasAssociatedWith ?source .
  ?ep prov:generatedAtTime ?recorded .
}
ORDER BY ?source
```

Each episode writes a `prov:Activity` node. The episode's `source` field
becomes `prov:wasAssociatedWith` (a string literal), and the server's write
time becomes `prov:generatedAtTime`. An episode sent without `source` has
no `prov:wasAssociatedWith`, so this query skips its entities; wrap that
line in `OPTIONAL` to keep them.

## Pattern: Incident Dashboard Query

A monitoring agent can run this periodically to build a dashboard:

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?svc ?label (COUNT(?inc) AS ?incidentCount)
WHERE {
  ?inc ont:affected ?svc .
  ?svc rdfs:label ?label .
}
GROUP BY ?svc ?label
ORDER BY DESC(?incidentCount)
```

Services with the most incidents are your reliability hotspots. A service
with no `rdfs:label` drops out of this query, so give every incident target
a node with a label.
