# Quipu Hub: vision for 2027

Status: product vision and proposed design, 2026-11-30.

> **Not shipped (checked against `main`, 2026-12-19).** Nothing in this note is
> implemented. There is no hosted Hub, Hub identity, connector-less flow or Hub
> route in Quipu. The explorer that does ship is the server's built-in UI, with
> assets embedded and routed by `src/server/assets.rs`, plus the static book
> explorer. Every example below is a proposed scenario, not a description of
> current behaviour. This note grants no
runtime, configuration, deployment, credential or publication authority. It
creates no store, route or service. Source claims cite Quipu `main` at
`78eeb472` (2026-11-29) and Camayoc `main` of the same day. Dates beyond the
[public roadmap](https://github.com/intigraph/.github/blob/main/ROADMAP.md) are
proposals and will move.
>
> **What ships, rechecked against `main` on 2026-12-19.** Sections 1 to 8
> describe a hosted service that does not exist. The text below is kept as
> written in 2026-11 as design history; read every example in it as proposed.
>
> - **Not built:** the Hub service and `hub.intigraph.ai`; an OAuth
>   authorization server and GitHub sign-in; the mapping from a login to a
>   resolved person; the connector tools `list_stores`, `list_commands`, `ask`,
>   `run_command` and `list_proposals` (none of these names appear in the
>   source); `stores/<name>/pendant/` and `.quipu/hub.toml`; proposals as pull
>   requests merged by an Action; Data Integrity (`eddsa-rdfc-2022`) proofs;
>   per-store visibility; the nine screens of section 6, which are mock-ups.
> - **Section 4.1 is an outside measurement, not a Quipu feature.** The runner
>   script that was attached to the chat is not in this repository, and Quipu
>   ships no skill or sandbox runner for this route.
> - **Moved since the `78eeb472` snapshot in section 0:**
>   - `commands.ttl` now exists as a share member. `share --competency
>     competency.toml` compiles and seals it beside `queries.ttl`
>     (`src/competency/carriage.rs`, `src/share_transport.rs`; tests in
>     `src/share_competency_tests.rs`; see
>     [cli-sharing.md](../book/src/reference/cli-sharing.md)). Import never
>     runs its commands, and nothing exposes them as tools.
>   - The mini fork now has adapters: the `qp mini` CLI (`src/cli_mini.rs`) and
>     the HTTP routes `/mini/list`, `/mini/recover` and `/mini/hold`
>     (`src/http_auth.rs`). The section 0 row that says "no CLI, HTTP or MCP
>     adapter" is out of date. See [mini.md](../book/src/sharing/mini.md).
>   - Passkeys exist only as a verdict-signing scheme (`qp deck enroll`,
>     `src/verdict_schemes/`). They do not provide Hub identity.
> - **The browser surfaces that do ship** are the server's built-in UI
>   (`ui/`, served by `src/server/assets.rs`; status in
>   [quipu-ui.md](quipu-ui.md)) and the static browser explorer published with
>   the book (`docs/book/src/explore/`, engine in `wasm/explorer/`). Neither
>   is the "store home" of section 6.

Quipu Hub (`hub.intigraph.ai`) is a place to publish a knowledge store, propose
changes to it, and tie other people's stores onto your own. It works the way
GitHub works for code, and it is reachable from the Claude, ChatGPT and Gemini
apps through one connector.

## 0. What already exists

Named by file and symbol, before anything new is proposed.

| Need | Existing art | Surface |
|---|---|---|
| A publishable store | A share (pendant): `export.nt`, `shapes.ttl`, `manifest.json`, `queries.ttl`. `src/share.rs`, `src/cli_pack.rs` | `share`, `import`, `import promote`; `POST /share`, `/import`, `/import/promote` |
| A change as an artifact | Parent-bound delta, ground `DELETE DATA` / `INSERT DATA`. `src/share_delta.rs`; [changeset-format.md](changeset-format.md) | `share --since`, `import delta`; `GET /diff`, `POST /patch` |
| Review and merge | One merge core. `src/merge_core.rs`, `src/share_merge.rs`, `src/store/forks_merge.rs` | `status`, `merge`; `/merge/decisions`, `/merge/resolve`, `/merge/apply` |
| Merge in Git | `src/git_merge_core.rs`; `.gitattributes` maps `**/pendant/export.nt` and `**/pendant/shapes.ttl` to `merge=quipu` | `git-merge`, `merge-driver`, `git-mergetool` |
| A fork in its own file | `src/store/mini_fork.rs`, `mini_quipu_local.rs`, `mini_quipu_merge.rs`, `mini_quipu_retire.rs`; [mini-quipu.md](mini-quipu.md) | Native only at `78eeb472`. CLI contract in [mini-quipu-cli.md](mini-quipu-cli.md). Now has a `qp mini` CLI and `/mini/*` HTTP routes (see the status note above) |
| Signed remote changes | `ClientOverlay`, `client_changeset::master`; [client-changeset-library.md](client-changeset-library.md), [client-master-admission.md](client-master-admission.md) | Source only. Conflict-free ROOT proposals, 10,000-row bound, no route |
| Pointing at other stores | Pointers in the share manifest, `kind = "pack"` or `"endpoint"`, pinned by `sha256` | `share --pointers`, `compose` (reports pointers, never follows them) |
| Reading several stores as one | `FederatedProvider`, `RemoteProvider`, SPARQL `SERVICE`, ATTACH with term spaces, overlays with governed precedence | `/overlay/*`, `/acquire/composed`, federated `POST /query` |
| Saying two things are the same | SSSOM alignment records. [cross-graph-alignment.md](cross-graph-alignment.md) | `/align/propose`, `/align/decide`, `/align/apply` |
| Who produced a store | Three import tiers: `transport`, `claimed`, `attested` | `attest register`; reported on every import |
| Canonical bytes and signatures | Shares must be RDFC-1.0 canonical N-Triples; Ed25519 through `quipu-signing` 0.1.0 | [signing-plane.md](signing-plane.md) |
| Running in a browser | The WebAssembly build with SHACL validation on writes. [wasm-support.md](wasm-support.md) | The explorer |
| Competency questions | Stored queries sealed in `queries.ttl` | `quipu_ask` |
| Commands as data | Camayoc declarative interfaces v0: `interfaces/*.toml` generates CLI, MCP tools, `Command` Turtle and shapes; a command with no competency question is refused | `cy <domain> …`, generated MCP tools |

Designed, not built: [local-sync-mode.md](local-sync-mode.md),
[replica-composition.md](replica-composition.md),
[cross-store-links.md](cross-store-links.md),
[graph-read-authorization.md](graph-read-authorization.md).

Ruled out: a storage trait above SQLite. Too much of the source speaks SQLite
directly for D1, a raw Durable Object SQL interface or a networked SQLite
service to stand in for the store.

## 1. Rulings this design follows

All from Stiwi, 2026-11-29 and 2026-11-30.

1. Staged. Our own use first, with writes. Others later, self-hosted or hosted.
2. The hosted design is "around the store": a snapshot in, changes out as merge
   requests, eventually consistent, able to scale to zero.
3. The service is Quipu Hub at `hub.intigraph.ai`.
4. GitHub-backed at the start, public stores only. Private stores are decided
   later.
5. Text the operator types is a directive and needs no passkey. A passkey is
   required only for decisions made outside the app.
6. Pendants carry commands as well as competency questions, exposed
   automatically as tooling.
7. Signatures follow W3C Verifiable Credential Data Integrity.
8. The first connector prototype runs with no OAuth and serves only a public
   pendant, read-only. Sign-in with GitHub OAuth follows it.
9. For private single-user use, a pendant may simply be carried: attached to a
   chat and queried in the app's own sandbox, with no connector (section 4.1).
10. Every stage names its target use cases. The first is open source
   maintainers coordinating groups of agents; the Alpha Centauri community and
   a single person in a business role are also targets (section 2).

## 2. Who it is for

Every stage names the people it is for, in the same five lines: who, the job,
what they do today, what they use, and how we would know it worked.

### 2.1 Open source maintainers coordinating agents (first target)

- **Who.** A maintainer or small team running several coding agents across one
  or more repositories.
- **Job.** Issue standing rules, hand out work, let agents spread out and
  implement, bring the results back together, and keep every decision findable.
- **Today.** Instruction files per harness, issue trackers and chat threads.
  Each agent's memory is private and is lost with its session.
- **Uses.** Directives, decisions and work items as typed records; a fork per
  agent holding only what its task needs; proposals checked against the
  project's shapes; composing the pendants of upstream projects.
- **Worked when.** An agent that has never seen the project answers "what did
  this project decide about X, and who decided" from its store, and two agents'
  results merge with any conflict returned as a decision for a person.
- **Stage.** January to May on our own stack; June to August on Hub over GitHub.

### 2.2 The Alpha Centauri community (first non-coding target, public)

- **Who.** Players and modders of Sid Meier's Alpha Centauri who keep a mod's
  rules: factions, technologies, units and balance changes.
- **Job.** Agree on what a mod's rules are and why, propose balance changes,
  and keep variants that can still take changes from the base.
- **Today.** Forum threads, chat servers, wikis and rule files edited by hand.
- **Uses.** A public store per mod; shapes that state what a valid faction or
  unit is; proposals with a fact-level diff and a recorded reason; a fork per
  variant; composing a base-rules store with a mod; questions from a chat app
  such as "what changed for this faction in this mod".
- **Worked when.** One modder's balance change is reviewed and merged by
  another with the reason kept, and a variant pulls a base change without
  losing its own.
- **Stage.** June to August, once public stores exist. Stores hold facts about
  rules, not game assets or text.

### 2.3 A person in a business role (single user, no agent platform)

- **Who.** Someone who finds leads or manages relationships and has to
  remember people, organisations and deals at several levels: product, business
  unit, account.
- **Job.** Know who is who, what was said and what comes next, and plan the
  week from it.
- **Today.** A CRM whose fields do not fit, notes, spreadsheets and memory.
- **Uses.** The chat connector and one private store on their own machine,
  installed as a domain kit: people, organisations, deals, levels and next
  steps, with commands such as "record a conversation" and questions such as
  "who do I know at this company at the platform level". No crew, no work-item
  routing and no proposals from others.
- **Worked when.** From a phone they record a conversation in one sentence and
  later get an answer that joins person, organisation, deal and level.
- **Stage.** March to May as a local private store with the connector. This
  is the pattern of Camayoc's private `job` interface: a local store with no
  central server. The lightest form needs no install at all: the pendant is a
  file attached to the chat (section 4.1). Hosting on the Hub waits on private
  stores.

Candidates, not yet targets: standards and vocabulary groups, research
evidence maps, genealogy, investigations, compliance evidence.

## 3. Four primitives

In the holon terms the roadmap uses: a store is a holon with its own writer and
rules; a pendant is the projection it shows outsiders; composing stores is
composing holons; a proposal is a result going back through one boundary, where
that store's shapes are checked.

### 3.1 Identity

- The Hub is the OAuth authorization server for chat-app connectors. Stage 1
  delegates login to GitHub.
- Every write carries a resolved person, mapped by the Hub, never supplied by
  the model.
- A record made from operator text stores that text verbatim. The Hub cannot
  tell operator text from text a model composed, so the verbatim field and the
  chat app's own approval prompt for write tools are the evidence.
- A decision that does not come from operator text (an agent, an API client, a
  scheduled job) waits for a passkey assertion.

### 3.2 Stores

- A store is a pendant in a Git repository, addressed as `owner/store`.
- Directory convention:

```text
my-repo/
  pendant/                 the repository's default store        (exists)
    manifest.json  export.nt  shapes.ttl  queries.ttl  commands.ttl
  stores/<name>/pendant/   further named stores                  (proposed)
  pointers.toml            stores this one composes, hash-pinned (format exists)
  .quipu/hub.toml          visibility, default store, owners     (proposed)
  .quipu/local.db          local cache, never committed          (exists)
```

- `commands.ttl` is new: the `Command` nodes Camayoc already generates, sealed
  by the manifest in the way `queries.ttl` is. (Since built as a share member;
  see the status note at the top.)
- Public entity names follow the released-pendant rule,
  `https://w3id.org/intigraph/<repository>/id/…`. A namespace for user stores
  that survives a rename is open (section 8).

### 3.3 Proposals

- Nobody writes to a published store directly. A change is a parent-bound
  delta, checked against the store's shapes, reviewed and merged.
- In stage 1 a proposal is a pull request that carries the delta. Checks run in
  an Action (`verify`, SHACL, vocabulary admission). The merge runs in an
  Action with Quipu's merge driver, because GitHub's own merge button does not
  run custom merge drivers.
- A conflict is never resolved silently. It is held and returned as a decision
  for a person, as `quipu merge` does today.
- The proposal record (author, base, delta, checks, review, status) is Quipu
  data.

### 3.4 Composition

- A store composes others through pointers. Each composed store keeps its facts
  in its own named graph, so every fact has an owning store.
- Precedence: the owner's facts, then attested stores, then the rest.
- Different IRIs stay different until an alignment is decided.
- **Changes route back to their owners.** An edit made in a composed view is
  split by owning graph into one proposal per target store. Until an upstream
  accepts, the editor's version sits in a local overlay where the editor's
  facts win. When the upstream merges, the pointer moves to the new version,
  which is itself a small change to the composing store.
- There is no atomic change across stores. `mini_fork` refuses a writable set
  that spans home owners (X4). A change touching three stores is three
  proposals that are accepted or rejected independently.

## 4. Commands and questions as tools

Chat apps do not reliably refresh a connector's tool list, and directory review
approves a fixed tool set. So the connector exposes a small stable set and
routes by pendant contents at call time:

| Tool | Does | Kind |
|---|---|---|
| `list_stores` | Stores this login can reach | read |
| `list_commands` | Commands and questions a store declares, with parameters | read |
| `ask` | Answer one of the store's competency questions | read |
| `run_command` | Run one of the store's commands; a write becomes a proposal | write |
| `list_proposals` | Open proposals and what they wait on | read |

Every tool carries a title and a read-only or write annotation. Adding a
command to a pendant makes it available with no reconnect.

### 4.1 Carrying a pendant without a connector

For private single-user use there is a route that hosts nothing: attach the
pendant to a chat and let the assistant query it in its own code sandbox, using
the questions the pendant declares. The data stays in the conversation.

Measured 2026-11-30 in the Claude web app, with the released Quipu repository
pendant (`quipu-ai-v0.19.7`, 2.4 MB archive, 347,247 facts) and a 144-line
runner script attached to a new chat:

- Neither `pyoxigraph` nor `rdflib` was preinstalled; `pip install pyoxigraph`
  succeeded from inside the sandbox.
- The facts loaded in 1.07 s. The `queries.ttl` and `shapes.ttl` hashes matched
  the manifest. The five declared questions were listed, and an undeclared
  question name was refused.
- Outside the app, on a laptop: 0.69 s and about 310 MB with `pyoxigraph`;
  3.55 s and about 530 MB with `rdflib`.

Not measured: the phone apps, ChatGPT, Gemini, a packaged skill, a pendant
much larger than this one, and writes. A write would come back as a delta file
for the person to save, which is the same parent-bound delta as section 3.3.
The route depends on the sandbox reaching a package index; a skill that
carries the engine removes that dependence.

What chat apps do with attached files differs. ChatGPT can hand a connector a
download link for a file the user attached. No evidence was found that Claude
connectors receive attachments, which is why this route runs in the sandbox
and not through a connector.

## 5. Standards

| Purpose | Standard | State in Quipu |
|---|---|---|
| Facts, shapes | RDF, SHACL | Used |
| Canonical form | RDF Dataset Canonicalization (RDFC-1.0) | Required of shares |
| Signatures | Verifiable Credential Data Integrity, `eddsa-rdfc-2022` | To adopt; Ed25519 already used |
| Dataset description, provenance | DCAT, PROV-O, SPDX | In the manifest |
| Change | SPARQL 1.1 Update, restricted | Used |
| Mappings | SSSOM | Used |
| Access modes | Solid Web Access Control: Read, Append, Write, Control | To adopt as vocabulary |
| Policy | ODRL 2.2, as the roadmap states | Alignment target |
| Tools | Model Context Protocol; W3C Thing Description for action shape | Used |

Notes:

- A passkey signs a browser-defined structure, not arbitrary bytes. A passkey
  approval uses the canonical document's hash as the challenge and is stored
  beside the Data Integrity proof, not as one.
- `Append` is the mode for "may propose".
- Intigraph takes part in the W3C Holon Community Group. Joining the W3C Linked
  Web Storage Working Group, which is standardising Solid, is under
  consideration.

Prior art studied: TerminusDB (versioned graph with push and pull; see
[terminusdb-gap-analysis.md](terminusdb-gap-analysis.md)), DBpedia Databus
(a metadata registry that points at files hosted elsewhere), and OBO Foundry
(ontologies kept in GitHub repositories with pull requests and checks).

## 6. Screens

The web interface has seven screens, and two more show the other target use
cases. Rendered mock-ups accompany this note.

1. **Store home.** Tabs for store, proposals, shapes, questions, commands,
   composed stores and history. The four pendant files with counts, the trust
   tier, an ask box, and a button to connect a chat app. Rendered in the
   browser by the WebAssembly build.
2. **Proposal.** A fact-level diff, the checks, any held conflict with its two
   choices, the Data Integrity proof, and the merge action.
3. **Compose.** Composed stores with trust tier, pinned version and freshness;
   alignment candidates to decide; the precedence order.
4. **Connect.** The OAuth consent screen, listing stores and whether the app
   may read or propose.
5. **Explore.** Search across public stores, shapes and questions.
6. **Commands and questions.** What a store can answer and do, as the
   connector sees it.
7. **Routed change.** One edit shown as its per-store proposals and their
   separate states.
8. **A mod community's proposal.** A balance change with its reason, shape
   checks against the base rules, and a required review.
9. **One person, people and deals.** A phone chat that records a conversation
   and answers a question joining person, organisation, deal and level.

## 7. 2027, aligned with the roadmap

| When | Hub milestone | Roadmap item it rests on |
|---|---|---|
| Jan to Feb | Our own connector: typed memory tools from the Claude app into our store | Camayoc interfaces; local sync |
| Mar to May | Proposals on our own stores from a phone; `commands.ttl` in pendants; Data Integrity proofs | Merge-back from local copies; asks from a phone; Yupana grants enforced; Tambo domain kits |
| Jun to Aug (proposed) | Hub over GitHub: sign-in, public stores, proposals as pull requests, checks and merge by Action | Mini-Quipu lifecycle adapter; pendants that write files |
| Sep to Oct (proposed) | Compose and explore: trust tiers, alignment review, search, routed changes | Cross-store links; the data map |
| Nov to Dec (proposed) | Hub-native stores, per-user permissions, private stores if ruled in, directory listings | Per-graph read authorization |

A Tambo domain kit (an interface, its shapes, its stored queries, a policy
template and a pendant) is the installable form of a Hub store.

## 8. Open

1. An IRI namespace for user stores that survives a rename.
2. Private stores. Export scrubs `host` and `session` declarations; there is no
   free-text scrub.
3. Remote proposals beyond conflict-free ROOT changes.
4. The proposal record's shape and where review discussion lives.
5. Whether stage 1 needs any storage of its own beyond GitHub.

## Sources

- [Intigraph roadmap](https://github.com/intigraph/.github/blob/main/ROADMAP.md)
- [RDF Dataset Canonicalization](https://www.w3.org/TR/rdf-canon/)
- [Verifiable Credential Data Integrity](https://www.w3.org/TR/vc-data-integrity/) and the [EdDSA cryptosuites](https://www.w3.org/TR/vc-di-eddsa/)
- [Verifiable Credentials Data Model 2.0](https://www.w3.org/TR/vc-data-model-2.0/)
- [Solid Web Access Control](https://solidproject.org/TR/wac), [Access Control Policies](https://solidproject.org/TR/acp), [Solid-OIDC](https://solidproject.org/TR/oidc)
- [W3C Linked Web Storage Working Group](https://www.w3.org/groups/wg/lws)
- [W3C Holon Community Group](https://www.w3.org/community/holon/)
- [DBpedia Databus](https://www.dbpedia.org/resources/databus/), [TerminusDB](https://github.com/terminusdb/terminusdb)
- [Model Context Protocol](https://modelcontextprotocol.io/specification/latest)
