# Stable entity references and namespaces

An IRI identifies an entity, rather than its mutable display label or the store
that currently knows it. Link to the role when you mean a job; link to the host
when you mean the hardware. Renaming a label does not change an IRI. Existing
IRIs retain their meaning; this feature does not infer sameAs or migrate data.

## Published stack vocabularies

The stack publishes vocabulary IRIs under `https://w3id.org/intigraph/`.
These vocabulary namespaces identify classes and properties; they are separate
from the entity namespaces configured below. Use the stable links when citing
terms across repositories:

| Vocabulary | Namespace |
| --- | --- |
| Camayoc: code-entities | [https://w3id.org/intigraph/camayoc/code-entities/ns#](https://w3id.org/intigraph/camayoc/code-entities/ns#) |
| Camayoc: core | [https://w3id.org/intigraph/camayoc/core/ns#](https://w3id.org/intigraph/camayoc/core/ns#) |
| Camayoc: delivery | [https://w3id.org/intigraph/camayoc/delivery/ns#](https://w3id.org/intigraph/camayoc/delivery/ns#) |
| Camayoc: homelab-infra | [https://w3id.org/intigraph/camayoc/homelab-infra/ns#](https://w3id.org/intigraph/camayoc/homelab-infra/ns#) |
| Camayoc: personal-media | [https://w3id.org/intigraph/camayoc/personal-media/ns#](https://w3id.org/intigraph/camayoc/personal-media/ns#) |
| Camayoc: session-transcript | [https://w3id.org/intigraph/camayoc/session-transcript/ns#](https://w3id.org/intigraph/camayoc/session-transcript/ns#) |
| Camayoc: software-factory | [https://w3id.org/intigraph/camayoc/software-factory/ns#](https://w3id.org/intigraph/camayoc/software-factory/ns#) |
| Camayoc: usage-breakdown | [https://w3id.org/intigraph/camayoc/usage-breakdown/ns#](https://w3id.org/intigraph/camayoc/usage-breakdown/ns#) |
| Quechua | [https://w3id.org/intigraph/quechua/ns#](https://w3id.org/intigraph/quechua/ns#) |
| Quipu | [https://w3id.org/intigraph/quipu/ns#](https://w3id.org/intigraph/quipu/ns#) |
| Seeds | [https://w3id.org/intigraph/seeds/ns#](https://w3id.org/intigraph/seeds/ns#) |

The resolver serves HTML for browser requests and RDF for an explicit
`Accept: text/turtle` or `Accept: application/ld+json` request. The fragment
identifies a term within the vocabulary and is not sent in the HTTP request.
For example:

```sh
curl -L -H 'Accept: text/turtle' https://w3id.org/intigraph/camayoc/core/ns
```

A public vocabulary snapshot does not establish which pack a local store has
loaded. Use the selected release bundle's manifest and checksums to identify
pack assets and their versions. Renaming pack assets or linking a vocabulary
does not migrate stored data or enable inference. Legacy IRIs retain their
meaning; compatibility requires the explicit aliases and validation behavior
provided by the selected packs and engine. Do not assume that `owl:sameAs`
alone changes SHACL targets or makes every legacy instance validate.

> **Historical** — The proposed [w3id writer rollout](breaking-changes.md#w3id-writer-vocabulary-upgrade-readers-before-writers)
> remains a draft. Publishing the vocabulary does not authorize migration.
> Release readiness requires exact affected versions, target platforms,
> reviewed correction and rollback packets, and recorded review and approval.
> Any rollout requires separate admission. Readers must resolve both legacy
> and canonical terms to one identity before writers switch. Instance and
> signature identities must stay unchanged.

## Configure and list

Declare namespaces in `.bobbin/config.toml` or the normal user config:

```toml
[[quipu.namespaces]]
prefix = "public"
# Defaults: public visibility/audience, opaque keys, this public base.
base_iri = "https://w3id.org/intigraph/"
minting = "opaque"

[[quipu.namespaces]]
prefix = "company"
base_iri = "https://knowledge.example/id/"
visibility = "private"
audience = "org:example"
resolver_url = "https://knowledge.example/entity?iri={iri}"
# Optional exact IRI allowlists; empty means unrestricted.
types = ["https://example.org/vocab/Host"]
graphs = ["urn:quipu:graph:root"]
```

No namespace is registered by an empty config, and the w3id example does not
assert that a redirect has been registered. Use your approved namespace and
resolver target. New namespace declarations default to public; a private
namespace is an explicit option. Neither URLs nor credentials are discovered.

```sh
quipu namespaces list --db local.db
quipu namespaces apply --db local.db
```

Listing applies no namespace policy and writes no registry record. It is not
a read-only open: the CLI opens the store through the ordinary store open
(creating the parent directory and running the usual open-time migrations), so
point it at a copy when the file must stay untouched. `apply` explicitly persists owner declarations in the
reserved `urn:quipu:graph:namespaces` graph. Config and retained policy must
agree; dropping a config entry does not erase retained private policy. Changing
an existing declaration or overlapping its base refuses and needs a separate
explicit migration. Imported graphs do not configure the owner registry.

Registry records use the new
`https://w3id.org/intigraph/vocab/namespaceDeclaration` predicate. Existing
ontology and entity IRIs are preserved; this does not migrate legacy vocabulary.

REST `GET /namespaces` (also `POST /namespaces` with `{}`) and MCP
`quipu_namespaces` expose the same effective list, without applying config.
There is no remote namespace-policy application endpoint.

## Conditional removal and restoration

Listing also returns a store-bound, transaction-bound `registry_hash` receipt.
Any intervening transaction invalidates it.

Remove an unused, retained declaration using a reviewed local-owner request:

```text
qp namespaces remove <request.json>
```

First remove the declaration from local configuration. It remains effective
through the retained registry. Obtain a fresh `qp namespaces list` receipt and
review a request containing `expected_registry_hash` and the complete exact
`namespace` object from that listing, including graph and type selectors.
Unknown request fields are refused. Optional `max_reference_facts` sets an
explicit inventory budget (default 100000); exceeding it refuses as unknown
coverage. Increasing that budget requires reviewing the local operation's cost.

Removal holds the SQLite writer reservation from predecessor comparison through
commit. It refuses allocated terms (including retracted identities), historical
or foreign references, loaded shape references, authenticated request principals,
and attached or frozen stores whose reference coverage is unknown. This narrow
inverse also refuses when **any** local writer or client changeset grant exists,
including a revoked enrollment. Missing grant inventory is an error. It retracts
only the exact declaration through normal transaction admission; dictionary,
identity keys, grants and history are preserved. Private policy and overlapping
base protections continue to apply.

To restore, declare the exact reviewed namespace in local configuration again,
obtain and review a fresh receipt, then use:

```text
qp namespaces apply-if <request.json>
```

Conditional apply refuses a changed predecessor or any additional unregistered
configuration declaration. Restoration requires its own local authorization;
the removal receipt does not authorize a later apply. Neither conditional action
is exposed through HTTP or MCP, and neither fetches a resolver URL. An uncertain
write response requires reading the current registry before taking another action.

## Mint and reference

A mint request selects a registered namespace and a type IRI:

```json
{"namespace":"company","type":"https://example.org/vocab/Host","label":"Compute node"}
```

```sh
quipu entity-ref mint request.json --db local.db
```

Run `namespaces apply` before minting; a declaration alone cannot allocate IDs.
This keeps policy durable if configuration is later removed.

The result contains the committed `iri` and `tx_id`. Opaque keys encode 128 bits
of OS entropy in 26 lower-case base32 characters. Keep the returned IRI;
changing its label does not mint another identity. An uncertain mint response
must be reconciled from retained evidence before another mint: retrying creates
a different entity. Explicit label minting accepts only letters, digits, `-`
and `_`, and never reuses an already allocated key, even after retraction.
Graph/type selectors apply before the normal guarded RDF write.

Authenticated REST `POST /entity_ref` and MCP `quipu_entity_ref` accept the same
fields plus `"action":"mint"`. The `resolve` and `verify` actions share that
same authenticated route: even a resolution needs a credential over HTTP, while
`GET /namespaces` listing follows the ordinary read policy. Existing episode and raw RDF identities remain
compatible; use this registered path when you want new stable identities.

A reference descriptor carries `iri`, optional `source` and optional `asOf`:

```json
{"iri":"https://knowledge.example/id/example-key","source":"pendant-v1","asOf":"2026-10-20T00:00:00Z"}
```

```sh
quipu entity-ref resolve reference.json --db local.db
```

Resolution returns the registered owner resolver and exact reference. It makes
no network requests. Source hints do not establish trust or change identity.
`asOf` is a query parameter, never part of the minted key. The existing entity
page is current-state; use temporal query/history APIs for a historical view.
The descriptor reports this limitation instead of claiming a pinned rendering.

Markdown may link directly to an IRI; frontmatter `entities:` may list IRIs;
code comments may use `quipu: prefix:key` with their registry context. These
references can feed explicit Bobbin/anchor links; no reactor is launched.

## Restricted automation

Owner-local scoped writer enrollment can grant `entity_ref_mint` as a mint-only
operation. Its `mint_scope` binds the exact namespace prefix, retained base IRI
and nonempty type-IRI allowlist, in addition to the existing credential,
principal, graph instance, expiry and revocation checks. The request must select
an explicit graph and `action: mint`. Resolve/verify and broader mutations do
not inherit this authority. The namespace still must be explicitly applied.

This is off by default: an ordinary named credential, a registered namespace,
or an existing graph-write grant is insufficient. Owner enrollment uses the
existing protected local `Store::writer_grant_apply` API; there is no HTTP/MCP
enrollment endpoint. Do not put an automation credential in the operator lane.
Missing or mismatched selectors refuse before key allocation or convergence.
Repeating a known key still requires a current grant. A mint-only grant cannot
also carry update, episode, knot or set authority. Existing grant JSON without
`mint_scope` remains compatible and gains no mint authority.

The data commit retains the existing authority barrier and graph generation
pin. Multiple narrow mint grants can authorize separate selectors on the same
graph; one grant never acquires another namespace or type by inference. This
feature changes no namespace, issues no credential and enables no writer.

## Verify a key reference

Key-minting namespaces bind an IRI to its declared type and ordered key values.
Existing key fields cannot be retracted or replaced through guarded raw writes;
label changes remain allowed. Loaded shapes cannot change or remove an
allocated type's effective key contract, even after the entity is retired.
Use a new identity with supersession links for a changed key.

After an explicit share import/promotion, verification is an optional local step:

```json
{"iri":"https://knowledge.example/id/example-key"}
```

```sh
quipu entity-ref verify reference.json --db local.db
```

REST/MCP use `"action":"verify"`, with `iri` and optional `graph` only. The
receiver's configured/retained key namespace and current local shape must agree
with exactly one live selected type and exactly one correctly typed value per
key field. The computed IRI must match exactly. Success returns `verified:true`;
unknown, missing, ambiguous, wrong-kind or mismatched identities refuse without
writing. No network request, automatic repair or namespace-policy import occurs.
This does not change the share import's acceptance policy or verify historical
views.

## Audience-matched pendants

Public namespace IRIs pass the namespace audience check for any destination;
they still go through every ordinary publication gate below, including the
identifier-policy catalogue. Restricted IRIs can go only to a
matching audience: `org:<group-id>` or `personal:<owner-id>`. Protected owner
configuration binds an actual receiver store ID to that audience:

```toml
[[quipu.namespace_destinations]]
store_id = "the-actual-receiver-store-id"
audience = "org:example"
```

Configure that binding on sender and receiver, and matching namespace policy on
the receiver. Apply the namespace registry on both stores before transfer.
A manifest or request cannot grant membership. Use the receiver's
existing stable store identity, not a copied identity or an invented name.

```sh
quipu share --output team.pendant --no-shapes --db local.db \
  --destination '{"audience":"org:example","store_id":"the-actual-receiver-store-id"}'
quipu import team.pendant --db receiver.db \
  --destination '{"audience":"org:example","store_id":"the-actual-receiver-store-id"}'
```

The existing manifest destination binds that declaration into share identity.
Import checks the actual receiving store ID and its own protected policy before
staging, while retaining ordinary integrity, source, attestation and trust gates.
Matching namespaces travel as policy metadata, never as authority to change the
receiver's configuration. Personal transfers require an explicit matching owner
binding; they are not granted by a generic internal flag.

The existing publication seam examines all emitted files, including predicates,
datatypes, shapes, queries, nested manifest keys/values and escaped IRI spellings.
It refuses mismatched audiences and never rewrites identity. Default outward
publication still requires the existing identifier-policy catalogue. Legacy
`--destination internal` remains internal, but does not prove org membership and
cannot override restricted namespace policy. REST share requests cannot set an
internal destination. Use authorized transfer channels; audience metadata is
not authentication or encryption. Org transfers still run the existing
identifier-policy catalogue, exempting only permitted namespace IRIs in a
private inspection copy; unrelated blocked identifiers continue to refuse.
