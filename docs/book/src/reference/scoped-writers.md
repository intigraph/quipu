# Scoped machine writers

Named credentials in `crew_credentials_file` default to **unrestricted operators**.
Setting `"read_only": true` denies writes entirely. A machine that must write
only one graph needs the separate `scoped_writer_credentials_file` profile and
an owner-enrolled write grant. Declared actors and provenance headers cannot
grant authority. Read grants and human WebAuthn enrollment are separate.

## Stored grants and rollback

Before enrolling a grant with a new field, upgrade **every rollback target**
to a version that isolates unreadable stored grants. Until then, omit the new
field. Rolling back to an older version without isolation can stop all scoped
requests of the affected kind. Enrollment still rejects unknown fields.

When Quipu cannot read a stored grant payload as a valid grant, it blocks
every revision of that ID. The cause does not matter: the storage type, the
text encoding, the RDF datatype or language tag, the JSON syntax, an unknown
field or failed validation. The ID comes from the writer row key or the ID
hash in the read revision IRI, never from the payload. Other IDs remain usable
only if the rest of the scan succeeds.

Quipu rejects the entire scan when it cannot trust the ID or the issuer:

- A key is missing or invalid.
- A parsed grant names another ID or revision than its key, even if it also
  fails validation.
- A parsed read grant names another issuer than the policy owner.
- A nonempty read policy has no parsed grant that proves its owner.
- The read policy graph contains an unknown predicate or an incomplete record.

Read policy retains revisions. Even a valid newer revision cannot override
an unreadable or invalid older one, and an unusable withdrawal cannot revive
an older permission. Use a version that understands the complete history to administer
that ID. The writer registry keeps only the current row per ID. An owner can
replace it with a valid higher revision. A blocked full grant leaves any
remaining append restrictions in force. If two overlapping CAS grants
conflicted, blocking one lets the other allow the write by itself, as after a
revocation.

Alert on increases in `quipu_blocked_grant_ids_total` by `kind` (`read` or
`write`). Each scan counts each blocked ID once, so repeated requests can
count the same ID again. Isolation requires no data migration.

Quipu logs each blocked ID once per process, without grant contents. Writer
grants show their ID. Read grants show the SHA-256 hash of their ID, which
`printf %s "$GRANT_ID" | sha256sum` reproduces. The log remembers 1,024 IDs
per kind. On reaching that limit, Quipu logs one notice and sets
`quipu_blocked_grant_id_log_full` to 1 for that `kind`. Later IDs are still
blocked and counted, but no longer logged until restart.

## Conditional writes to one ROOT predicate

To let a machine maintain a single literal, add a dedicated credential to
the version-1 `scoped_writer_credentials_file` described below. Include this
`grant` object alongside its verifier and identity fields.

```json
{
  "kind": "predicate-cas",
  "predicate": "https://quipu.dev/ontology/expiresAt",
  "class_graph": "https://example.org/registry",
  "subject_classes": ["https://example.org/Lease"],
  "datatype": "http://www.w3.org/2001/XMLSchema#dateTime"
}
```

