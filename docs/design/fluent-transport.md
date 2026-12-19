# Fluent HTTP and CLI adapter

This adapter implements [the fluent contract](fluents-v1-contract.md). It adds
no schema loader, credential issuer or alternate local database write path.
The existing native writer reserves the transaction, binds the authenticated
writer IRI, checks ownership and SHACL, and commits the observation atomically.
Live use still requires the governed fluent vocabulary and a property binding.

`POST /fluent/observations` accepts this closed JSON object, at most 64 KiB:

```json
{
  "graph": "urn:example:graph",
  "fluent": "urn:example:count",
  "event": "urn:example:event:1",
  "subject": "urn:example:subject",
  "predicate": "urn:example:count-predicate",
  "property_shape": "urn:example:count-shape",
  "as_of": "2026-11-12T01:00:00Z",
  "value": {"Integer": 3}
}
```

Use a registered named bearer with an authenticated IRI. Anonymous/open-write
requests and legacy shared credentials without such an IRI are refused.
Restricted writer credentials retain their existing route restrictions.
Caller-supplied `writer`, transaction and recording-time fields are rejected.
The graph must already exist and its property shape must select the subject.
Sum values are increments. Latest/set can use `{"Term": "<urn:example:value>"}`.

Success returns `{"tx": 123}`. Repeating the same event and content returns the
original transaction without appending another observation. Changing an
existing event's content is refused. A transport timeout is indeterminate:
retain the event ID and bytes for an idempotent retry.

`GET /fluent/current?graph=<IRI>&fluent=<IRI>` derives the declared policy's
current value, producing event IDs, producing transaction IDs and store snapshot
transaction. An unknown fluent or graph refuses. This read creates nothing.
It takes the server's ordinary read authentication; the scoped tenant-read
profile does not serve it. It reads the current value
in source order; domain valid-time selection is not served.

There is no subscription to fluent changes. The subscription is deferred,
and `GET /feed/ws` refuses `{"feed":"fluent"}`. Its prerequisites are in
source: per-graph subscription authorization, cursor resume and the hub
split. Follow the change stream for the fluent's graph and re-read
`GET /fluent/current`. That stream resumes from its last delivered cursor and
is authorized per graph. The design and the ranked list of remaining deltas
are in [stream filters, section 6](stream-filters.md#6-fluent-value-subscriptions-deferred-not-built).

The CLI requires the `remote` feature and an explicit server origin:

```sh
quipu fluent append observation.json --server https://example.org
quipu fluent current --server https://example.org --graph urn:example:graph --fluent urn:example:count
```

The append credential comes from `QUIPU_AUTH_TOKEN`, then
`QUIPU_AUTH_TOKEN_FILE`; credentials never appear in command arguments.
`current` sends a bearer only when one of those variables is set, for servers
that require read authentication. The CLI calls these HTTP routes only, refuses
`--db`, disables redirects, refuses an append file over 64 KiB and a response
over 1 MiB, and uses a 30-second transport timeout. A transport failure
prints that the outcome may be indeterminate. A build without the `remote`
feature refuses every `fluent` command.
