# Secret screening on governed writes

> Created: 2026-12-24
> Status: DESIGN. This page changes no runtime behaviour and adds no
> configuration key yet. The keys it names are proposals.
> Checked against `main` at `ba0d1980`.
> Related: [policy-edit-hooks.md](policy-edit-hooks.md),
> [durable-knot-completion.md](durable-knot-completion.md),
> [standard-share-artifact.md](standard-share-artifact.md),
> [change feed](../book/src/architecture/change-feed.md)

## Problem

An agent or a script sometimes pastes a credential into a write. Typical
cases are a token copied from a shell into an episode body, a connection
string kept in a configuration note, or a URL that carries an access key in
its query string. Quipu keeps history: an asserted fact stays in the log
after it is retracted, it shows up in `/changes` and `/events`, it is copied
to replicas and into shares, and it can be indexed for search. A secret that
gets past the write path is therefore hard to remove completely. Removing it
needs history surgery and an epoch change for every follower.

Today a store has no check of its own. A search of `src/store` and the server
write routes at `ba0d1980` found no content screen on incoming writes. The
nearest mechanism is the outward share scrub in
[`src/share_scrub.rs`](../../src/share_scrub.rs). It refuses an outbound
share whose bytes match a block-tier `aegis:InternalIdentifierPattern` rule.
That check runs on export only, after the value is already in the log.

This design adds an opt-in screen that refuses such a write before anything
from it is stored. It covers the store only. A client-side rule about
personal data is a separate design and is not changed here. The two can run
together: the client rule stops a write before it leaves the agent, and this
screen covers every client, including ones that have no rule.

