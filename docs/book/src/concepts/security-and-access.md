# Security and Access Model

This page explains who can read and write a Quipu store, what gets signed, and
which protections you have to turn on yourself.

## The short answers

| Question | Answer |
|---|---|
| Are writes signed? | They can be. The server accepts HTTP writes signed with an agent's own key, but does not require signatures by default. |
| Signed with what? | An ed25519 key held by the client. The server stores only the public key. |
| Is any of this on by default? | Mostly not. A new server listens on `127.0.0.1:3030` with reads and writes open. See [the defaults](#what-is-on-by-default). |
| How do I limit what an agent can read? | Give it a separate store that holds only what it needs. See [limiting reads](#limiting-what-an-agent-can-read). |

These controls protect the HTTP server, including its MCP endpoint. Anyone who
can open the database file, for example with the local `quipu` CLI, needs no
credential. Protect the file with operating-system permissions.

## Who can write

A server can identify a writer in four ways. They differ in how much the server
learns about the caller and how far the credential reaches.

| Method | What the client sends | What it can write |
|---|---|---|
| [Shared bearer](../getting-started/configuration.md#zero-downtime-bearer-rotation) (`auth_token`) | One secret token shared by all writers | Everything |
| [Named credential](../reference/rest-api.md#additive-named-credentials) (`crew_credentials_file`) | A token of its own, so the server knows which principal wrote | Everything, or nothing if marked `read_only` |
| [Session key](../reference/cli-sharing.md#registering-a-producer-out-of-band) (`quipu attest`) | A signature over the request; no secret is sent | `/knot`, `/update`, `/episode` and `/graph/create` |
| [Scoped writer](../reference/scoped-writers.md) (`scoped_writer_credentials_file`) | A token that is useless without a matching write grant | Only what its grant names |

Three points are easy to miss:

- **Set `auth_token` to close writes.** Without it, writes stay open even if
  you configure named credentials or enroll session keys.
- **`X-Quipu-Agent` is not identity.** It and the other provenance headers record
  what the caller claims. Only a credential or a signature proves who wrote.
- **Being authenticated is not the end of the check.** The write must still pass
  your [shapes](shacl-validation.md) and any [policies](governance.md) you enforce.

### What a signed write contains

The client signs a short text message describing the request and sends the
signature in the `X-Quipu-Attestation` header. In the current format,
`quipu-write-v2`, the message covers:

- the method, path, content type and SHA-256 hash of the body, so the request
  cannot be altered;
- the key, the session and the introducer who enrolled it;
- the time and a single-use nonce, so the request cannot be replayed. The time
  must be within 300 seconds of the server's clock;
- the receiving store's ID, so a write accepted by one store cannot be relayed
  to another. [`GET /stats`](../reference/rest-api.md#get-stats) reports the ID. A
  file copy of a store keeps the same ID, so this does not separate the copies.

The older `quipu-write-v1` format lacks the store ID. It is still accepted unless
you run `quipu attest require-v2` for that session.

An operator enrolls the public key with `quipu attest register` and must grant
write access explicitly with `--allow-write`. A bad signature is refused with
HTTP 401. The server never falls back to a bearer on the same request.

Signed writes use the REST routes directly. MCP tools authenticate with a bearer,
because the MCP endpoint does not pass signatures on.

If you are writing a client, reproduce the
[published test vector](https://github.com/intigraph/quipu/blob/main/tests/vectors/write-attestation-v2.json)
byte for byte. The bundled [Python client](../reference/python-client.md) does not
sign requests.

To refuse every unsigned request, reads included, turn on
[required session keys](../reference/session-keys.md).

## What else is signed

| What | What the signature shows | What it is checked against |
|---|---|---|
| [Verdicts](governance.md#verdict-signing) | Which verifier judged a policy, and the outcome | A verifier registration endorsed by the trust root |
| [Workflow transitions](governance.md#transition-signatures-at-the-write-gate) | Which agent moved a workflow step | A verifier registration endorsed by the trust root |
| [Shares](../reference/cli-sharing.md#producer-attestation-and-the-three-trust-tiers) (`quipu share --attest`) | Who produced an exported bundle | A session key the receiving store enrolled itself |
| [Human-approved writes](../reference/rest-api.md#attested-writes-post-attestchallenge-post-attestcommit-post-attestreceipt) | That an enrolled person approved this exact content on their device | The enrolled passkey |

The **trust root** is a key that a person enrolls once with
`quipu trust-root bootstrap`. A **verifier registration** is a fact naming a
verifier, its public key and what it may attest. Any writer can add a
registration, but it counts for nothing until a trust-root key signs for it. The
[trust root section](governance.md#the-phase-0-root-of-trust) has the details.

## What is on by default

Settings are under `[quipu.server]` unless the table says otherwise. The
[configuration reference](../getting-started/configuration.md) lists them all.

| Protection | Default | Setting |
|---|---|---|
| Listen on loopback only | **On** | `bind = "127.0.0.1:3030"` |
| Check writes against the shapes you load | **On** in builds with `shacl` | `validate_on_write` in `[quipu.shacl]` |
| Refuse unsigned changes to trust-root-endorsed registrations | **On**, no off switch | None |
| Server key for signing verdicts | **On**; created at first start | `QUIPU_SIGNING_KEY` sets its path |
| Require a bearer for writes | Off | `auth_token` |
| Require a credential for reads | Off | `read_auth = "bearer"` |
| Require a signature on every request | Off | `session_keys = { required = true }` |
| Require `quipu-write-v2` | Off, set per session | `quipu attest require-v2` |
| Scoped writers | Off | `scoped_writer_credentials_file` |
| Scoped reads | Off | `[quipu.server.scoped_reads]` |
| Refuse all writes | Off | `read_only` |
| Human-approved write routes | Off | `attest_http`, plus a switch in the store |
| Enforce policies on writes | Off | `enforce_on_write` in `[quipu.governance]` |
| Verify workflow transition signatures | Off | `verify_transitions` in `[quipu.governance]` |
| Limit graph writes by principal chain | Off | `enforce_authority` in `[quipu.governance]` |

The server has a verdict-signing key from its first start, but it records
write-gate verdicts only once you enforce policies. Shares are signed only when
you pass `--attest`.

## Limiting what an agent can read

**Decide what an agent can read by deciding what is in its store.** A query cannot
return data that the store never held.

1. Give the agent a [mini-Quipu](../sharing/mini.md), a small working copy of
   selected graphs, or a [pendant](../sharing/index.md#pendants-what-the-artifact-is-called),
   a packaged graph with its shapes and queries. A mini copies only its writable
   graphs. Any graph you list as a reference is read from the main store, so list
   only what the agent may see.
2. The agent reads and writes its own copy.
3. You decide what comes back. That decision is the write gate for the main store.
   A mini's changes return through `quipu mini merge` or a signed
   `quipu mini promote`. A pendant is
   [imported into quarantine](../sharing/index.md#receiving-verify-quarantine-promote)
   and reaches the main graph only when someone promotes it.

This works only if the agent cannot also reach the main store. Reads there are
open by default, so set `read_auth = "bearer"` or keep the server off the agent's
network. That setting is all or nothing: a caller with a valid credential can
read every graph.

If several readers must share one server, the opt-in
[scoped reads](../reference/scoped-reads.md) profile limits each named principal
to the graphs in its grant. It is a dedicated read-only server with a small set of
routes, and does not cover search, MCP or live feeds.

[Trust labels](graph-labels.md) and search exclusions do not restrict access. A
caller can still name a graph and read it.

Quipu has no users, groups or roles. If you need them, keep them in an external
system that decides which store or credential each caller gets.

## What ships and what is only proposed

Everything above ships today, though much of it is off by default. These are
designs, not features:

| Proposed | Design |
|---|---|
| Per-graph read permissions beyond the scoped reads profile, including search, feeds, MCP and offline leases | [Graph read authorization](https://github.com/intigraph/quipu/blob/main/docs/design/graph-read-authorization.md) |
| Keys that can sign only for one task and expire with it | [Signing plane, section 6](https://github.com/intigraph/quipu/blob/main/docs/design/signing-plane.md) |
| Signing formats stored as versioned facts | [Signing plane, S2](https://github.com/intigraph/quipu/blob/main/docs/design/signing-plane.md) |
| Requiring several people to approve a trust-root change | [Signing plane, S3](https://github.com/intigraph/quipu/blob/main/docs/design/signing-plane.md) |

Private keys are files on the host that uses them. Quipu does not integrate with
a hardware security module or a secret store.
