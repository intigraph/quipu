# Mini-Quipu CLI contract

Implemented interface, phase 2. The original phase 1 review
questions are retained below; the phase 2 section records their resolutions
and local owner configuration. Merge, fork, ownership, policy and retirement
semantics remain the native library's. Source implementation is not an
activation instruction.

The baseline is [the native lifecycle](mini-quipu.md), its
[walkthrough](../examples/mini-quipu.md), the
[main inventory](mini-quipu-main-inventory.md), and the
[per-agent design](per-agent-seeds-mini.md). The inventory's statements that
M6 was pending are historical: this checkout contains its per-member decision
scoping. Quipu remains generic; Seeds consumes a descriptor, not a new writer.

## Invocation and authority

Use `quipu mini <verb>`: `mini` distinguishes a separate, identity-bearing
proposal file from the existing same-store `quipu fork` graph commands.
All verbs produce exactly one JSON object and newline on stdout, including
refusals. Diagnostics go to stderr. No progress text appears on stdout.
Unknown flags and duplicate singleton flags fail before opening a store.
Human help is store-free and uses the normal CLI help format. Owner, name
and filename components use 1–128 ASCII letters, digits, `.`, `_` or `-`,
excluding `.` and any consecutive dots (`..`). NAME must not end in a dot,
so appending the default `.db` suffix preserves native confinement.

On Unix, every lifecycle invocation requires `--owner OWNER`. Only `list`
omits `--name NAME` and rejects both `--name` and `--mini`. Other platforms
return `owner-cli-unavailable` (exit 64) for lifecycle operations. OWNER is an
opaque key in an owner-controlled local configuration, not an actor assertion
or a path. For local lifecycle operations the configuration binds the home file, catalog and owner route,
and a private mini directory. The process is the home owner's local process;
it acquires the existing `GraphSetOwner`, admission and writer fence rather
than reopening the home file as an unrestricted writer. Authentication is
the process's existing authority. `--actor` is deliberately absent: carried
writer data never becomes home authority.