The observations behind this page come from isolated fixtures. How often this
happens on production stores is not known. A rollout should start by
measuring it, as described under [Rollout](#rollout).

## Decisions

| # | Question | Decision |
|---|---|---|
| 1 | Default | Off. A store screens nothing until an operator enables it |
| 2 | Where it runs | At the start of every governed write path, before the first durable side effect, plus one backstop in the store write gate |
| 3 | What it matches | Governed pattern rules held as data, with structural checks. Entropy alone never refuses a write |
| 4 | What a refusal says | The rule, the position and a keyed fingerprint. Never the value or any part of it |
| 5 | What it does not screen | Retractions, replica apply, verbatim history replays and reads |
| 6 | Rollback | Turn the switch off. Screening only refuses, so no data migration is needed in either direction |

## Write paths and where each one first stores data

Screening has to happen before the first durable side effect of a request,
not only at commit. Several paths store the request before the transaction
starts:

| Path | First durable side effect today | Screen before |
|---|---|---|
| `POST /knot`, MCP `quipu_knot`, `quipu knot` | The `knot_attempts` journal stores the canonical body when a completion ticket is used | Journal insert |
| `POST /update` | The `update_attempts` journal stores the body under the same fence | Journal insert |
| `POST /episode`, `/set`, `/current`, `/cas`, `/patch`, `/predicate/cas` | Term interning and fact staging inside the transaction savepoint | Datum staging |
| `POST /import`, `/import/promote`, `/mini/promote` | `import_reviews.payload` holds an incoming share for review | Review insert |
| `POST /propose`, `/proposals` | `proposals.diff` and `proposals.rationale` | Proposal insert |
| `PUT\|POST /rdf-graph-store`, `POST /ontology`, `/shapes` | Datum staging; shapes and ontologies keep their source text | Parse result, before staging |
| Attested and deck writes | Their challenge and receipt tables, then datum staging | Challenge insert |
| Policy denial on any path | `quarantine_deltas.delta` holds the refused delta when the quarantine is on | The policy gate, because the screen runs first |
| Refusal on any path | The refusal event stores `error.to_string()` | Covered by decision 4 |

Each path calls one shared function on the decoded request. Then a single
backstop runs in `stage_and_guard_window` in
[`src/store/ops.rs`](../../src/store/ops.rs), before the datums are staged.
The backstop catches a path that was added later and never wired to the
screen. It runs before staging, not next to `enforce_write_policies`,
because at that point the datums are already inside the savepoint. SQLite
may write uncommitted pages to the WAL or the journal before a rollback
discards them. Screening before staging keeps the value out of those files.

The screen runs before the policy gate on purpose. If the policy gate refused
first, the denial quarantine would store the full delta and the secret with
it.

## What it matches

Rules are data, in the same way as the outward scrub. An
`aegis:SecretPattern` names a label, a regular expression, an enforcement
tier and optional structural checks:

```turtle
@prefix aegis: <http://aegis.gastown.local/ontology/> .
@prefix rdfs:  <http://www.w3.org/2000/01/rdf-schema#> .

aegis:SyntheticFixtureSecret a aegis:SecretPattern ;
    rdfs:label "synthetic fixture secret" ;
    aegis:regex "QSYNTH_[A-Z2-7]{32}" ;
    aegis:enforcementTier "block" .
```

The pattern above is the test fixture. It looks like no issuer's real format,
so a test cannot be mistaken for a leaked credential and a scanner on the
repository does not need an exception for it.

Rules are read from ROOT and from each named graph as complete rule sets,
with the same query shape as `outward_scrub_patterns`. Statements from
different graphs are never combined into one rule. The compiled set is cached
on the `Store` and rebuilt when a write touches an `aegis:SecretPattern`
subject. This uses the same term-id comparison as the policy registry. An
operator-supplied file can add rules, so that a store can be protected before
its graph holds any.

A rule can be one of three tiers:

- **block** refuses the write.
- **report** commits the write and records a redacted finding. It does not
  protect anything. It exists to measure false positives before a rule is
  moved to block.
- **off** keeps a rule in the catalogue without using it.

The screen reads every string the write would store: literal lexical forms,
IRIs (an access key in a query string is the common case), blank node labels,
episode bodies and source text, proposal rationales, and the graph and source
names. It does not read datatype IRIs or language tags.

### False positives

A screen that refuses ordinary data gets turned off, so the rules need to
avoid the predictable false positives:

| Looks like a secret | Why it is not one | Handling |
|---|---|---|
| A SHA-256 or BLAKE3 hex digest, bare or as `sha256:<hex>` | Content addresses are everywhere in Quipu: shares, receipts, attempt hashes | No rule uses entropy alone. A digest is accepted unless a block rule names its exact shape |
| A UUID, a ULID or a term id | Identifiers | Same |
| Base64 of public material, such as a public key or a signature | Public by design | Rules for keys match the private-key armour and parameters, not base64 runs |
| The words `password` or `token` in prose | Documentation and incident notes | Keyword rules need a key-value shape and a value that passes the rule's checks |
| A redacted placeholder such as `***` or `<redacted>` | Already clean | Never matches |
| A rule's own `aegis:regex` literal | The catalogue must be writable | Values of `aegis:regex` on an `aegis:SecretPattern` subject are exempt, and the rule set is rebuilt after the write |

Structural checks make a rule specific. Examples are a fixed issuer prefix,
an exact length, a checksum the issuer defines, or a key-value context such
as `password=` inside a URL's user information. Entropy can be one condition
of a rule that also has a prefix or a context. It is never a rule by itself,
because a digest has as much entropy as a token.

The required test writes an ordinary SHA-256 digest of a fixed input as a
literal and as `sha256:<hex>` with screening enabled. It expects the write to
commit.

## Redacted diagnostics

A refusal must not repeat the value, because a refusal is logged and stored.
The refusal event records `error.to_string()`, and HTTP clients and logs keep
the response. The screen's error therefore carries only:

- `rule`: the rule's IRI;
- `location`: the datum index, and which part held the match (subject,
  attribute, value, graph or source);
- `span`: the byte offset and length of the match within that string;
- `fingerprint`: an HMAC-SHA-256 of the matched bytes under a per-store key,
  truncated to 16 hex characters.

It never carries the matched bytes, a prefix, a suffix, a masked form, or the
entity IRI when the match is inside that IRI. A plain hash would not be
enough. A short or guessable secret can be found from its unkeyed digest, and
the same digest in two stores would show that the same credential leaked
into both. The HMAC key is created with the store and never leaves it. A
store reconstructed from a share creates its own key, so fingerprints from
different stores cannot be compared.

The HTTP status is `422`, with `reason_code: "secret_screen"`. MCP and CLI
return the same fields. Report-tier findings are written as a
`write.screen_finding` event with the same fields. The tracing span for the
request records the rule and location only.

## What it does not screen

- **Retractions.** `POST /retract`, `/retract/source` and `/episode/retract`
  are the clean-up path. Refusing to retract a fact because it holds a secret
  would block the remedy. A retraction ends a fact. It does not remove it from
  history. Removing it from history is a separate operation, and like any
  operation that removes served history it mints a new log epoch.
- **Replica apply.** A follower copies its leader's committed history. If it
  screened that history it would diverge from the leader and its cursor would
  stop being a prefix of the leader's log. The leader screens. A follower
  configured with stricter rules reports a mismatch and does not drop the
  data.
- **Verbatim replays** of history that is already committed, such as thaw from
  a frozen pack or reconstruction from the store's own share. The data was
  admitted under the rules in force when it was written. To check existing
  data, use the read-only scan below.
- **Reads.** Queries are not screened. A secret already in the store is
  handled by the scan and by removal, not by hiding it in answers.

Imports of someone else's share are screened. That data is new to this store.

## Default behaviour and configuration

The proposed configuration section:

```toml
[quipu.write_screening]
mode = "off"            # off | report | enforce
rules_file = ""         # optional extra rules, loaded at start
```

- `off` (the default): the screen is not called. Existing stores and builds
  behave exactly as before.
- `report`: block-tier rules act as report tier. Use it on a copy of a store,
  or for a short measurement period. It does not protect the store.
- `enforce`: block-tier rules refuse, report-tier rules record.

A read-only scan, `quipu screen --report`, applies the current rules to the
facts already in a store. It prints counts per rule and fingerprints, with no
values, so an operator can see the existing exposure before turning on
`enforce`.

## Rollback

Set `mode = "off"` and restart, or reload configuration where the server
supports it. Screening only refuses writes and records findings, so turning
it off needs no data migration. Turning it on again needs none either. A
write that was refused while it was on was never stored and does not
reappear. A client that wants to send it has to send it again. A bad rule can
be removed with an ordinary retraction of its `aegis:SecretPattern` facts.
Retractions are not screened, so a rule that refuses too much can always be
removed.

## Acceptance test

The implementation lands with one integration test that runs each covered
path with `mode = "enforce"` and the synthetic rule above:

1. Write a literal that contains `QSYNTH_` followed by 32 base32 characters
   generated in the test, through `/knot` with a completion ticket,
   `/update`, `/episode`, `/set`, `/import` and `/propose`. Expect `422` and
   `reason_code: "secret_screen"` on each.
2. Then search the whole SQLite file and its WAL for the generated bytes.
   This covers `facts`, `terms`, `knot_attempts`, `update_attempts`,
   `import_reviews`, `proposals`, `quarantine_deltas` and `events`. Expect no
   match. Also expect no match in the captured tracing output, the HTTP
   response bodies, `GET /changes` and `GET /events`.
3. Check that each refusal names the rule and a 16-hex-character fingerprint,
   and that the fingerprint differs from a plain SHA-256 prefix of the value.
4. Write a SHA-256 hex digest, bare and as `sha256:<hex>`, through the same
   paths. Expect each write to commit and to appear in `/changes`.
5. Repeat step 1 with `mode = "off"` and expect the writes to commit. This
   shows the default is unchanged and that the test exercises the screen, not
   some other refusal.

The test uses no real credential format and no live configuration.

## Rollout

1. Land the screen with `mode = "off"` and the acceptance test.
2. Run `quipu screen --report` against copies of existing stores to measure
   how much is already there.
3. Run `report` mode on a copy and review the findings for false positives.
4. Turn on `enforce` per store, by an operator decision. No store turns it on
   by default.

## Not covered

- Removing secrets already in history. That is a separate procedure, because
  it changes the log epoch for every follower.
- Personal data. A separate client-side rule covers it.
- Detecting credentials in binary blobs and in the vector index. Blobs are
  not decoded. Embeddings are derived after commit, so a refused write never
  reaches the index.
