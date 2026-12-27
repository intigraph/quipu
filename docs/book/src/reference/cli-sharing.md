# CLI: sharing, import and legacy packs

Reference for the commands behind [Sharing & Federation](../sharing/index.md).
`tests/cli_doc_drift.rs` checks that every flag the selected commands' `--help`
lists appears in that command’s section. It does not check the reverse (a
flag documented here but gone from the binary), or that each description matches
what the command does.

A note on vocabulary: **the share is the portable artifact.** `quipu share`
writes its standard text files directly; releases may carry the same files in a
deterministic `.pendant.tar.gz` archive. The older `pack` and `unpack` commands
remain for local SQLite compatibility, but a `.pendant.db` is not the published
interchange format.

---

## `quipu share` — produce a share

Prerequisite: [load the identifier-policy catalogue](../sharing/index.md#prepare-an-outward-share)
and the shapes governing your data. The default destination is outward.
An empty block-tier catalogue exits 2 (cannot verify); a matching identifier
exits 1; a checked, clean share exits 0. `--no-shapes` does not bypass this check.

```text
quipu share --output <dir> [--graph IRI|--group-id ID|--construct QUERY]
            [--shapes NAME]... [--no-shapes] [--queries NAME]... [--no-queries]
            [--competency competency.toml] [--alignments <file>] [--parent-share ID] [--since <parent-reference>] [--turtle]
            [--pointers <file.toml>] [--pack-dir <path>] [--destination internal]
```

Writes a deterministic, git-native share into `<dir>`: RDFC-1.0 canonical
`export.nt` (the facts), `shapes.ttl` (the constraints they were validated
against), `queries.ttl` (the stored queries that answer questions about them,
when there are any), and JSON plus PROV-O/DCAT/SPDX Turtle manifests.

| Flag | Effect |
|---|---|
| `--output <dir>` | where to write. Required. |
| `--graph <IRI>` | share one named graph |
| `--group-id <ID>` | share by group |
| `--construct <QUERY>` | share exactly what a CONSTRUCT query yields |
| `--shapes <NAME>` | include a named shape set; repeatable |
| `--no-shapes` | write an empty `shapes.ttl` (the file is still present and hashed) — the receiver gets no shapes from you, though its own loaded shapes and local validation still apply |
| `--queries <NAME>` | carry exactly these stored queries in `queries.ttl`; repeatable. Default: every query *registered against* the scope — see [Stored queries](#stored-queries-queriesttl) |
| `--no-queries` | carry no independent stored queries; competency contracts still produce their compiled question member |
| `--competency <FILE>` | carry verbatim authoring source and compiled question/command RDF, with every member sealed into the share identity |
| `--alignments <FILE>` | carry reviewed identity mappings as `alignments.ttl` — see [Carry alignment evidence](#carry-alignment-evidence) |
| `--parent-share <ID>` | record lineage: the share this one descends from |
| `--since <reference>` | emit a parent-bound SPARQL Update delta instead of a full share; the parent may be a directory, archive or URL, not a `share_id` |
| `--turtle` | additionally write a Turtle view for humans |
| `--pack-dir <path>` | record the repository pack directory in the manifest (default `pendant`). Use `--output` to choose where the files are written. |
| `--require-profile` and `--require-profile-sha256` | supply both the registry reference and the digest of the reviewed Turtle bytes, or omit both. See [Required recipient profile](cli.md#required-recipient-profile-for-project-bundles). |
| `--pointers <FILE>` | name graphs this share does not carry: a TOML file of `[[pointer]]` entries, `kind = "endpoint"` (a live graph reached by federation) or `kind = "pack"` (a pinned pack fetched on first use) — see [Endpoint pointers](../sharing/index.md#endpoint-pointers-and-tambo-consent) |
| `--destination internal` | skip the outward scrub and stamp the manifest `destination: internal`. LAN-internal destinations only — see below |

### Where a share is staged, and what it deletes

`--output <dir>` must name a path that does not exist yet. An existing `<dir>`,
even an empty one, is refused with exit 1 (`destination already exists: <dir>`,
or `delta destination exists: <dir>` for `--since`), and nothing on disk changes.
There is no overwrite flag: to re-share, choose a new directory or remove the
old one yourself. `--project` is the one exception, described
[below](#the-project-graph-quipu-share---project-and-quipu-load).

The share is written into a sibling staging directory, `<dir>.building`, and
renamed to `<dir>` only once every file is written. If that sibling already
exists — left by an interrupted run, or simply a directory of yours that
happens to have that name — **it is deleted recursively, whatever it holds,
before the share is built**. That happens even when the share then fails, for
example on a missing shape set or a scrub refusal. On failure the staging
directory is removed again, so a failed share leaves neither `<dir>` nor
`<dir>.building`.

So give each share a dedicated path under a directory that holds nothing else
you keep, such as `pendant/2026-12-19`, and never point `--output` at `x` when
`x.building` is yours. A `--since` delta uses the same `<dir>.building` sibling,
in a different order: it computes the delta first, then checks the destination,
then clears the sibling and writes. A delta that fails while being computed
therefore leaves the sibling alone, and a refused destination comes after that
work.

### Competency contract carriage

`--competency competency.toml` compiles the offline contract and carries its
source bytes, `queries.ttl` and `commands.ttl`. All three SHA-256 digests are
part of the share identity. References resolve only against the selected carried
queries; unresolved references and conflicting question/query names refuse.
A share without this option retains the legacy member layout and identity.

Import checks declarations and hashes, recompiles the source, and refuses any
compiled RDF difference before staging. It retains the verified source and RDF
as inert contract data. Only independent stored queries enter the existing
query-promotion path; competency definitions do not become unconstrained legacy
executable queries, and import never executes a command. Graph-only merge,
composition and delta consumers currently refuse competency-enabled shares.

### The outward scrub, and `--destination internal`

Every share is checked against the store's own `aegis:InternalIdentifierPattern`
catalogue — the rules tiered `block` — and refused if the payload matches one.
Nothing is rewritten: an internal hostname or an RFC1918 address is *entity
identity*, and silently editing it would produce a share that says something the
store never said.

That is the right default for a share bound for a public remote, and the wrong
one for a share bound for an internal forge, where those identifiers are the
point. `--destination internal` is the single explicit way to say so:

```text
quipu share --output pendant/today --destination internal
```

The internal destination changes how Quipu checks and labels the share.

1. **Skips the outward scrub entirely.** Not a per-pattern exception, not an
   allowlist — the internal-identifier check does not run. Namespace
   publication policy is separate and still applies, and the stamp is integrity
   (bound into the hash), not proof of who produced the share; that takes an
   attestation.
2. **Stamps `destination: "internal"`** into `manifest.json`, and
   `quipu:destination "internal"` into `manifest.ttl`. The exemption travels
   with the bytes instead of living in the shell history of whoever produced
   them.
3. **Binds that stamp into `share_id`.** Unlike `attestation`, the field is
   *not* stripped before the manifest is hashed. Deleting it to launder the
   payload onward leaves a manifest that no longer hashes to the id it carries,
   and every consumer's verification refuses it.

There is no environment variable and no config setting. A share that says
nothing is scrubbed, including every share produced over HTTP: `POST /share`
cannot select a destination, because a caller who could would be turning the
guard off on a server they do not own.

**What the marker buys you downstream.** Verification detects a changed
stamp against the original share ID. A sender can recompute an ID, so verify
producer identity separately. `quipu import` of a stamped share needs no flag. It
prints `internal share: unscrubbed identifiers, kept internal`, and records
`"destination": "internal"` on the import result and on the staged review
record. On re-export, every outward `quipu share` runs the outward scrub over
its whole payload, whatever the data's origin, and refuses on a match.

A store that must never hold unscrubbed internal identifiers says so once in
config, and then refuses every stamped share before anything is staged:

```toml
[quipu.import]
refuse_internal = true   # default false
```

**Deltas are scrubbed separately, and they have to be.** `delta.ru` is not built
from the store: its DELETE clause is lifted verbatim from the parent's
`export.nt`. An identifier retracted from the graph yesterday is still quoted in
today's delta — and the parent is usually the very internal share that was
allowed to carry it. A full outward share of the same store passes cleanly while
that delta does not, which is exactly why the delta document gets its own check
rather than riding on the result share's.

`--since` compares the current share with the referenced parent. Its default
8 MiB limit applies to the serialized delta file map (update, shapes and
manifests), not to the full result graph. A large unchanged graph can therefore
produce a small delta; a large insertion or deletion can still exceed the limit.
The producer still materializes the full result internally, so this transport
limit is not a memory bound. Use `--parent-share` to record an identity without
computing a delta.

For example, to send changes since a full share in `pendant/yesterday`,
choose a fresh output directory and keep the parent for the receiver.

```sh
quipu share --since pendant/yesterday --output pendant/changes
```

`--parent-share` is what makes `quipu merge` possible later. A share without a
parent cannot be three-way merged — `merge` refuses with *"incoming share has no
parent_share; three-way merge has no base"* — so record it at production time,
when you know it, rather than trying to reconstruct it at reconnect time.

## Stored queries (`queries.ttl`)

A share carries the stored queries `quipu_ask` answers by name, so a pendant
ships its competency questions beside its data. Each query is described as RDF
in `queries.ttl`; the manifest seals that file's SHA-256 as `queries_hash` and it
takes part in the `share_id`, so changing one query's text changes the share's
identity. A share with no queries has no `queries.ttl` and a manifest
byte-identical to one produced before the member existed.

```turtle
@prefix dct: <http://purl.org/dc/terms/> .
@prefix quipu: <https://quipu.dev/ontology/> .

<urn:quipu:query:members-of> a quipu:StoredQuery ;
  quipu:queryName "members-of" ;
  quipu:queryForm "SELECT" ;
  dct:description "Who belongs to a team" ;
  quipu:parameter [ a quipu:QueryParameter ; quipu:parameterName "team" ;
    quipu:parameterIndex 0 ; quipu:parameterKind "iri" ; quipu:required true ] ;
  quipu:sparqlTemplate """SELECT ?p WHERE { ?p <http://example.org/memberOf> <{team}> }""" .
```

`quipu:targetsClass` lists every constant `rdf:type` object in the template's
patterns. The vocabulary is governed by
[`shapes/stored-queries.ttl`](https://github.com/intigraph/quipu/blob/main/shapes/stored-queries.ttl),
which the producer and the importer both apply in a build with the `shacl`
feature (the default); a build without it skips that conformance check.

**Which queries a share carries by default.** A query is *registered against*
the shared graph when `quipu_ask` would answer it from that graph: an unscoped
query (no dataset) belongs to every share, including a `--graph <IRI>` share of
a named graph, as well as ROOT, `--group-id` and `--construct` shares; a
dataset-scoped query belongs to a `--graph <IRI>` share whose
IRI is a member of its dataset, and to nothing else. The dataset IRI itself is
producer-local and is not carried.

**A carried query is data, not code.** Only `SELECT`, `CONSTRUCT`, `ASK` and
`DESCRIBE` travel. The form is decided by parsing the template with Quipu's
SPARQL parser — at share time and again at import — and a SPARQL Update is
refused at both ends. Import evaluates nothing: a query runs only when somebody
asks for it, under the receiver's normal read policy and timeouts.

**Import namespaces and never overwrites.** Carried queries install in the
receiver's registry as `<namespace>/<name>`. The namespace defaults to
`pack-<12 hex>` derived from the producer's store identity, so newer shares of
the same pack land on the same names; `--query-namespace` chooses one. A local
query with the same name is never touched. A *different* definition already at a
pack-scoped name is reported under `queries.collisions` and left in place, and a
pack-scoped query the share no longer carries is reported as `stale`.
`--replace-queries` replaces the differing ones and closes the stale ones
(closed, never deleted — the prior version stays queryable). A query that targets
a class the receiver's loaded shapes do not sanction adds the blocker
`query_off_vocabulary`: the pack is quarantined and none of its queries is
installed. A full share does not install its queries when it stages: they are
held and reported under `awaiting_promotion`, and cannot be asked yet.
`quipu import promote` installs them together with the data, behind the same
gate.

A delta share carries the resulting share's complete `queries.ttl`, like its
shapes, so queries added, replaced or removed since the parent arrive as what
the member now says, sealed by the result manifest's `queries_hash`.

## `quipu import` — receive a share, into quarantine

```text
quipu import <share-dir|archive|URL> [--source <uri>] [--actor <id>]
            [--destination <audience-json>] [--query-namespace NS]
            [--replace-queries] [--db <path>]
quipu import delta <parent-share> <delta-share> [--actor <id>]
            [--query-namespace NS]
```

Verifies the manifest and payload hashes, then stages a local directory in its
selected store. Archives and URLs are fetched under fixed size limits and
materialized in a fresh in-memory store by default, so no downloaded artifact
or database is left behind. With an explicit `--db <path>`, archives and URLs
stage in that database using its loaded shapes and registered identities, just
like a directory. Carried shapes are not automatically adopted: a receiver
without a matching local vocabulary still quarantines the typed data. The
W3C SHACL classes themselves (`sh:NodeShape`, `sh:PropertyShape`,
`sh:ValidationReport` and the rest of the Recommendation's classes) count as
sanctioned for pack content, so a pack that carries shapes as data is not
quarantined for typing them; any other unknown class, including an invented
`sh:` IRI, is still reported as `off_vocabulary`. **Import never touches ROOT without promotion.** A hash mismatch
is refused outright:

```text
share graph hash mismatch: manifest=… actual=…
```

| Flag | Effect |
|---|---|
| `--source <uri>` | record where the share came from; defaults to the directory, archive path, or URL |
| `--actor <id>` | attribute the import |
| `--db <path>` | stage in this store, including archive and URL imports |
| `--query-namespace <NS>` | install carried queries as `NS/<name>` (`[A-Za-z0-9._-]+`); default `pack-<12 hex>` from the producer's store identity |
| `--replace-queries` | replace differing `NS/*` queries and close ones the share no longer carries; otherwise both are only reported |
| `--destination <audience-json>` | accept an audience-bound share by naming this store's exact binding. An `internal` stamp needs no flag: it is read from the manifest, and `--destination internal` is accepted but no longer needed |

`import delta` verifies the full parent and the delta's lineage, hashes and
restricted `DELETE DATA` / `INSERT DATA` operations, materializes the declared
result, then sends that result through the same verified in-memory import path.
It is transient: it opens no local database and persists nothing. It refuses
`--db` and `--destination` as invalid arguments before reading either share,
rather than accepting a store or audience it would never apply.

Loaded local shapes determine admission. Their explicit
`quipu:onViolation "emit"` diagnostics are advisory; reject-policy Violations
quarantine the share. Missing policies mean reject, and unknown or conflicting
policy values refuse. Carried shapes cannot downgrade a local reject policy.
The report keeps strict `conforms` separate from `blocking`, with complete
diagnostics and `advisory_results`. An emit-only Violation can therefore produce
`conforms: false` with `blocking: false`. Vocabulary, integrity, trust and explicit
promotion requirements still apply.

### Review quarantined imports

Use the database where the share was staged. A transient import leaves no
review to revisit.

```text
quipu import review pending [--after <share-id>] [--limit <n>] [--db <path>]
quipu import review notify --age-seconds <n> --route <route> [--after <share-id>] [--limit <n>] [--db <path>]
quipu import review rejected <share-id> --actor <id> --reason <text> [--db <path>]
quipu import review expired <share-id> --actor <id> --reason <text> [--db <path>]
quipu import review reopen <share-id> --actor <id> --reason <text> [--db <path>]
```

Use `pending` to list quarantined shares. Reviews in the `staged` or
`promoted` state are excluded and cannot be closed or reopened with these
commands. While `has_more` is true, pass
`next_share_id` to `--after`. The page size defaults to 100 and is clamped to
1–1,000. `notify` returns the same page and **writes** an `import.review_due`
event for each eligible review that has not already been notified under the
current policy. Supply a positive age in seconds and a nonempty route.

`rejected` and `expired` close a review and retain the staged bytes. Use
`reopen` to return a closed review to consideration before retrying import or
promotion. Reopening alone admits no facts.

## `quipu import promote` — admit a staged share into ROOT

```text
quipu import promote <share-id> [--actor <id>]
    [--into <graph-iri> [--retire-from <graph-iri>] [--dry-run]] [--db <path>]
```

The second, separate verb. Nothing reaches ROOT because a file arrived; it
reaches ROOT because someone ran this. Keeping admission in its own command is
the point rather than an inconvenience — see the [primitive](../sharing/index.md).

Without `--into`, the staged share is promoted into ROOT. That is the default,
and the move options below do not change it.

| option | effect |
|---|---|
| `--into <graph-iri>` | promote into this named graph instead of ROOT, replacing only the staged share's subjects there; the graph's other subjects are untouched |
| `--retire-from <graph-iri>` | with `--into`: in the same transaction, retract exactly the moved subjects' facts from this graph |
| `--dry-run` | with `--into`: report what the move would assert, replace and retire, and write nothing — no graph is created and the review stays open |

`--retire-from` and `--dry-run` each require `--into`, and `--retire-from` must
name a different graph than `--into`; promotion refuses those combinations and
writes nothing. A dry-run result has `outcome: "dry_run"` and `tx_id: 0`. A
`replaced` count above zero means the move would retract target-graph facts of
the moved subjects that the share does not carry; the result then carries a
`warning`.

## The project graph: `quipu share --project` and `quipu load`

```text
quipu share --project [<id>] [--no-shapes] [--destination internal] [--db <path>]
quipu load <bundle-dir> [--destination internal] [--actor <id>] [--db <path>]
```

A repository commits its project's graph under `.quipu/`, tool-neutral:

| path | committed | what |
|---|---|---|
| `.quipu/project` | yes | one line, the project id; the graph is `urn:quipu:project:<id>` |
| `.quipu/graph/` | yes | the share bundle for that graph (`manifest.json`, `export.nt`, …) |
| `.quipu/.gitignore` | yes | written by quipu: an allow-list for the two above |
| `.quipu/local.db*`, `.quipu/verifier.pk8` | **never** | the local store, and any legacy PRIVATE signing key |

`share --project <id>` names the project once (it is then committed) and
re-shares the graph into `.quipu/graph/`. Re-running it replaces the bundle;
it never re-points a repository at a different id. The outward scrub applies
exactly as for any share, because the repository may be public; use
`--destination internal` only for a private one.

`.quipu/` is resolved against the current directory, so run the command from
the repository root. **The project setup runs before the other flags are
checked**, and its effects stay even when the command is then refused:

1. it creates `.quipu/` and rewrites `.quipu/.gitignore` with the allow-list,
   replacing whatever that file held;
2. given an `<id>` and no `.quipu/project`, it writes `.quipu/project` (a
   different `<id>` from the committed one is refused, leaving the file alone);
3. it deletes a stale `.quipu/graph.next/` left by an interrupted run.

Only after that does it refuse `--output` or `--since` ("share --project writes
.quipu/graph itself") and `--graph` ("--project names the graph"), each with
exit 1. A mistyped `quipu share --project demo --output x` has therefore already
named the project `demo`.

The bundle is staged like any other share: written to `.quipu/graph.next`
(through `.quipu/graph.next.building`, which is cleared the same way), then
swapped in. The old `.quipu/graph/` moves to `.quipu/graph.prev/` for the swap
and is put back if the swap fails; on success it is deleted, as is any stale
`.quipu/graph.prev/` found beforehand. A share that fails before the swap
leaves `.quipu/graph/` untouched.

`load <dir>`, on a directory holding a share manifest, is the one command a
fresh clone needs:

```bash
git clone <repo> && cd <repo>
quipu load .quipu/graph --db .quipu/local.db
```

It runs the ordinary [`import`](#quipu-import--receive-a-share-into-quarantine),
with every gate import has, and then promotes into the bundle's own graph
instead of ROOT, as a diff. A re-load after `git pull` changes only what
changed; an unchanged bundle opens no transaction. A quarantined import loads
nothing. `load <file.ttl>` still means `knot`.

The server equivalent is `POST /import` of the same bundle, which stages it.

## `quipu status` — has this share diverged?

```text
quipu status <share-dir> [--db <path>]
```

Reports divergence between the local store and the share's parent, as JSON. Read
it before `merge` to see what a reconnect would have to decide.

## `quipu merge` — three-way reconnect

```text
quipu merge <share-dir> [--actor <id>] [--db <path>]
```

Locates the common base through `parent_share`, merges shape-aware (SHACL
cardinalities decide what is a conflict), and **on conflict writes nothing and
reports the decision needed** rather than guessing: no transaction (`tx_id` is
null), zero applied counts, the local values unchanged. A plain conflicted merge
does not install the base or persist decisions. Use `--emit-decisions` to
save the decision rows to a file.
The Git pendant merge driver is a separate path, described below.

| Exit | Meaning |
|---|---|
| `0` | merged |
| `2` | **conflicts** — nothing was guessed; the decision records name what needs a human |
| `1` | error |

Exit `2` is a distinct code precisely so a script can tell "needs a decision"
from "went wrong".

### Resolving conflicts: emit, propose, decide, apply

```text
quipu merge <share-dir> --emit-decisions <file.json> [--slot-scoped] [--propose] [--db <path>]
quipu merge <share-dir> --decisions <file.json> --reviewer <who> [--dry-run] [--actor <id>] [--db <path>]
```

The same split as `quipu align`: a merge that cannot auto-merge is finished by a
person, with the evidence in front of them.

`--propose` and `--slot-scoped` belong to `--emit-decisions`; `--dry-run` and
`--reviewer` belong to `--decisions`. Given without that flag, the command exits
`2` before opening the store and writes nothing. It never runs an ordinary
merge in their place. `quipu fork promote` applies the same rule to
`--propose`, `--dry-run`, `--reviewer` and `--actor`. There is no stand-alone
preview of a plain merge; emit decisions to see what it would hold.

1. **Emit.** `--emit-decisions` writes one row per conflict without applying
   the merge. Choose a fresh path because it overwrites an existing file.
   Each row has the slot (`subject`, `predicate`,
   `max_count`), the `base` / `ours` / `theirs` values, and each side's
   provenance: ROOT's current facts with their `valid_from`, transaction, actor
   and source; the incoming and base shares' id, `created_at`, producer store
   and whether they are attested. For a person reading it, each row also has a
   `kind` (`max_count_exceeded` or `delete_replace`) and a `rule` in words
   ("sh:maxCount 1 on status: ours and theirs together hold 2 values"), and the
   file carries `labels`: one `rdfs:label` per IRI it mentions. By default the file
   has the schema `merge-decisions/v3-whole-root`: any change to ROOT makes it
   stale. With `--slot-scoped` (REST/MCP: `slot_scoped: true`) it has the schema
   `merge-decisions/v3`. These files bind
   each reviewed slot's current values, local provenance and last-modifying
   ROOT transaction (including retractions) through
   `local_slot_hash`, plus the incoming share and base identities. Unrelated ROOT
   writes can survive an apply; the clean merge is recomputed against current ROOT.
   A slot changed and restored is stale, including empty -> value -> empty.
   A merge with a blank-node conflict subject always gets a whole-ROOT file.
   Apply still accepts older files: v1 binds all of ROOT and v2 binds slots.
   Older clients refuse v3 files; re-emit with the client that will apply the
   decisions.
2. **Propose (agent).** `--propose` also fills each row's `proposal` (`choose`
   plus `evidence`) from mechanical evidence: a side unchanged from base, the
   newer side, an attested share. It never sets `decision`.
3. **Decide (operator, or any tool that edits the file).** A tool may also set
   `decided_by` and `decided_at` per row; apply echoes them back. They are a
   claim made by that tool. The attested record is the transaction's reviewer
   and the decisions file's hash. Set each row's `decision` to
   `{"choose": "ours"}`, `{"choose": "theirs"}`, `{"choose": "base"}`, or
   `{"values": ["\"an edited value\""]}` (N-Triples terms).
4. **Apply.** `--decisions` commits the clean part of the merge plus every
   decided slot in **one** transaction. Its source records both parents, the
   reviewer and the SHA-256 of the decisions file, and the output lists each
   applied row.

Apply refuses, and writes nothing, when:

| Refusal | Why |
|---|---|
| a row has no `decision` | nothing is guessed |
| a reviewed slot's values or provenance changed, or its hash is missing | the decisions were made against other evidence; emit again |
| the incoming share, its graph hash, or base identity changed | the decisions target another merge; emit again |
| ROOT changed for a `v3-whole-root` or v1 file | these files bind all of ROOT; emit again |
| the conflicts differ from the file's rows | same reason |
| a decision has more values than the slot's `sh:maxCount` | it would re-create the conflict |
| a value is not an RDF term | it cannot be stored |
| the file has a field its merge-decisions schema does not define | apply would drop it while the file's hash still covered it |

`--dry-run` runs every check above and reports the counts that apply would
assert and retract, without writing anything. A CI check uses it to validate a
decided file before merge.

Plain `quipu merge` without these flags behaves as before.

### Showing and resolving decisions

```text
quipu merge show <decisions.json> [--format text|md|json]
quipu merge resolve <decisions.json> <row> --choose continue|ours|theirs|base|both|value|defer [--value <term>]... --by <who>
```

Both commands work on a decisions file without opening the store. Only
`resolve` edits the file. Use the choices shown for the row. When both sides
converge on the same change, `continue` accepts that shared result.

`show` prints the standard layout: one
block per conflict with the entity and field by label, the rule, base, ours
and theirs with who changed each and when, the suggestion, and the numbered
choices, then the exact next command. `--format md` is the same layout for
chat; `--format json` is its machine form (`merge-view/v1`).

`resolve` records one choice on one row, with `decided_by` and `decided_at`.
`both` (ours and theirs together) is accepted only when it fits the slot's
`sh:maxCount`; `value` takes one or more `--value` N-Triples terms; `defer`
clears the row so apply keeps refusing until it is decided. Applying a
decisions file a second time reports `already-applied` and writes nothing.

## `quipu pack` / `quipu unpack` — legacy SQLite compatibility

```text
quipu pack [<graph-iri>] --out <file.pendant.db> [--name N] [--version V] [--space N]
           [--shapes S]... [--queries Q]... [--with-vectors] [--format turtle]
quipu pack --verify <file.pendant.db>
quipu unpack <file.pendant.db> [--into <graph-iri>] [--db <path>]
```

| Flag | Effect |
|---|---|
| `--out <file>` | destination |
| `--verify <file>` | check an existing pack instead of writing one |
| `--name` / `--version` | identify the pack in its manifest |
| `--space <N>` | term space to write into |
| `--shapes <S>` / `--queries <Q>` | carry shape sets and named queries alongside the facts; repeatable |
| `--with-vectors` | include embeddings |
| `--format turtle` | carry the payload as Turtle |
| `--into <graph-iri>` | unpack into a named graph |

Omit the graph IRI to pack ROOT. For example, `quipu pack --out root.pendant.db`
packs ROOT from the configured store. `quipu pack --verify <file>` checks both
legacy SQLite packs and binary full packs. It takes a file, not a text directory.
New repository and release workflows use `share` and `import`; they do not
publish `.pendant.db` files.

## `quipu pack --full` / `quipu restore` — whole-store packs

A `--full` pack is a different artifact from everything above: not a graph, but
the **whole store**, carried losslessly for internal backup. `share` carries
current facts; `--full` carries `facts` as whole rows — `g, tx, valid_from,
valid_to, op, retracted_tx` — so history, including what was retracted, travels
with it.

```text
quipu pack --full [--format text [--allow-missing-embedding-recipe]]
                  --destination internal --out <path> [--db <path>]
quipu restore <file.pendant | text-pack-dir> [--force] [--db <path>]
```

| Flag | Effect |
|---|---|
| `--full` | pack the whole store losslessly, rather than one graph |
| `--format text` | render that whole-store pack as a git-friendly DIRECTORY of text instead of a SQLite file |
| `--force` | allow `restore` to replace a destination that still holds live facts |

Both forms refuse an outward destination, and that refusal is atomic — no output
is left behind. A full pack carries the event log and every operational table
that is not explicitly excluded, so publishing one is the operator's decision
rather than something this command may acquire by convenience.

Text packs omit derived `vectors`. The manifest records the omitted row
count and the embedding recipe (model, SHA-256 and dimension). When vectors
exist and Quipu cannot record the recipe, packing fails. Check the configured
model and its file before retrying. Use `--allow-missing-embedding-recipe`
only if you can rebuild independently. It allows a warning and a null recipe.
After restore, follow the `REGENERATE:` diagnostics and rebuild omitted vectors
before relying on vector search.

The binary `--full` pack still transports vectors: a backup that forces a
re-embed on restore is a poor backup. The two whole-store packs therefore carry
different content by design, and their content hashes are **not** comparable to
each other.

`--format text` writes `manifest.json`, `schema.sql`, and `data/<table>.sql`.
Rows are emitted one `INSERT` per line, ordered by the row text itself, so a row
moving on disk produces no diff and a committed pack changes only when its
contents do. `restore` rebuilds the store, checks referential integrity, and
**refuses unless the reconstruction hashes identically to what the manifest
claims** — nothing reaches the destination until that holds, so a dump missing a
file, a table or a single row is rejected rather than installed as a quietly
smaller store.

`restore` REPLACES; to merge a published pack into an existing store use
`unpack`. Each verb refuses the other's format by name rather than reporting an
intact artifact as corrupt.

## `quipu knot` — assert facts, including identity across stores

```text
quipu knot <file.ttl> [--graph <iri>] [--shapes <shapes.ttl>]
           [--timestamp <ISO-8601>] [--blank-node-scope <id>] [--db <path>]
```

Asserts Turtle into the store, validated against shapes. In the sharing context
this is how `owl:sameAs` between two stores' IRIs gets written — identity is a
fact in the graph, visible and retractable, not a string-matching heuristic.

For a Turtle file, `quipu load` aliases `knot`. A directory invokes the
[project graph loader](#the-project-graph-quipu-share---project-and-quipu-load).

## Archives

```text
quipu graph freeze <iri> [--out <dir>] [--actor <who>] [--db <path>]
quipu graph thaw <iri> [--actor <who>] [--db <path>]
quipu graph list [--graph <iri>] [--kind <token>] [--frozen] [--json] [--db <path>]
```

Use `--json` for machine-readable results. Selecting a graph with `--graph`
also selects JSON output.

Deep freeze produces read-only, full-history graphs. See
[Graph Kinds & Deep Freeze](../concepts/graph-kinds.md).

---

## Producer attestation and the three trust tiers

A share can carry a signed statement of **who produced it**. Every import reports the
tier it reached, and the three are genuinely different claims — not degrees of the
same one.

| tier | what it means |
|---|---|
| `transport` | No envelope. The payload hashes verify, so the bytes are intact, but nothing says who produced them. |
| `claimed` | A signature verifies against the key **the share itself supplied**. The bundle is unaltered since signing and its identity fields are bound together — but nobody here vouched for that key. Integrity without provenance. Replay is not defended at this tier. |
| `attested` | The signature verifies against a session binding **registered out of band** on the importing store. |

### Minting a share with an attestation: `quipu share --attest`

```text
quipu share --output <dir> ... --attest \
  --attest-agent <agent> --attest-session <session> --attest-introducer <who> \
  --attest-issued-at <epoch> --attest-nonce <32 hex chars> \
  [--attest-key <path>] [--attest-ttl <secs>]
```

`--attest-ttl` defaults to 3,600 seconds both when omitted and when the value
cannot be parsed as an unsigned 64-bit integer. Check the expiry before sharing.

`--attest-issued-at` is required rather than defaulted to the wall clock: two runs
over one pinned dataset must produce the same signed bytes, or the share is not
re-derivable. `--attest-nonce` must be 32 lowercase hex characters and is checked at
mint time — a share minted with any other nonce is refused by every importer.

The key comes from `--attest-key`, else `$QUIPU_SIGNING_KEY`, else
`$XDG_DATA_HOME/quipu/verifier.pk8` (default
`$HOME/.local/share/quipu/verifier.pk8`), created 0600 on first use. The default
never creates a private key under the working repository. A relative XDG data
directory or missing user-data location refuses key selection.

A legacy `.quipu/verifier.pk8` triggers a warning. It is not copied or deleted:
pin its path explicitly to retain that signing identity, or migrate it through
your normal key-custody process before changing registered trust. Explicit
legacy key creation adds a final `/verifier.pk8` rule to `.quipu/.gitignore`,
preserving project-graph entries; an unsafe ignore file refuses creation.
This is v1 host-file custody, the same the governance plane uses; it is not an HSM.

### Registering a producer, out of band

```text
quipu attest register --agent <a> --session <s> --public-key <hex> \
  --introducer <who> --issued-at <epoch> --expires-at <epoch> [--allow-write] [--require-v2] [--db <path>]
quipu attest allow-write|deny-write <session> [--db <path>]
quipu attest require-v2|allow-v1 <session> [--db <path>]
quipu attest revoke <session> [--db <path>]
quipu attest list [--db <path>]
```

A binding is **share-only** unless an operator grants it write (`--allow-write` at
registration, or `allow-write` later). Only then may its key sign HTTP writes. `list`
prints each binding's `allow_write`, `expires_at`, `revoked` and `require_v2`, so the
scope a key holds is visible without reading the store.

`require-v2` makes one session's `quipu-write-v1` writes refuse as `invalid`, so every
write from that key is bound to the store it was signed for (`quipu-write-v2` carries
the receiving store's id). It is per session and off by default, and there is no
store-wide switch: v1 clients keep working until each of their bindings is moved
deliberately. `allow-v1` reverses it. Like the write grant, the flag never travels in
a share manifest. It is read when a request is verified; a flip while a write is
queued applies from the next request. `revoke` keeps the row: a revoked binding
refuses as `revoked`, which is a different finding from an unbound key. Rotation is a
new binding plus a revoke of the old one.

To set up an agent end to end (its own user, `sd key init`, enrollment, verification
and revocation), follow Tambo's
[agent identity and write access](https://intigraph.github.io/tambo/agents.html#agent-identity-and-write-access)
guide.

**Importing a share never registers its producer.** This is the point, not an
omission: a key that vouches for the bundle it arrived in vouches for nothing, and an
attacker substituting the whole bundle would substitute the key with it. Registration
is a separate act by the consumer, using a key obtained some other way — the same rule
the governance plane states as *quipu never self-registers*.

So a first import from an unknown producer reports `claimed`, and reports it honestly.
Reaching `attested` requires someone to decide that this key is that producer.

**Automated callers should require `attested`.** Accepting `claimed` is reasonable, but
it should be a deliberate choice by a caller who says so, not the effect of a tier that
merely does not read as failure.

---

## Keeping this page honest

`tests/cli_doc_drift.rs` reconciles **three** surfaces: the dispatch arms in
`src/main.rs`, the `--help` text, and this page. Checking any two is not enough —
when that test was written, `--help` documented `share`, `status`, `merge` and
`unpack` but **not `import`**, so a page-versus-help check would have passed while
the verb that receives a share stayed undiscoverable.

The flag check reads source text for `share`, `import`, `status`, `merge`,
`pack`, `unpack`, `knot`, `git-merge`, `merge-driver`, `pendant-resolve`,
`pendant-check` and `diff-textconv`. It looks for advertised long flags in
sections headed by `quipu <verb>` or `qp <verb>`, including subsections.
A second check requires every command and option in the command catalogue on
this page, on the [CLI page](cli.md), or on a page that its table links to.
Both checks go in that direction only. A mention in prose
can satisfy them. Neither executes examples or verifies which
subcommands accept a flag or which combinations write to the store.

## `quipu share diff` — what changed between two packs

```text
quipu share diff <old> <new> [--format text|markdown|json]
```

Each side is a pack directory (the standard artifact's `payload.nq`, else a
legacy share's `export.nt`) or a single N-Triples/N-Quads file. Like the Git
transport commands below, it reads files only and opens no store.

The diff compares **facts**, not lines, and groups them by subject entity:

```text
~ Alice (people/alice)
  ~ age: "30"^^xsd:integer -> "31"^^xsd:integer
  - nickname: "Al"
+ Carol (people/carol)
  + rdfs:label: "Carol"
  + role: "designer"
2 entities: 1 changed, 2 added, 1 removed facts
```

That is the whole output for the fixture pair in `tests/fixtures/share-diff/`,
whose raw line diff is 11 lines of full IRIs and blank-node labels: Alice's
address is a blank node that RDFC relabelled (`_:b0` to `_:c14n7`) without any
change to its content, and it contributes nothing.

- An entity is shown by its `rdfs:label` with a compact name beside it; an
  unlabelled IRI is shown compactly (`prefix:local` for well-known vocabularies,
  otherwise its last two path segments). Predicates show their label or local
  name. When two distinct predicates under one entity would show the same name
  (`ex:name` and `schema:name` both labelled "name", or two IRIs ending
  `/name`), each carries its compact IRI — `name (ex/name)`,
  `name (schema:name)` — or its full IRI if even those collide. Compaction
  depends only on the IRI, never on the data, so both sides of a diff name
  things the same way.
- `~ predicate: old -> new` is reported only when the slot (subject, predicate,
  graph) holds exactly one value on **both** sides. A multi-valued slot shows
  its removed and added values separately.
- **Blank nodes are matched by structure, not label.** RDFC-1.0 can relabel
  every blank node between two versions of a payload; a pure relabel is zero
  lines. A blank node referenced from another node is shown inline
  (`[ city "Paris" ; zip "75001" ]`) as part of the referencing fact, so an edit
  inside it is a change of that fact. Structurally identical blank nodes on
  one slot are one fact with a count: cardinality matters to shapes
  (`sh:maxCount`), so adding a second copy is shown as
  `~ p: [ r "v" ] x1 -> [ r "v" ] x2`, and the textconv marks a fact asserted
  more than once with `xN`. Limits: identical values nested inside an inlined
  blank node still collapse; a blank node referenced only from inside a
  blank-node cycle has no named root and is not shown; a blank *graph name*
  is keyed by its label.
- `--format markdown` suits a PR comment; `--format json` is the same
  structure (`entities[].changed/added/removed`, plus totals) for tools.

## `quipu share diff --report` — the pull-request review

```text
quipu share diff <old> <new> --report [--format markdown|json]
    [--old-shapes <ttl>] [--new-shapes <ttl>] [--decisions <json>]
    [--fail-on-introduced]
```

The report a reviewer reads when a pull request changes a pack. When `<old>`
and `<new>` are pack directories, each side's `shapes.ttl` and the new side's
`decisions.json` are picked up from the directory; the flags name them
explicitly otherwise. The repository's `pendant review` workflow
(`.github/workflows/pendant-review.yml`) filters pull requests by path,
including `.nt`, `.nq`, manifests, shapes, decisions and selected tooling files.
The review job runs when the release workflow classifies the change as
`heavy`. It publishes results in the job summary.

### Reading the PR report

Sections always appear in this order:

1. **Facts.** The `quipu share diff` output above: per-entity changed, added
   and removed facts, by label.
2. **SHACL violations introduced.** Old data is validated against the old
   pack's shapes, new data against the new pack's shapes, and the report lists
   the violations that occur more often in new than in old, keyed by focus
   node, path, constraint component and value. A violation already present
   before the change is counted as *pre-existing*, never as introduced; the
   count of violations the change *resolves* is shown beside it. When the
   shapes change, a row whose old data already fails the NEW shapes is marked
   *shapes change*: the data did not move, the rules did, and the pack still
   stops conforming. If the new pack ships no shapes, or the binary was built
   without the `shacl` feature, the section says **NOT CHECKED**. That is not a
   zero, and `--fail-on-introduced` refuses (exit 1) on a build without SHACL
   rather than pass. A surviving pack with missing new shapes also refuses this gate.
   The workflow reports a whole pack as deleted only when every artifact file
   is absent at the head, and then claims no validation of the new head. An
   incomplete surviving pack refuses. Blank-node labels are collapsed when
   matching, because RDFC may relabel every blank node between versions.
3. **Merge decisions.** When the change carries a `decisions.json` sidecar from
   `quipu git-merge` (see below), each conflict is listed with its subject,
   predicate, the constraint that made it a conflict (`sh:maxCount 1`), the
   base/ours/theirs values and the recorded resolution, or **UNRESOLVED**. Alias
   proposals recorded by the driver are listed the same way. The CI script
   renders a sidecar only when the pull request adds or changes it.
4. **Alias caveat.** Always present. A triple-level diff, merge or validation
   cannot see two different IRIs minted for one real entity; such a pair looks
   like two healthy entities. Below the caveat are advisory candidates: an
   entity ADDED by the change whose normalized label is at least 0.90
   Jaro-Winkler-similar to a same-type entity in the old pack, or to another
   added entity. This is the merge driver's proposer, reused. No candidates is
   not evidence of no aliases.
5. **Summary.** The report's last line, used as the check annotation title:

```text
pendant review: 1 entity changed (1 changed, 0 added, 0 removed facts); SHACL 0 introduced; no merge decisions; 0 alias candidates
```

JSON includes `diff`, `shacl`, `decisions`, `alias_candidates`, `summary` and
[`neighborhood`](#beforeafter-graph-review). With `--fail-on-introduced`, the
command prints the report and exits 3 for an introduced violation.

The workflow compares the merge base with the PR head. It looks for a
directory containing `export.nt` or `payload.nq` and either `manifest.json` or
`manifest.ttl` on at least one side. Introduced violations, incomplete
surviving packs and report errors can fail review. Builds, tests and workflow
checks can also fail independently of the report.

The review job uses read-only permissions. A separate job with
`pull-requests: write` can update a sticky comment only for a same-repository
PR by the author allowed in the workflow, with `PENDANT_REVIEW_COMMENT` set to
`true`. Enabling it leaves outside authors excluded.

The report displays class-B DecisionRecords. PR approval does not supply a
hardware-signed human verdict.

## `quipu diff-textconv` — readable `git diff` for pack files

```text
quipu diff-textconv <file>
```

Prints one payload file as stable, labelled, entity-grouped text: one header
per entity (sorted by IRI, so a relabel never reorders the file), one
`predicate: value` line per fact, blank nodes inline. Git's `textconv` runs it
on both sides of a diff, so an ordinary `git diff`, `git log -p` or `git show`
reads like this instead of two lines of full IRIs:

```diff
@@ -1,5 +1,5 @@
 AAA Tracking (ability/aaa-tracking)
-  abbrev: "AAA"
+  abbrev: "AAA CHANGED"
   effectText: "x2 vs. air attacks"
```

Setup, once per clone (the attribute is already in this repository's
`.gitattributes`; add it to your own):

```bash
printf '*.nt diff=quipu\n*.nq diff=quipu\n' >> .gitattributes
git config diff.quipu.textconv "quipu diff-textconv"
```

Without the `git config` line the attribute is inert and Git diffs raw lines.
`git diff --no-textconv` shows the raw form on demand. A file that does not
parse (a working copy with merge conflict markers, say) is printed unchanged,
provided the file is readable. A read error exits 1. Textconv affects display
only. Merges, hashes and `pendant-check` still use the canonical bytes.

## Git transport: driver, decisions, and CI

These commands operate on repository files and immutable Git snapshots. They do
not open a Quipu store. Use a build with the `shacl` feature (the default).

They shell out to the `git` executable found on `PATH` (the wrapper, the driver's
snapshot reads, the shapes three-way merge, and `pendant-check` all do). If `git`
cannot be found, the command exits 1 with `` `git` executable not found on PATH ``
and writes nothing.

```text
quipu git-merge <ref>
quipu git-merge show <dir> [--format text|md|json]
quipu git-merge resolve <dir> <key> --choose <choice> --by <who>
quipu merge-driver <base-file> <ours-file> <theirs-file> <path>
quipu pendant-resolve <base-ref> <ours-ref> <theirs-ref> <dir> <key> <choice>
quipu pendant-check [--history] <base-ref> <ours-ref> <theirs-ref> <result-ref>
```

Version attributes for each share directory (adjust `pendant` to your layout):

```gitattributes
pendant/export.nt merge=quipu
pendant/shapes.ttl merge=quipu
pendant/manifest.json merge=quipu
pendant/manifest.ttl merge=quipu
```

Start at the repository root with a clean index and worktree. Save the branch
tips for later checks:

```bash
ours=$(git rev-parse HEAD)
theirs=$(git rev-parse topic)
base=$(git merge-base "$ours" "$theirs")
quipu git-merge "$theirs"
```

`git-merge` supplies a command-local `merge.quipu.driver` definition and the
three immutable commit IDs to its child Git process. Nothing is installed in
global Git configuration. This context matters: Git does not promise to merge
`shapes.ttl` before `export.nt`. The driver reads and merges shapes from the
three commits first, rather than trusting whichever working file happens to
exist. Directly invoking the low-level driver without context refuses.
Overlapping shape edits refuse before the wrapper changes the worktree; resolve
those edits on the branches first. Criss-cross bases and incompatible
store/scope/destination/layout metadata also refuse.

The graph operator is the same one used by store-level `quipu merge`. Functional
conflicts retain the base value and create entries in `decisions.json`. No Git
conflict markers are written to N-Triples. New entities from opposite branches
with a common type are compared locally: whitespace-normalized, lowercase labels,
Jaro-Winkler similarity at least 0.90, top five candidates per new entity.
These are proposals, never automatic identity assertions. No paid model or
network call is used. This baseline can miss aliases and can propose false
matches; the decision belongs to the reviewer.

Exit 2 means decisions or Git conflicts remain. `git-merge` prints each
pending pendant in the standard reconcile layout (the same one
`quipu merge show` prints for share merges and fork promotions), ending with
the exact next command. Then choose, inside the merge in progress:

```bash
quipu git-merge resolve pendant conflict:0 --choose ours --by steve
quipu git-merge resolve pendant alias:0 --choose reject --by steve
```

`quipu merge show pendant/decisions.json` and
`quipu merge resolve pendant/decisions.json <key> --choose <choice> --by <who>`
are the same commands under the shared verb. The refs come from `HEAD` and
`MERGE_HEAD`; `pendant-resolve` remains for scripts that pass them
explicitly:

```bash
quipu pendant-resolve "$base" "$ours" "$theirs" pendant conflict:0 ours
```

Conflict choices are `base`, `ours`, `theirs`, `both` (ours and theirs
together, only within the slot's `sh:maxCount`) or `defer` (clear the choice);
alias choices are `accept` (add an explicit `owl:sameAs`) or `reject` (keep
identities distinct). `--by` is recorded beside the choice in `resolved_by`
for display; the merge result depends on the choices alone. Resolution
reconstructs the operator result from Git and refuses stale or altered proposal
records. The last resolution must pass SHACL. It rewrites canonical `export.nt`,
regenerates both manifests, drops old attestations and the optional derived
`export.ttl`, and records `parent_share=ours` plus both IDs in `merge_parents`.
Input `tx_anchor` and `created_at` remain the ours snapshot's metadata; a Git
merge does not fabricate a store transaction. Each file is replaced atomically;
the directory is not a multi-file transaction, so the hash gate must pass before
use. Review and stage the complete directory, then commit:

```bash
git add pendant
git commit
quipu pendant-check "$base" "$ours" "$theirs" HEAD
```

The wrapper always stops before commit, including clean merges. It reconciles
whole pendants after Git because Git may skip individual drivers when one file is
unchanged. Blank-node graphs currently refuse divergent merges: canonical blank
labels are not stable identities across snapshots. Skolemize those nodes first.

**CI is required even when local driver use is documented.** A clone with no
driver definition, a forge merge button, or a rebase can fall back to text merge.
The repository's SHACL test job runs `scripts/ci/pendant-merge-check.py` with full
history and the PR's synthetic merge commit. It also replays two-parent merges introduced on the topic branch, then
reconstructs base/ours/theirs,
requires recorded resolutions, compares the committed graph, shapes and manifest
with the operator result, and validates SHACL. A hand-rehashed unsafe result
still fails. Push/nightly runs validate the committed packs too; a squash commit
alone cannot reconstruct the original branch pair, so the PR check remains
load-bearing. Keep the SHACL test check required in branch protection.

On `merge_group`, the script requires the queue head and checks the range
from the group base to that head. On push it uses the previous tip and
the new head. Both paths replay two-parent merges in the range, but the final
fast-forward comparison cannot recover parents lost to a squash. If review
was bypassed, run `quipu pendant-check` on the original inputs. Check actual
branch protection and bypass permissions in the repository settings.

`tests/git_pendant_merge.rs` exercises text conflicts, disjoint additions,
decision resolution and driver-absent CI refusals in actual Git repositories.

## Carry alignment evidence

`quipu share --alignments FILE --output DIR` carries an optional, hash-sealed
`alignments.ttl`. Input is bounded UTF-8 Turtle; an explicit empty carrier is
valid. The manifest seals its exact bytes and fixed filename in the share ID.
Missing, altered, misnamed or undeclared evidence is refused before import stages
data. Legacy shares without this member retain their existing identity.

This is evidence transport, not identity adoption. Imported bytes are retained
separately; neither import nor ROOT promotion applies the mappings or loads their
shapes. Use the existing alignment propose/decide/apply workflow for curation.
The browser reader uses the same verification, and Explorer export preserves the
imported carrier. A release needs a compatible engine and actual asset readback;
source configuration alone does not establish availability.

## Store ownership after a database copy

```text
quipu store adopt --db /data/graph.db
quipu store restore /backups/graph.db --db /data/restored.db
```

Stage A new and legacy databases remain explicitly `INACTIVE`, preserving
ordinary startup/writes/streams without ownership authorization. The read-only
`quipu store status --db <path>` command reports this state. Explicit native
adoption establishes
sticky `ENFORCED` host/path ownership. Copies of enforced databases with missing
or mismatched records permit read-only inspection, refusing writes/replication;
default constructors cannot downgrade them to INACTIVE.
Use `adopt` for an inactive database or to rotate a verified placement in place.
It refuses an enforced copy, including one with a copied or missing sidecar.
Adoption always mints a new log epoch; old replication cursors must bootstrap
again. `store restore` takes a consistent SQLite snapshot into a new destination
and adopts it without retiring the original. Restore provides no exclusive
handoff and refuses to overwrite an existing destination. It is distinct
from reconstruction-pack `quipu restore` above.

A snapshot of an `ENFORCED` store refuses by default, before the destination
is created, because its original owner may still be writing under the same
`store_id`. For deliberate disaster recovery, stop that writer and pass
`--independent-recovery`. The receipt reports `"exclusive": false` and the
shared `store_id`. The flag does not lift any other refusal.

### Recover an unpacked snapshot in place

On Linux, stop every writer and successor for this store, keep the archive,
and unpack the complete, consistent database into a private directory at its
final path. Close all readers too. For a bare enforced snapshot, run

```text
quipu store restore /data/graph.db --in-place --independent-recovery
quipu store status --db /data/graph.db
```

The snapshot file itself becomes the store. The archive is then the only
untouched copy. Omit `--db` on restore. This avoids a second database copy,
keeps the store ID and mints a fresh epoch. Bootstrap followers again.
Recovery refuses enrolled, retired, incomplete or already bound placements,
existing ownership records, hard links and open files. Use a local filesystem
with Linux file leases and keep the directory offline throughout recovery.
For an inactive legacy database use `store adopt`.

After interruption, check status before starting the server. `ENFORCED`
means the new binding committed. Before commit the snapshot stays unbound,
even if a new ownership record reached disk. Preserve interrupted files
together and unpack the archive into a fresh directory to retry.

An unverified ownership binding triggers a read-only startup warning.
`/health` still returns HTTP 200 for liveness and adds `"read_only": true`
and `"reason": "store_ownership_unverified"` for this startup condition.

These are operator actions, never automatic server startup repairs. Source
installation does not authorize production adoption. See the
ownership and failure contract in `docs/design/store-ownership.md` for partial
completion, supported host identity and rollout limits.

## Merge declared DataBooks in Git

Declare selected DataBook paths in `.gitattributes` before branching:

```gitattributes
people.databook.md merge=quipu-databook
```

`quipu git-merge <ref>` preflights overlapping declared DataBooks and supplies
immutable Git snapshots to the store-free `databook-merge-driver`. It merges
RDF slots through the same operator as pendant merges, separately for each
named graph, after merging shapes. It preserves Markdown prose, unknown YAML
fields, inert query/update fences and unchanged payload bytes. It never opens
a store or executes a query. This is a DataBook adapter, not a general RDF or
Markdown merge driver.

Pending choices are bound to full input bytes in
`people.databook.md.decisions.json`. Use the shared decision layout:

```sh
quipu merge show people.databook.md.decisions.json
quipu merge resolve people.databook.md.decisions.json graph:0/conflict:0 --choose theirs --by reviewer
quipu git-mergetool people.databook.md --by reviewer
```

Row IDs are graph-qualified; choose only choices offered by the layout. EOF or
quit leaves pending rows unresolved. The mergetool refuses changed Git inputs,
altered sidecars and manual result edits. Keep manual alternatives on a branch
before regenerating a merge. Stage both the document and its sidecar explicitly.
After committing, verify the original immutable inputs and result:

```sh
quipu databook-check "$base" "$ours" "$theirs" HEAD people.databook.md
```

The check rebuilds the plan and compares every output byte. Editing a hash or
sidecar alone cannot make a changed result pass. Declared payload hashes and
the exporter's single-data-block hash-derived document ID are verified and
recomputed; custom document IDs remain identity. Existing process/transaction
metadata describes its original input, not a new store transaction or producer
signature. No conformance claim is made when a document contains no shapes.

This initial profile requires explicit unique data/shape block IDs and refuses
blank nodes, ambiguous cross-block slot ownership, unsupported encrypted/data
profiles, inline annotations inside RDF payloads, changed block graph/format
identity, overlapping opaque edits and whole-document add/add or delete/modify
conflicts. Move annotations before payloads and resolve unsupported identity or
opaque edits in the branches. Signature-bound payloads refuse rewriting.

## Export a cold snapshot without writes

Use `qp export --read-only --db /path/to/snapshot.db --graph <iri>` for a
custodian-held, cold local snapshot. The custodian must keep it cold for the
entire export. The flag opens SQLite read-only and immutable, skips migrations
and index initialization, and refuses existing WAL, shared-memory or journal
sidecars and configured attachments. It does not create missing stores. Graph,
group and CONSTRUCT selection retain their normal export semantics. A graph
export is RDF triples; preserve its graph IRI separately when importing it.

This flag does not fence an external writer and must not be used against a live
database. Without the flag, the existing configured writable open is unchanged.

### Before/after graph review

The pendant review check links a `pendant-graph-diffs` workflow artifact.
Download it and open the HTML files locally: each pack has a pair of directed
graph diagrams, **Before** and **After**, with unchanged adjacent facts retained.
Both diagrams use the same node positions. Blue nodes are touched subjects;
hover nodes and arrows for labels and predicate details. The diagram overview
shows at most 40 nodes and 80 edges, with counts displayed. Edge details follow.
Every edge shows subject → predicate → object and its graph; expand **Identity
keys** to distinguish equal display labels. The accompanying JSON is the same
`share diff --report --format json` report, including its `neighborhood` field.

The neighborhood includes incoming and outgoing edges of semantically touched
subjects. Each side shows at most 2,000 edges and reports its total and truncation.
When the other side is truncated, an unmatched edge is **uncompared**, rather than
asserted added or removed. Referenced blank nodes remain folded inline using the
text diff's structural identity and multiplicity rules. This is a semantic
projection, not an exhaustive raw RDF graph. A pure blank-node relabel produces
no touched neighborhood. Reports remain read-only; the alias caveat and separate
hardware verdict requirements still apply.