The optional `--mini FILE` is a single relative filename under that owner's
mini directory; default `NAME.db`. The derived default may be up to 131 bytes:
a valid 128-byte NAME plus `.db`. NAME and explicit FILE must exclude separators,
`.` and any consecutive dots; NAME must not end in a dot. Absolute paths, URI schemes, symlinks and nonregular files are
refused. Directory handles and no-follow/exclusive creation must prevent
check/open races, including sidecars. Existing files are never overwritten.
The local owner configuration is not an argument supplied by a remote seat.
No command accepts a home path, URL, bearer or credential; none emits them.
The orchestrator (`aegis-dr3` / `aegis-4tn`) retains any remote store bearer
and maps an admitted opaque handle to local files. Seats never see a home URL
or choose a server filesystem path. Only the [promotion client](#promote) submits a frozen proposal over HTTPS.

Configuration resolution, filename validation and JSON encoding are adapter
work, not new store semantics. A legacy-file implementation must explicitly
select the corresponding `*_on_legacy` API with its catalog; it must never
silently fall back from a failed owner-bound operation.

## Exact argv and native calls

In the signatures below, `[...]` denotes optional argv, `A|B` alternatives,
and repeated graph flags may occur more than once. Common required flags are
shown every time. Timestamps are required RFC 3339 strings. No verb accepts
an unqualified transaction number as a cursor.

### register

```text
quipu mini register --owner OWNER --name NAME --writable IRI [--writable IRI ...] [--reference IRI ...] --timestamp TIME [--mini FILE] [--base-row-budget N]
```

`register` is an alias for `materialize`. Both create the file and emit the descriptor
below. Calls `src/store/mini_quipu_local.rs::GraphSetOwner::materialize_mini_quipu`
with `MaterializeSpec`; that API internally calls
`src/store/mini_fork.rs::GraphSetOwner::record_mini_fork` after the new file
mints its identity. At least one writable exact IRI is required; reference
flags are optional. Catalog membership and the 256-member native bound apply.

Original question Q1 (settled in phase 2): approve `register` as an alias for `materialize`, or remove
it in favor of `materialize` alone? The public native record API accepts a
minted identity but does not create/fill a mini. There is no public operation
to fill an independently registered entry. A two-step register-then-fill
protocol is therefore **not** specified. Do not invent reservations, accept
caller-chosen store identities, or register the same file twice.

### materialize

```text
quipu mini materialize --owner OWNER --name NAME --writable IRI [--writable IRI ...] [--reference IRI ...] --timestamp TIME [--mini FILE] [--base-row-budget N]
```

Same native call, inputs, JSON descriptor and behavior as `register`.
Fresh identity and epoch come from the new file, not argv. Failed fill uses
native cleanup/`forget_mini_fork`; cleanup failure is UNKNOWN, never a claim
that registration did not happen. A repeated successful invocation refuses
an existing path/name; it does not mint another file or silently return one.
Use `status` to reconcile a lost creation reply.

### Listing, recovery and refresh

The Unix adapter supports these calls for a catalog-bound owner (checked
2026-12-20 against the [parser](../../src/cli_mini_args.rs) and
[native dispatch](../../src/cli_mini_native.rs)).

```text
quipu mini list --owner local
quipu mini recover --owner local --name seat --lease-seconds 300
quipu mini hold --owner local --name seat --lease-token TOKEN
quipu mini refresh --owner local --name seat --timestamp 2026-12-20T12:00:00Z
```

Use `recovery.token` from `recover` in place of TOKEN. The lease lasts
1–3600 seconds (default 300). The [recovery test](../../tests/support/mini_cli_recovery.rs)
shows that an active lease fences another recovery and merge until the
holder calls `hold`. The [refresh test](../../tests/support/mini_cli_refresh.rs)
starts with a clean mini. Refresh advances the home cut without changing
mini identity, applies zero rows on immediate replay and refuses unmerged
local writes. Always check the outcome before continuing.

### status

```text
quipu mini status --owner OWNER --name NAME [--mini FILE]
```

Calls `src/store/mini_fork.rs::GraphSetOwner::mini_fork`, then
`src/store/mini_quipu_local.rs::MiniQuipu::open`, `entry` and `head`.
Retirement state comes from `src/store/mini_quipu_retire.rs::retirement`
and `fenced` on owner-authorized reads. Missing/unreadable mini means its
head/fence are unknown, not zero or unfenced. Read the home entry afresh;
the embedded mini entry is not the authoritative last-merge record.

Q2: `MiniQuipu::open` uses `Store::open`, which can create/migrate a file.
Status must not create a missing file or mutate an existing one. Phase 2
must expose/reuse identity-checked read-only opening, following
`src/store/mini_quipu_merge_plan.rs::open_theirs` (currently private).
Do not claim the current public `open` alone proves read-only status.

### plan

```text
quipu mini plan --owner OWNER --name NAME [--mini FILE] [--mode atomic|partial-entity|partial-slot] --timestamp TIME
```

Default mode is `atomic`. Q3 uses a public read-only snapshot planner:
`merge::preview_cold_on_legacy` or `GraphSetOwner::preview_mini_quipu_cold`.
The owner checks registry, identities, base, current ownership fence and
catalog placement, then runs the shared fork planner. Existing term IDs are
looked up; new terms receive transient in-memory IDs and are reported in
`new_terms`. No dictionary rows, registry rows, facts or sidecars are written.
The routed owner uses its dedicated read pool, never its home writer.

`plan` returns `plan_digest`, identity-qualified `incoming`, `mode`,
graph-qualified `conflicts`, `receive_count`, `decide_count`, `held` and
`new_terms` under `plan`. Counts describe datums in the shared planner's two
steps. An atomic conflict makes both counts zero across all writable members.
`held` counts slots withheld by partial selection; atomic conflicts are listed
in `conflicts`, with `held` zero. A successful preview is not authorization or
a promise that a later merge passes the current home write and shape gates.

Q4 uses this portable JSON decision file (absolute graph/subject/predicate IRIs,
without angle brackets; blank-node subjects cannot be decided portably):

```json
{
  "version": 1,
  "plan_digest": "<copy plan.plan_digest verbatim>",
  "reviewer": "reviewer-name",
  "decisions": [
    {
      "graph": "urn:work",
      "subject": "urn:item",
      "predicate": "urn:value",
      "choice": "theirs"
    }
  ]
}
```

`choice` is exactly `ours` or `theirs`. Duplicate slots, unknown fields or
versions, an empty reviewer and malformed IRIs refuse. Each row must name an
actual conflict in that graph. A partial file leaves other conflicts held
according to the selected mode. There is no new resolution policy.

The digest binds the registry/base, incoming identity and head, mini member
content, home transaction head and shapes, mode, and supplied timestamp.
Keep the same `--timestamp` for plan and merge. Any home transaction (even
outside the selected members) conservatively makes an uncommitted plan stale.
Merge checks the binding and all decision slots inside its rollback boundary
before applying anything, then maps each graph's choices into native home IDs.
A stale digest or non-conflict decision refuses with exit 37 and no writes.
Reviewer is claimed provenance, never additional write authority. Decision files
are limited to 1 MiB by the CLI.

### merge

```text
quipu mini merge --owner OWNER --name NAME [--mini FILE] [--mode atomic|partial-entity|partial-slot] [--decisions FILE] --timestamp TIME
```

Calls `src/store/mini_quipu_merge.rs::GraphSetOwner::merge_mini_quipu`
with `MergeRequest`; mode defaults to `atomic`. Q4 applies to decisions.
The authenticated home process supplies the applier under existing authority.
`Merged` and `AlreadyApplied` return the native receipt; `Conflicts` returns
holds without writing; `Refused` returns current-home-shape feedback.
Partial modes remain explicit. A new mini head while a remainder is pending
refuses; finish the same incoming remainder or re-fork, as the native API says.

There is no arbitrary `--merge-id` setter: the native core derives it from
incoming, base, mode and decisions. Retain the selected mini head, mode and
decisions unchanged until reconciliation. Repeating that exact admitted input
returns `AlreadyApplied` with the original receipt, no new transactions.
This guarantee does not override registry closure or foreign-epoch admission.

### receipt

```text
quipu mini receipt --owner OWNER --name NAME --merge-id ID
```

Calls `src/store/mini_quipu_retire.rs::verify_receipts` on an authorized
home read, selects the exact ID from its returned receipts, and checks the
fork and expected incoming identity. No mini file is required. Receipt
verification checks every nonzero receive/decide transaction's merge tag;
it is not merely a successful JSON decode. An absent ID returns UNKNOWN
(75), not permission to resend or proof that a timed-out merge failed.

For a lost reply before learning the merge ID, use the exact incoming variant
below. Never guess an ID or resend a merge to discover its outcome.

### promote

```text
quipu mini promote --owner OWNER --name NAME [--mini FILE]
```

Use a dedicated remote owner on Unix with the `remote` feature. The CLI
reads `FILE.promotion.json` (default `NAME.db.promotion.json`), verifies the
pinned signature, name and graph, and contacts the configured HTTPS origin
without redirects. Local bound and standalone owners refuse this verb.

The client looks up the frozen operation first. Only `absent` permits apply.
A conflict exits 35. Otherwise the client confirms the result by lookup,
including after a lost apply reply. If confirmation is unknown (75), keep
the same signed file and retry. Save the accepted JSON as `FILE.receipt.json`
for retirement. See [the owner configuration and signing steps](../book/src/sharing/mini.md#promote-a-frozen-head).

### retire

```text
quipu mini retire --owner OWNER --name NAME [--mini FILE] --reason final-merge|abandoned|promoted --timestamp TIME
```

For `promoted`, use the bound local owner and a build with the `remote` feature.
The CLI looks up the signed proposal at the archive and compares the complete
response with the retained receipt before retiring the matching mini head.
See [retirement after remote promotion](../book/src/sharing/mini.md#retire-after-remote-promotion).

For `final-merge` and `abandoned`, the bound owner uses `RetireRequest`
and reads back the retirement and verified receipts.
The reason is required: abandonment must never be inferred from a failed
final merge. Output includes the retirement and verified home receipts.
No file deletion occurs. Final merge requires a witnessed merged head and
zero held remainder. A fully retired entry refuses repeat retirement and
never reopens; `status` reads the result.

Retirement requires a cold mini in the private owner directory. Its native
writable seam validates the identity read-only, opens only an existing file
with no-follow, and binds the writable descriptor to that validated inode
before SQL runs. It performs no migrations. Missing files, replacements and
unsafe journal/WAL/shared-memory siblings refuse before writes; failures after
writable admission preserve UNKNOWN. The legacy adapter uses the explicit
`retire_cold_on_legacy` API; ordinary native retirement APIs retain their
compatibility behavior.

The native fence commits **before** home closure. A failure after fencing is
UNKNOWN (75), with observed fence/closure reported separately; it is not a
zero-write refusal. Reconcile status before rerunning the native completion
path. A verification failure after closure likewise cannot mean “not retired.”

## JSON wire objects

The tables describe version 1. Nullable base fields are always present.
Verb-specific payloads appear only when populated. Integers are nonnegative JSON integers, strings
are UTF-8. Consumers must reject unsupported versions and validate complete
objects before using them. Unknown values are `null`, never fabricated empty
arrays, zero coordinates or successful outcomes. Paths and secrets are absent.

Registration stdout is the **one descriptor object** consumed by `aegis-zsp`:

```json
{
  "schema": "quipu-mini-descriptor/v1",
  "outcome": "OK",
  "fork_name": "seat-a",
  "owner": "board-owner",
  "home": {"store_id": "home-id", "log_epoch": "home-epoch"},
  "mini": {"store_id": "mini-id", "log_epoch": "mini-epoch"},
  "base": {
    "local_tx": 42,
    "catalog_revision": 3,
    "owner_generation": 2,
    "policy_revision": "policy-id",
    "digest": "sha256:...",
    "shapes_hash": "sha256:..."
  },
  "writable": [{"iri": "urn:board", "pinned_tx": 42}],
  "references": [],
  "mini_head": {"store_id": "mini-id", "log_epoch": "mini-epoch", "tx": 1},
  "merged_head": null,
  "holds": null,
  "remainder": null,
  "merge_id": null,
  "receipt": null,
  "error": null
}
```

This is an illustrative value, not a fixture identity. Each reference is
`{"iri": string, "owner_store_id": string, "pinned_tx": integer}`.
Writable `pinned_tx` and reference `pinned_tx` project the recorded base cut,
not a new per-member revision. `shapes_hash` pins validation; policy/catalog
revisions and owner generation retain their separate meanings. Q6: native
materialization reads references from the selected home file at that cut;
cross-owner reference entries name an owner but carry no separate epoch/cut.
Do not promise cross-owner reference revision correctness. Until a native
proof is agreed, reject such requests before creation with exit 66; never
invent a distributed cut or substitute current reference content.

For non-registration verbs, the result object has these fields.

| Field | Type / meaning |
| --- | --- |
| `schema` | Literal `quipu-mini-result/v1` |
| `verb` | `status`, `plan`, `merge`, `receipt`, `retire`, `list`, `recover`, `hold` or `refresh`. Null for an unrecognized verb. |
| `listing` | Owner inventory on successful `list` |
| `recovery` | Lease on successful `recover` or hold acknowledgement on successful `hold` |
| `refresh` | Refresh receipt including `from`, `through` and `rows_applied` when available |
| `outcome` | `OK`, `ALREADY_APPLIED`, `HELD`, `REFUSED`, or `UNKNOWN` |
| `fork_name`, `owner` | Strings when available. `fork_name` is null for `list` |
| `descriptor` | Descriptor above, or null when unavailable; nested descriptor outcome reflects its own observed completeness |
| `mini_head` | Identity-qualified cursor, or null |
| `holds` | Native conflict records, or null when not observed; empty array only for an observed conflict-free plan |
| `remainder` | Null or `{merge_id: string, incoming: string, held: integer, base: MergeBase, head_digest: string}` from `last_merge` |
| `merge_id` | Native derived ID, or null |
| `receipt` | Native `MergeReceipt`, or null |
| `receipts` | Verified native receipt array for retirement, otherwise null |
| `plan` | Native `MergePreview` described above for plan; otherwise null |
| `retirement` | Null or `{name: string, store_id: string, last_merge: string, fenced_head: integer}` |
| `state` | `{registry: "open" or "retired" or "UNKNOWN", mini_fenced: boolean or null}` |
| `error` | Null or `{code: string, detail: string, message: string, writes: "NONE" or "UNKNOWN"}` |

`MergeBase`, `MergeReceipt`, `MergeRow` and conflict record payloads retain
their native serialized fields, without CLI renaming: see
`src/store/mini_fork.rs::MergeBase`,
`src/store/mini_quipu_merge.rs::MergeReceipt`,
`src/store/mini_quipu_merge_provenance.rs::MergeRow`, and
`src/merge3.rs::DecisionRecord`. In particular a receipt contains
`merge_id`, `incoming`, `receive_tx`, `decide_tx`, `held`, `rows`, `carried`.
Transaction array zero entries mean no write for that member, not UNKNOWN.
Legacy `carried: null` remains unknown provenance, not empty evidence.

The nested wire shapes are fixed as follows (all keys required):

| Object | Exact fields and types |
| --- | --- |
| `MergeBase` | String `"home"`, or `{"mini":{"head":integer,"digest":string}}` |
| Conflict record | `subject: string, predicate: string, max_count: integer or null, base: string[], ours: string[], theirs: string[]` |
| `MergeRow` | `graph: string, slot: [string,string], origin_txs: integer[]` |
| `Carriage` | `state: string, transactions: object` keyed by origin transaction decimal strings |
| Carried transaction | `actor: string or null, source: string or null, declarations: object<string,string> or null, state: string` |

Conflict values are native RDF term strings; `max_count: null` means an
unbounded slot. Carried state preserves `observed`, `unknown-no-row` and
`unknown-no-table` rather than treating missing declarations as authenticated.
These payloads are evidence; the adapter must not add connection credentials
or configuration values to them. Outward transport retains the existing
destination scrub/admission contract, without promising free-text scrubbing.

Registration refusal/UNKNOWN uses the descriptor's exact keys with nullable
unavailable identity/base/member fields, the corresponding outcome and error.
Other verbs use the result object with the same null rules. Do not emit a
partial success object followed by an error object. `holds: null` does not
establish that all work merged; the receipt's `held` count is authoritative.

## Exit status and zero-write proof

Exit status is stable adapter classification, not a new native gate. Preserve
the native reason in `error.code` and details. Ordered native admission picks
the first refusal; never classify an unrecognized error as success.

| Exit | Outcome / refusal class |
| --- | --- |
| 0 | OK or ALREADY_APPLIED, including an explicitly requested partial merge with receipt holds |
| 20 | X1 routed writer claim |
| 21 | X2 partial catalog set |
| 22 | X3 pattern member |
| 23 | X4 multi-file or moved owner/generation |
| 24 | X5 nested fork |
| 25 | X6 reference write |
| 26 | X7 composition, writable attachment or home replacement request |
| 27 | X8 foreign identity/epoch cursor |
| 28 | Nonmember write / membership mismatch |
| 29 | Stale owner/catalog binding |
| 30 | Wrong owner identity or foreign file/epoch |
| 31 | Retired writer fence / closed registry / never-reopens |
| 32 | Base or later-head digest drift |
| 33 | Pinned-shape drift |
| 34 | Base unavailable |
| 35 | Pending remainder / held remainder |
| 36 | Legacy second-merge without witnessed base |
| 37 | Decisions hash reused or invalid decision slot |
| 38 | Atomic conflicts (HELD) |
| 39 | Current home shape refusal |
| 40 | Design reservation only. Current authority/policy/fence refusal other than retirement |
| 41 | Unmerged local writes on refresh or final retirement |
| 42 | Duplicate name, identity or existing destination |
| 43 | Declaration binding missing, unsupported or mismatched; re-fork from home |
| 44 | Recovery fence or lease refusal |
| 45 | Re-fork required |
| 46 | Refresh limit exceeded |
| 47 | Operation requires a catalog-bound mini |
| 64 | Unix owner CLI unavailable, unsupported operation, invalid argv, cursor range, local configuration or confined path |
| 65 | Design reservation only for unsupported lifecycle capabilities |
| 66 | Unsupported cross-owner reference pin (Q6) |
| 74 | Known pre-mutation I/O failure |
| 75 | UNKNOWN: lost reply, incomplete cleanup, uncertain write, unverifiable receipt |

X6/nonmember/X8 also apply to the consumer's `MiniQuipu::transact`/`at`
integration; these lifecycle verbs do not introduce a local edit command.
X7 has no positive argv: reject attach/compose/replace requests and never
invoke those paths. Foreign cursor is exit 27, distinct from a wrong mini
file at exit 30. Policy feedback at current home shapes (39) is distinct
from a violated pin (33). See the [native refusal mapping](../../src/cli_mini_wire.rs)
and [standalone restrictions](../../src/cli_mini_unbound.rs).

Every **REFUSED/HELD** result guarantees no durable store mutation. If that
cannot be established, return UNKNOWN instead. Native refusal rollback must
include dictionary interning, transactions, registry, receipts and fences,
not only visible graph facts. Registration may create then remove a fresh
candidate; its refusal leaves no destination or sidecars and no registry row.

The phase 2 disposable fixture must snapshot both stores' logical contents
(including control tables, dictionary, identities, shapes and transaction
heads) and destination directory before each refusal, invoke exact argv,
assert the distinct exit/JSON reason, reopen both stores, and compare the
same snapshots. The process fixture additionally compares database SHA-256
hashes to prove byte preservation for its cold disposable files. A header-only
mutation control proves this detects changes that table snapshots cannot.
SQLite WAL/checkpoint bytes are not the logical invariant for live stores.
For read verbs also prove no file creation or migrations. Sabotage controls
must demonstrate the snapshots detect a dictionary-only or registry-only
write. Exercise every row above where reachable, including X1-X8 through
their applicable native/adapter seams; unsupported operations must fail
before opening a writer. This document does not claim those CLI tests exist.

Reuse the native oracle/multi-member, later-head, carriage and retirement
tests plus the renamed-IRI walkthrough, rather than writing a second merge
implementation. Add lost-reply injection after commit: receipt lookup must
recover the exact original receipt and repeat input must leave heads and
receipt counts unchanged. Freeze local writing during reconciliation; never
resend UNKNOWN as a fresh merge with a new head or decisions hash.

## Acceptance and review boundary

The accepted phase 1 PR changed documentation only. Malcolm (native owner,
against ya9) and Grant (4tn consumer) review the phase 2 implementation and
resolved wire seams, with replies recorded on the owning work item. The phase 2 source
PR includes disposable acceptance; publication and green CI remain separate
from activation, deployment and release.

## Phase 2 adapter configuration and reconciliation

The phase 2 source implements `register` as an alias for `materialize` (Q1).
Both perform the same confined native creation and emit one descriptor.
`status` uses the native identity-checked read-only mini open (Q2). Preview
and portable decision encoding use the native snapshot and merge paths
described above (Q3/Q4); cross-owner references still refuse before creation
(Q6).

The local owner process sets `QUIPU_MINI_OWNERS` to an existing protected JSON
file. Version 1 has `version: 1` and an `owners` object keyed by opaque owner
handles.

The file envelope (JSON syntax, version, and owners object) is checked as a
whole. Entry fields and owner configuration are checked only for the selected
`--owner` key. A malformed entry does not block another owner's registration,
listing, or lifecycle operations. A configuration refusal includes the selected
key in `error.owner`; it never exposes configured filesystem paths.

An entry containing only `graph` and `mini_directory` selects **merge-held
standalone proposal mode**. `register` and `materialize` create a fresh store
identity and epoch with an empty base; no home store is needed. The descriptor
and status report `base: "UNBOUND"` and state `unbound`. No home cut, catalog
pin, shape revision, home path or policy is fabricated. The writable members
are the graph and its derived provenance companion: exactly `--writable graph`,
or `--writable graph --writable <companion>` in that order. The companion is
derived from `graph` with the function Seeds uses for its provenance graph
(`graph` + `-seeds-provenance` when it already has a fragment, otherwise
`graph` + `#seeds-provenance`); it is never free text. Anything else (a third
graph, a reordered pair, a lookalike companion) refuses with exit 64
`invalid-unbound-members` and `writes: "NONE"`. One project write and its
provenance therefore stay one logical graph, so a merge-held mini still cannot
scatter writes. References require a bound home and refuse here.
Local writes use the ordinary store pipeline and are restricted to the
registered members. Listing inspects local proposal identities in the private directory;
status reads the selected file without writes. `retire --reason abandoned`
installs the native persistent writer fence and retains the readable file.

`plan`, `merge`, `refresh`, receipt/recovery operations and retirement with
`final-merge` or `promoted`
refuse with exit **47**, error code `catalog-unbound`, and `writes: "NONE"`.
Binding, release and promotion are unavailable for unbound minis. The future
binding protocol must explicitly record a verified home base cut before any
merge; merely adding catalog fields to the owner map does **not** bind an
existing standalone proposal. Preserve its proposals until that protocol is
available. Partial catalog configurations refuse; missing catalog fields never
receive defaults.

A catalog-bound entry requires:

- `kind`: `legacy` or `enrolled`, explicitly; there is no fallback.
- `catalog_file`: absolute path to the existing graph-set catalog.
- `root`: existing canonical private directory holding catalog-named files.
- `graph`: an exact member selecting the configured owner.
- `mini_directory`: existing canonical private directory for confined files.
- `installed_policy`: the policy revision matching the selected catalog pin.
- `catalog_revision`, `owner_generation`: explicit current configuration pins;
  a stale owner map refuses before opening a home writer. These are distinct
  from the historical base-cut revisions in an existing fork.
- `policy`: the owner-controlled Quipu policy settings, applied before writes.
- `base_row_budget`: optional inclusive per-member row limit (default 10,000).
- `actor`: the local applier attribution, or null; this is not authentication.
- `enrolled`: the existing `GraphSetsConfig` fields for S1, or null for legacy.

The owner map and referenced credential files must be regular, owner-only
files; symlinks refuse. This environment belongs to the privileged local
orchestrator, never a remote seat. Routed owners require a Unix build with
`ownership-witness-s3` and the existing enrolled inventory/witness admission.
Unqualified attachment/composition and model-backed embedding profiles
refuse rather than silently losing their policy. The adapter never creates
the home file, adopts it, enrolls it, or changes its catalog.

Q5's read-only native seam also supports the following receipt variant:

```text
quipu mini receipt --owner OWNER --name NAME --incoming STORE@EPOCH#TX [--mode atomic|partial-entity|partial-slot] [--decisions FILE]
```

Supply exactly one of `--incoming` and `--merge-id`. Freeze incoming and mode
before submission. If merge used `--decisions`, retain and supply that exact
file too. The variant builds the same native `ReceiptKey` as merge, then
performs the authorized exact-key lookup. It neither derives a merge ID nor
resends a merge. An absent receipt stays UNKNOWN. This works without the mini
file, including after retirement; it does not revalidate the old plan against
current home. `--decisions` is exclusive with `--merge-id`.

The portable key uses a canonical decision digest (sorted graph-qualified rows,
including reviewer and plan digest), independent of JSON whitespace and row
order. It has a separate namespace from native ID-based decisions. A repeat
merge checks that exact key before stale-plan validation and returns the
original `AlreadyApplied` receipt without new transactions.

The disposable acceptance covers both explicit legacy ownership and an
enrolled owner with a verified TLS witness. It also repeats the lifecycle
under renamed graph IRIs and reconciles a discarded merge reply before a
repeat merge. Publication requires the repository quality gate and CI.

Read-only status requires a cold mini: close and checkpoint its local writer
first. The CLI uses the same strict cold reader for the legacy home and
explicit cold-reader variants of the native merge APIs. Those variants keep
the existing key, planner, admission and write transaction while preventing
reader-created WAL/shared-memory siblings. Ordinary native merge callers
retain their existing reader behavior. A home with no committed transaction
has no valid native base journal; the adapter never invents a base cut.

## Native adapter seam (phase 2 prerequisite)

The following landed library seam supports the CLI's
implementation without changing merge planning, admission order or retirement:

- `Error::mini_quipu_refusal()` returns a typed
  `mini_quipu_refusal::Refusal` for named fork, local, merge and retirement
  refusals. Unclassified errors remain unclassified; a caller must not infer
  a zero-write guarantee by parsing an error message.
- `mini_fork::merge::receipt::ReceiptKey::new(cursor, request)` freezes the
  existing native retry key before submitting a merge. Its fields come from
  the identity-qualified incoming cursor, fork name, mode, decisions hash
  and resolutions digest. Merge and read lookup use the same key builder
  and SQL predicate; neither reader computes a merge ID.
- `GraphSetOwner::lookup_mini_receipt` and explicit
  `lookup_on_legacy(catalog, home, key)` reconcile that key using a read
  snapshot and native receipt/history verification. They work after retirement
  without the mini file. `None` is UNKNOWN, never permission to resend. A
  changed mode, decisions digest, fork or incoming identity is a different
  key. Q5 no longer requires a caller to guess the ID or rerun merge just
  to discover whether it committed. The CLI wire encoding remains separate.
- `materialize_mini_quipu_confined(spec, directory, filename)` and explicit
  `materialize_confined_on_legacy` accept one filename under an existing,
  canonical owner-only directory. Creation is exclusive and no-follow; a
  destination or known sidecar already present refuses before registration.
  The opened SQLite file is identity-checked before initialization. The
  directory is trusted owner configuration, not a sandbox against a hostile
  process with the same privileged owner. No remote path is accepted.
- Failed creation checks removal of the candidate and known sidecars,
  including its writer lease. A replaced candidate is retained and reported
  as `CleanupUnknown`. A failure after registration also reports UNKNOWN,
  even when file removal and registry forgetting succeed: those actions do
  not prove the home schema is byte-for-byte or logically rolled back.

Disposable controls cover identity and mode mismatches, lost replies,
read-only lookup, history tampering, retirement without the mini file,
existing sidecars, exclusive-create races, replacement before initialization
and cleanup uncertainty. The native lifecycle and renamed-graph controls
remain the behavioral oracle; this seam does not claim CLI acceptance.

## Diagnosing invalid input

Native refusals include `error.detail`, a fixed explanation selected by the
native typed cause. It contains no caller values, paths or raw diagnostics;
existing reason codes and exit codes remain unchanged. For example, duplicate
writable/reference members return exit 64 with `invalid-mini-input` and
`detail: "duplicate graph-set member"`. A catalog member missing from the home
returns `detail: "member graph is absent from the home owner"`.

Registration on an adopted disposable home uses:

```sh
quipu mini register --owner local --name agent-a --writable urn:fixture:project --timestamp 2026-01-01T00:00:00Z
```

The owner configuration must point to the adopted home and a catalog pinned to
its **post-adoption** epoch. Create or ingest the committed member graph in that
home before registering it; listing an IRI in the catalog does not create it.
The CLI obtains a fresh mini identity and epoch from the new file; these are
not argv options. The process regression `register_adopted_store_and_name_invalid_input_branches`
proves this invocation succeeds and checks duplicate-member and absent-member
refusals without changing the home on refusal.

### Registration row budget

`register` and `materialize` accept `--base-row-budget N`, overriding the
selected owner's optional `base_row_budget` configuration key. The default
remains 10,000 transaction-visible asserted rows per member. Zero permits only
empty members; equality is accepted and excess refuses. The recorded entry
pins the chosen bound for copying and later merge digests. Legacy entries
without the field use 10,000.

The count uses `op = 1 AND tx <= cut AND (retracted_tx IS NULL OR retracted_tx > cut)`
for each selected graph. Retracted historical rows do not count; valid-time
intervals are not filtered by the wall clock. Bounded base intervals retain
their existing refusal. Explicit repeated `--writable` and `--reference` flags
select the graph set; unselected graphs stay at home. See the
[mini guide](../book/src/sharing/mini.md#select-members-and-bound-the-base).