Only this credential can use its grant. It can call
[POST /current and POST /predicate/cas](rest-api.md#post-current-and-post-predicatecas) and
nothing else, including when general reads are open. No graph enrollment
is needed. Remove the credential and reload the server to revoke access.
Omitting the grant selects the ordinary scoped writer profile below.

Use one absolute predicate IRI other than `rdf:type`, 1 to 64 absolute
class IRIs, and the full datatype IRI for `xsd:dateTime` or `xsd:string`.
The subject needs a current, explicit `rdf:type` assertion for at least one
listed class. Omit `class_graph` to check ROOT. To check a single named graph
instead, set `class_graph` to its absolute IRI as shown above. JSON `null` and
the reserved ROOT IRI are invalid. Choose a graph whose type assertions you
trust, since its writers can determine which subjects qualify.

If the class graph moves to its own file, the server warns once per affected
graph at startup without naming principals. Both `/current` and
`/predicate/cas` return `graph_moved`, even with `central_reads` enabled.
The writer checks the graph again under its write reservation.

Neither endpoint falls back to ROOT if the named graph lacks a matching
type, is unreadable or the check times out. Both endpoints read the
predicate value in ROOT and only change that ROOT value. The credential
grants no direct access to the class graph. For expiry, supply an RFC 3339
instant with an offset so the ROOT lapse sweep can process it.

## Enrollment

The serving owner can read an existing committed local graph's enrollment pin
without stopping the listener: `GET /graph/writer-instance?graph=<encoded-IRI>`.
This protected read requires an existing authenticated operator identity even
when ordinary reads or writes are open. Its JSON is exactly
`{store_id, graph, generation}`, from the same owner primitive as
`quipu graph writer-instance`. It creates no graph, grant, term or pin and opens
no second store. Unknown, ROOT, attached, overlay and frozen graphs refuse;
an unknown graph is never permission to create one. Repeat reads remain stable
until a real graph-instance change. Read-only serving does not turn this into
a write. Enrollment itself remains owner-local and separately authorized.

This is local owner administration, not an HTTP or MCP operation. Keep database
files, policy records, and verifier files under owner control. Configure a
normal operator `auth_token` and a separate verifier-only credential registry:

```toml
[quipu.server]
scoped_writer_credentials_file = "/private/scoped-writers.json"
```

The registry uses the same version-1 format as the ordinary named credential
registry: `credential_id`, absolute `principal`, audience `quipu`, and lowercase
`token_sha256`. Never put bearer plaintext in a registry or grant file. Empty,
unreadable, malformed, or overlapping scoped registries refuse startup.
Credential identifiers and verifiers must be disjoint from ordinary named,
replication, current-shared, and active previous-shared credentials. This
profile cannot be combined with scoped reads, strict session keys, a replica,
or a relay. Existing operator profiles remain unrestricted.

Register the intended committed graph using normal owner tools. Observe its
instance from the **actual destination database**:

```sh
quipu graph writer-instance 'https://example.org/graphs/answers' --db data.db
```

Copy the returned object verbatim into the grant's `instance`. Do not infer
identity from a graph IRI or creation timestamp. A version-1 grant has these
fields:

```json
{
  "version": 1,
  "id": "answers-writer",
  "principal": "https://example.org/agents/curator",
  "credential_id": "curator-1",
  "instance": {
    "store_id": "<observed store_id>",
    "graph": "https://example.org/graphs/answers",
    "generation": "<observed generation>"
  },
  "operations": ["update"],
  "valid_from": 1793836800,
  "valid_until": 1793923200,
  "revision": 1,
  "revoked": false
}
```

Choose a current, bounded validity interval in UTC Unix seconds, then apply the
owner-reviewed file:

```sh
quipu graph writer-grant grant.json --db data.db
```

Only a strictly higher revision can replace a grant. To withdraw it, apply a
higher revision with `revoked: true`; withdrawal also works after the graph has
disappeared. It takes effect without restarting the listener. A write already
inside the commit barrier may finish before withdrawal completes. Once
withdrawal returns, an older authorization cannot commit afterward. Reusing a
withdrawn identifier at an older revision is refused. Credential registry
changes themselves require a listener restart.

## Request behavior

Invalid credentials return 401. Authenticated scoped writes without a matching
current grant return 403, regardless of `governance.enforce_authority`. Matching
requires the authenticated principal, credential identifier, operation, store
identity, graph instance, and validity interval. Ordinary governance, SHACL,
ownership, and human-attestation protection still apply.

`POST /update` accepts statically named graph targets in INSERT/DELETE data or
conditional DELETE/INSERT templates. Every mutation target must be granted,
including a foreign template whose WHERE would match nothing. The HTTP route
collects the request's static target graphs itself (1 to 64; zero or more than
64 refuse). Each stored grant pins one graph instance, so a multi-graph request
is authorized by combining separate grants: every target graph needs its own
current grant for the same principal, credential and operation, and the
combined capability expires at the earliest of their expiries. A missing grant
for any one target refuses the whole request before evaluation or term
interning. Default-graph, variable-graph, graph-management, and unprovable
mutation targets are refused.
This is write authorization; it does not grant or restrict read access.

`POST /episode` and `POST /knot` require an explicit, already registered, granted
committed destination graph. Snapshot replacement cannot widen it. Scoped
episodes resolve inside the writer barrier. Scoped writes do not perform a
second global embedding update after their graph transaction; index maintenance
remains an operator operation.

`POST /fluent/observations` requires the `fluent_append` operation on a grant
for the request's `graph`. The append runs inside the same writer barrier and
transaction as the other scoped routes, and records the scoped principal as the
observation writer. A ROOT or ungranted graph is refused before any store work.
The fluent schema, property-shape binding and event-identity checks are
unchanged.

## Predicate-scoped append (`comment_append`)

A `knot` grant covers its whole graph: it can edit or close any item there.
A producer that may only add comments and labels to work items needs the
narrower `comment_append` operation instead. It must be the grant's only
operation, and the grant must carry an `append_scope`. For example, a Seeds
comment node and an item label use these selectors.

```json
{
  "operations": ["comment_append"],
  "append_scope": {
    "subject_prefix": "https://seeds.local/item/",
    "predicates": [
      "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
      "https://schema.org/parentItem",
      "https://schema.org/position",
      "https://schema.org/author",
      "https://schema.org/dateCreated",
      "https://schema.org/text",
      "https://schema.org/keywords"
    ]
  }
}
```

