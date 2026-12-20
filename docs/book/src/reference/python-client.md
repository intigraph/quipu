# Python Client

`quipu-client` is a thin, typed Python client for the [REST API](./rest-api.md),
living in `python/` in the main repository. Standard library only — `urllib`
all the way down, **zero runtime dependencies**, Python >= 3.11. It is a
wrapper, not a re-implementation: request shapes, auth, and error surfaces are
kept honest against the REST reference, and anything not listed here is a call
away with `curl`.

## Local Python engine

For an in-process store instead of HTTP, the separate `quipu-kg` package
provides `import quipu`. It is included in the release source under
[`bindings/python`](https://github.com/intigraph/quipu/tree/quipu-ai-v0.16.6/bindings/python);
build its wheel with the linked README's instructions. It is not yet published
on PyPI. Its initial operation set includes query, export, entity history,
knot, episode, set, retract and shapes; it does not claim full native-tool
parity. Use the REST client below for a database served by `quipu-server`,
rather than opening that same file from the local library.

## Installation

```bash
# from a quipu checkout
pip install ./python
```

## Quick start

```python
from quipu_client import QuipuClient, QuipuError

q = QuipuClient("http://localhost:3030", token="secret-for-writes")

q.health()      # {"status": "ok"}
q.stats()       # {"facts": ..., "entities": ..., "predicates": ...}
q.version()     # {"version", "git_sha", "git_dirty", "features"}
```

**Writes need a bearer token; reads are anonymous unless you opt in.**
`token` is attached as `Authorization: Bearer <token>` on write calls only,
and a client constructed without any credential sends no `Authorization`
header at all. Reads are open only under the server default
(`read_auth = "open"`). A server configured with
[`read_auth = "bearer"`](./rest-api.md#require-credentials-for-reads) refuses
anonymous reads with HTTP 401; pass the separate `read_token` for it:

```python
import os

q = QuipuClient(
    "https://quipu.example",
    token=os.environ["QUIPU_WRITE_TOKEN"],      # writes only
    read_token=os.environ["QUIPU_READ_TOKEN"],  # reads only; never inferred
)
```

`read_token` is attached only to read calls, and `token` is never reused for
reads, so leaving `read_token` unset keeps every read anonymous. The optional
`client_id` / `task_id` constructor arguments become the `X-Quipu-Client` /
`X-Quipu-Task` [attribution headers](./rest-api.md#request-attribution).

**A request that carries a credential never follows a redirect.** `urllib`
would copy the `Authorization` header onto the redirected request whatever its
host, so a credentialed request answered with a 3xx raises `QuipuError` with
that status instead. A request without a credential keeps `urllib`'s default
redirect handling: it follows 301/302/303/307/308 for a GET, and follows
301/302/303 for a POST by re-sending it as a body-less GET.

The client does not sign requests (no write or read attestation headers) and
does not hold session keys; use the [REST API](./rest-api.md) directly for
those. Any endpoint without a method above is likewise a direct REST call.

## Reads

| Method | Endpoint | Returns |
|---|---|---|
| `health()` | `GET /health` | dict |
| `stats()` | `GET /stats` | dict |
| `version()` | `GET /version` | dict |
| `query(query, graph=, valid_at=, tx=, fork=, include_kinds=, federated=)` | `POST /query` | dict |
| `validate(shapes, data)` | `POST /validate` | dict |
| `search(embedding=, query=, limit=, valid_at=, group_ids=, entity_type=)` | `POST /search` | dict |
| `hybrid_search(sparql, embedding, limit=)` | `POST /hybrid_search` | dict |
| `context(query, max_entities=)` | `POST /context` | dict |
| `ask(name=, params=)` | `POST /ask` | `AskResult` (dict when listing the catalog) |
| `export(graph=, group_id=, construct=, format=)` | `POST /export` | `str` — the RDF document itself, not JSON |

Unset optionals are **omitted from the request body entirely**, never sent as
`null` — to `/query`, absent and null are different things (silence never
widens scope). The SPARQL text is the first positional argument, whose keyword
name is `query` (not `sparql`). Pass at most one read clock: the server
refuses `tx` together with `valid_at` or `fork`.

## Writes

| Method | Endpoint | Returns |
|---|---|---|
| `save_query(select, name, description=, dataset=)` | `POST /queries` | dict |
| `knot(turtle, shapes=, timestamp=, valid_from=, actor=, source=, graph=, ...)` | `POST /knot` | `KnotResult(tx_id, count, conforms, valid_from)` |
| `episode(name, nodes=, edges=, replace_snapshot=, source=, timestamp=)` | `POST /episode` | `EpisodeResult(outcome, count, tx_id)` |
| `set(entity, predicate, value, timestamp=, actor=)` | `POST /set` | `SetResult(tx_id, retracted, asserted, ...)` |
| `retract(entity, predicate=, value=, timestamp=, actor=)` | `POST /retract` | `RetractResult(retracted)` |

Every result dataclass keeps the full decoded body in `.raw`.
`save_query` takes a typed `Select` from the
[query builder](query-builder.md) and saves it through the authenticated,
versioned stored-query registry; it never retries or executes the query.

Two REST-doc contracts worth restating because the types encode them:

- **Branch on `EpisodeResult.outcome`, never on `count`.** `unchanged` is a
  successful idempotent retry — re-posting under a new name because
  `count == 0` looked like failure is how duplicate entities get minted.
- **An edge value is `{"iri": ...}`, a bare string is a literal.** `set` and
  `retract` pass `value` through untranslated, so the server's loud 400 for a
  bare IRI-shaped string reaches you as a `QuipuError` with the guidance
  attached.

## Errors: `QuipuError`

Every non-2xx answer that reaches the client raises `QuipuError` — a refusal
is never silent, and never swallowed. The exception is a redirect that
`urllib` follows for an uncredentialed request (see above):

```python
try:
    q.knot(turtle)
except QuipuError as e:
    e.status    # HTTP status code
    e.body      # decoded JSON body (or raw text when not JSON)
    e.reason    # the stable machine-readable field, e.g.
                # "missing_or_invalid_bearer_token" — None if absent
```

A SHACL refusal's feedback payload — which shape, which constraint, which
focus node — arrives intact in `e.body` and in `str(e)`, because that
feedback is the entire point of the refusal.

## Tests

The suite runs against a stdlib `http.server` stub asserting method, path,
headers, and body per call — loopback only, no live Quipu:

```bash
python3 -m pytest python/tests -q
```

Compose immutable queries and save validated definitions with the [typed SPARQL builder](query-builder.md).
