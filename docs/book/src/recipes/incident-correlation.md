# Incident Correlation

Recipes for linking incidents to infrastructure, code, and time.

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

### What the episode writes

Node and edge names are minted under the configured `[quipu] base_ns`. Quipu
has no default namespace, and an episode is refused until one is set. The
queries below assume `base_ns = "http://aegis.gastown.local/ontology/"`, so
`pihole` becomes `<http://aegis.gastown.local/ontology/pihole>`. Each node gets its `type`
under that namespace, its `name` as `rdfs:label`, its `description` as
`rdfs:comment`, each property as a literal on `ont:<key>`, and
`prov:wasGeneratedBy` pointing at the episode activity. The activity is
`ont:episode_<name>`, a `prov:Activity` whose `rdfs:label` is the episode name.
The request's `source` is stored on it as the literal `prov:wasAssociatedWith`,
its `group_id` as `ont:groupId`, and the server write time as
`prov:generatedAtTime`. An edge target that is not one of the episode's nodes
(here `pihole`, `traefik`, `grafana`) is referenced by IRI only; this episode
gives it no label or type.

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

## Correlate Incidents with Deployments

If you track deployments as episodes (see [Agent Builder](../tutorials/agent-builder.md)),
you can correlate:

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX prov: <http://www.w3.org/ns/prov#>

SELECT ?incident ?incLabel ?deploy ?deployLabel
WHERE {
  ?incident a ont:Incident ;
            ont:causedBy ?svc ;
            rdfs:label ?incLabel .
  ?deploy a ont:Deployment ;
          ont:deploys ?svc ;
          rdfs:label ?deployLabel .
}
```

The incident and the deployment join on the shared `?svc`. Each label needs its
own variable: reusing `?deploy` for both the deployment and its label would
require an IRI to equal a string, and the query would return nothing.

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

Compare this with the state at incident time to see what changed.

`valid_at` filters by each fact's **valid time**. An `/episode` write has no
`valid_from` field: its facts are valid from the server's write time. So this
query sees the `runsOn` edges that were *written* before 14:00, not what was true
in the world then. The incident's `started` and `resolved` properties are plain
literals and do not move any fact's valid time. To query world time, write the
infrastructure facts through `POST /knot` with an explicit `valid_from`, or record
them as they change.

## Provenance: Which Agent Reported This?

```sparql
PREFIX prov: <http://www.w3.org/ns/prov#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?entity ?episode ?source
WHERE {
  ?entity prov:wasGeneratedBy ?ep .
  ?ep rdfs:label ?episode .
  ?ep prov:wasAssociatedWith ?source .
}
ORDER BY ?source
```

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

Services with the most incidents are your reliability hotspots.