`subject_prefix` is an absolute IRI. `predicates` holds 1 to 64 absolute
IRIs, matched exactly. An `append_scope` on any other grant is refused at
enrollment.

The grant serves `POST /knot` on its graph only. Every fact in the write must
be a plain assertion whose predicate is in the allow-list and whose subject
starts with the prefix and is longer than it. One fact outside that scope
refuses the whole request with 403 before anything commits. Refused writes
include other predicates such as status or title, other subjects, other
graphs, snapshot replacement, inferred additions and implicit retractions.
`/update`, `/episode` and every other route are refused for this
grant. If the same principal also holds a full `knot` grant on the graph, the
full grant applies. Enrollment, validity and withdrawal by a higher revoked
revision work as for any other grant. Withdraw any broader grant with a
higher revoked revision before enabling the narrow grant under its own ID.
The selectors constrain subjects and predicates only. Use shapes for object
constraints, comment structure and item state.

## Conditional additions

`POST /cas` appends facts to one existing subject and one empty child in the
same named graph. The owner selects which predicates may be added and which
two predicates the server manages. Use the normal grant envelope above with
these operation fields.

```json
{
  "operations": ["cas"],
  "cas_scope": {
    "subject_prefix": "urn:record:",
    "predicates": ["urn:tag", "urn:text", "urn:parent"],
    "revision_predicate": "urn:rev",
    "modified_predicate": "urn:modified"
  }
}
```

The grant must contain only `cas`. Its normal graph pin, validity, revision
and withdrawal rules apply. The prefix and 1 to 64 allowed predicates must
be absolute IRIs. The two metadata IRIs must differ and neither may appear
in the allow-list. A single scope must cover every addition.

For a client that already holds a scoped `update` grant, the owner can enable
this endpoint for that graph in the server configuration and restart the
listener. This policy grants no credentials or graph access. It applies only
to current `update` holders on that graph. Without it an `update` grant alone
cannot use `/cas`. A dedicated `cas` grant needs no configuration entry.
Remove broader access separately when migration is complete.

```toml
[quipu.server.update_cas."urn:g:a"]
subject_prefix = "urn:record:"
predicates = ["urn:tag", "urn:text", "urn:parent"]
revision_predicate = "urn:rev"
modified_predicate = "urn:modified"
```

Send a scoped bearer and `Content-Type: application/json`. The request body
limit is 65,536 bytes. For a parent at integer revision 7, the following
request attempts to fill child slot 1 and add a tag.

```json
{
  "graph": "urn:g:a",
  "subject": "urn:record:1",
  "expected_revision": 7,
  "absent_subject": "urn:record:1/entry/1",
  "additions": [
    {"subject": "urn:record:1", "predicate": "urn:tag", "value": {"string": "yes"}},
    {"subject": "urn:record:1/entry/1", "predicate": "urn:text", "value": {"string": "hello"}},
    {"subject": "urn:record:1/entry/1", "predicate": "urn:parent", "value": {"iri": "urn:record:1"}}
  ]
}
```

The parent must extend the prefix. The child must start with the parent IRI
followed by `/` and a nonempty suffix. Only those two subjects are writable.
Supply 1 to 256 additions, including at least one on the child. Each value
has exactly one key, either `string`, `integer` (signed 64-bit), `iri`
(absolute), or `date_time` (RFC 3339 string). Deletes, extra fields, caller
metadata and `X-Quipu-Write-Id` are refused.

The writer checks the exact current revision, requires no current assertions
on the child and at most one modified value, then applies the additions,
increments the revision once and sets a UTC `xsd:dateTime` in one transaction.
The expected revision must be nonnegative and leave room for a signed 64-bit
increment. Success returns HTTP 200 with the local transaction ID and new
metadata.

```json
{"tx": 42, "revision": 8, "modified": "2026-01-01T12:00:00Z"}
```

HTTP 409 with `{"error":"conflict"}` means the precondition failed. No
additions or metadata changes committed for that request. After a lost
response, retrying the same committed request conflicts too. Read the parent
and child through an authorized reader to reconcile the intended facts before
deciding whether to issue a new request. A conflict alone cannot identify
the winner. Treat HTTP 403 as a refusal. Never retry through a broader
mutation route.

## Other routes and responses

`/set` currently writes ROOT only and is refused for scoped credentials, even
when supplied a `graph` field. The write routes a scoped credential can reach
are exactly `/update`, `/episode`, `/knot`, `/owner/knot` and
`/owner/knot/seal` (both `knot` operations), `/entity_ref` (the mint-only
`entity_ref_mint` operation) and `/fluent/observations`, each still needing a
matching grant. Every other mutation route, including `/update/seal`, graph
creation, deletion, labeling, import, patch, and policy enrollment, is refused
with 403.
ROOT, overlay graphs, attached graphs, and frozen graphs cannot be enrolled.

