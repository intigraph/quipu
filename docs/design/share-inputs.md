# Repository share producer inputs

The Python release builder takes an executable index adapter in argument five.
The publisher's existing `QUIPU_SHARE_BOBBIN` and `QUIPU_SHARE_BOBBIN_SHA256`
must select and pin the owner-supplied adapter. The legacy prepare wrapper
takes that adapter in argument four. A raw index CLI is incompatible.

Both publishers also require `QUIPU_SHARE_INDEXER_SHA256`, the SHA-256 of the
indexer binary that the adapter runs, as 64 lowercase hex characters. They
refuse before any build when it is missing or malformed.

The published provenance keeps the two programs apart.

| Field | Value | Source |
|---|---|---|
| `adapter_sha256` | Hash of the adapter file | Measured by the publisher |
| `indexer_sha256` | `QUIPU_SHARE_INDEXER_SHA256` | Pin given by the adapter owner |

The publisher does not see the indexer binary, so it records the pin without
checking it. The adapter inherits the setting. Its owner must make the adapter
refuse an indexer binary that does not match.

A new archive must carry both fields. An older archive has neither. It has
`bobbin_sha256` instead and still verifies. The verifier refuses an archive
with neither form, with only one of the two new fields, or with a malformed
value.

The adapter runs in the private build directory with isolated home and cache.
It receives six positional arguments in order.

1. Materialized corpus directory
2. Repository slug
3. Fresh absolute path for the SQLite graph
4. Verified ONNX model path
5. Verified tokenizer path
6. Embedding dimension

The adapter owner supplies the same inclusion rules, chunk export, private
store configuration and embedding settings as the previous producer. Use the
provided model and tokenizer, keep all work private, and return zero only
after closing the database. Quipu copies the database and applies its usual
shape, policy, provider and receiver checks.

For external identifiers, supply `QUIPU_SHARE_PUBLIC_NAMES` to both builder
and receiver as a trusted JSON array of exact public IRIs, for example
`["https://w3id.org/intigraph/example/id/jobs/publish"]`. The owner validates
the identifiers before supplying them. Never derive this list from a share.
Omission admits only Quipu's standard renamed entities. Malformed lists,
unlisted external names and aliases fail validation.