Conditional `/update` retains its ordinary report: asserted/retracted counts,
per-graph transactions, and a null transaction for no change. Bearers are not
one-shot signatures. Retrying the same properly conditional update after a lost
response reports no change; use its conditional state test for idempotency.
Human challenge, nonce, replay, and receipt rules are unchanged. Server-generated
signed policy verdicts and metadata-only refusal events wait for the outer data
transaction to resolve and can persist after rejected data rolls back. They are
server audit records, not a caller capability to write ROOT; caller actor/source
strings cannot select that internal path.

## Graph identity and recovery

An additive migration creates random local graph-instance generations and empty
policy tables; it grants nothing. The published generation also binds the local store epoch, so explicit owner
adoption invalidates old grants even when the lineage store ID is preserved.
Registry replacement, deletion/recreation,
relabeling, and other registry updates invalidate the pin. A repeat registration
that does not change a registry row keeps the pin. Re-observe and explicitly
re-enroll after an intentional identity change.

Grants and instance pins are excluded from reconstruction shares. Restored or
respaced stores require fresh observation and enrollment; imported RDF cannot
install authority. A raw filesystem copy retains policy records and lineage identity, but normal
ownership checks and in-place adoption refuse the copy. Explicit restore to a
new path changes the epoch and invalidates old graph grants. Re-enroll after restore.
Do not distribute a raw database as an untrusted data share.

Source rollback is an ordinary reviewed revert. Never move a restricted bearer
into an unrestricted registry to recover service. Withdraw its grant or remove
its verifier and restart, then use separately authorized operator recovery.

## Enrolled pilot startup initializer

An enabled `[quipu.ingest_pilot]` may opt into the trusted initializer with
`[quipu.ingest_pilot.writer_grant]` containing absolute `enrollment_file` and
`receipt_file` paths. Omission reads no enrollment file and installs no grant.
This is a startup operation on the admitted S1 owner handle, with no new HTTP
route or standalone database opener. It does not issue or retrieve a bearer.

The owner-only JSON packet contains `version: 1`, `catalog_revision`,
`owner_generation`, `policy`, and `grant` (the existing native WriteGrant JSON).
Only one live, non-revoked, Knot-only grant without mint authority is accepted.
Its graph instance must equal the admitted owner's actual instance, and its
principal and credential ID must identify exactly one entry in the configured
`scoped_writer_credentials_file`. Other principals may share that registry,
but the pilot principal must not have a second credential. Co-location does not
combine grants: each authenticated identity still needs its own current grant. An authenticated operator profile is required.
The catalog revision, numeric route generation and installed policy are checked
separately from the opaque graph-instance generation. All three file identities
(registry, packet and receipt) must be separate from the owner's data, inventory
and witness credential files. Enrollment, registry, inventory and witness
credentials must remain present at the isolation check. The receipt parent and
any existing receipt must belong to the effective UID.

**An expired packet does not block startup.** Every configuration check above
still refuses startup when it fails. Expiry alone does not: a packet that
passes every check but whose grant has expired is not installed, startup
continues, and pilot writes are refused until a renewed packet is installed at
a later start. The server logs the expiry and records it in the pilot
writer-grant metric. The exception is an expired packet that disagrees with a
stored grant of the same ID; that is a configuration fault and still refuses.

Grant and route binding are committed together under the native SQLite writer
barrier, with the admitted owner's lineage scope held through the physical commit. Restarting with an identical grant and route is idempotent. Changing
any grant payload or route binding requires a strictly higher grant revision;
a missing binding on a pre-existing grant also requires a new revision. The
ordinary `writer_grant_apply` API retains its strict revision behavior. Route
bindings are local authority: shares, replicas and owned copies cannot transfer
initializer replay permission.

After full dataset admission, startup atomically publishes the private receipt
before serving routes. It binds the grant instance, credential, principal,
revision and route pins, with `applied` distinguishing a new enrollment from an
identical restart. A receipt publication failure refuses startup; a committed
grant can be recognized on the next identical attempt. This receipt proves
local enrollment and startup admission, not producer delivery or installation.
Removing this configuration prevents initialization but does not revoke an
already committed grant. Withdrawal uses a newer native revoked grant revision;
the producer switch remains the immediate stop for producer activity.

For a request selecting multiple graphs in one owner, every selected graph needs
its own current grant for the same principal, credential and operation. One
matching grant never covers another graph; revoking any required grant refuses
the whole request before its work runs.
