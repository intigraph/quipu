# Strict RDF term responses (v2)

Explicitly send `Accept: application/vnd.quipu.rdf-terms.v2+json` to `/query`.
Only that exact media type selects this format. `/version` advertises
`quipu.query/rdf-terms-v2` in `read_contracts`. Capability absence is UNKNOWN:
require both the capability and the exact response Content-Type and `contract`.
An older server may return a legacy response; reject it without a retry or
automatic downgrade. Default JSON and existing W3C formats are unchanged.

SELECT returns `contract`, `result_kind: "select"`, ordered `columns`, `count`,
`rows` and `truncated: false`. Every row has every column; UNBOUND is JSON `null`.
Duplicate rows and query order are retained. ASK returns `contract`,
`result_kind: "ask"` and a boolean `result`.

| Term | Cell |
| --- | --- |
| IRI | `{"type":"uri","value":"https://example.org/id"}` |
| Blank node | `{"type":"bnode","value":"opaque-label"}` |
| String | `{"type":"literal","value":"text","datatype":"http://www.w3.org/2001/XMLSchema#string"}` |
| Typed literal | `{"type":"literal","value":"001","datatype":"http://www.w3.org/2001/XMLSchema#integer"}` |
| Language literal | `{"type":"literal","value":"hello","datatype":"http://www.w3.org/1999/02/22-rdf-syntax-ns#langString","xml:lang":"en"}` |

All bound values are strings, including numbers larger than JSON's exact integer
range. Literal datatype IRIs are always explicit. Only `rdf:langString` carries
`xml:lang`, and it requires a valid language tag. IRIs are absolute and never
prefix-compacted. Lexical content is never used to guess a term's kind.

Lossless means the RDF term represented by the engine Value. It cannot recover
spelling already canonicalized during ingestion. Arbitrary valid datatype IRIs
and ill-typed lexical forms are retained. Blank labels preserve aliases within
one store/epoch/cut; they are not portable identifiers across stores or cuts.

## Whole-response refusals

Refusals raised by the strict v2 conversion name `quipu.query/rdf-terms-v2` and
one bounded reason, listed below. No partial rows, placeholder references or
downgraded literals are returned. Errors that occur before conversion, such as
authentication, parse, budget or admission failures, keep their ordinary HTTP
status and body and do not carry a v2 reason.

| Reason | Meaning |
| --- | --- |
| `unresolved-ref` | Dictionary reference cannot be resolved. |
| `invalid-iri` | Invalid IRI or blank-node identifier. |
| `invalid-lang` | Invalid language tag or missing language metadata. |
| `invalid-datatype` | Invalid datatype IRI. |
| `bytes` | Opaque bytes have no admitted RDF term representation. |
| `triple-term` | RDF triple terms are outside v2. |
| `unsupported-kind` | Graph results, federation/`SERVICE`, native `BNODE()` expressions or owner-qualified history are outside v2. |
| `malformed-result` | Duplicate/invalid columns or undeclared row bindings. |
| `truncated` | The query row ceiling prevented a complete result. |
| `response-limit` | Serialization would exceed its response reservation. |

Current local HTTP reads have a 1 MiB v2 output limit. Authorized composed reads
also retain their existing response reservation and authorization checks.
SELECT/ASK query scope, inference and truncation headers retain their existing
meaning. V2 does not enlarge graph coverage, assert primary profiling or provide
projection freshness: applications must validate their separately admitted
store/epoch/principal/graph/cut bindings. An out-of-projection ROOT query remains
UNKNOWN; an empty relation is not a substitute for missing coverage.

V2 evaluation uses the existing read-only query-reference cache for IRI constants
absent from the persistent dictionary, including `VALUES` and `IRI()` results.
It never turns those IRIs into strings or interns them as a side effect. Use the
library's synchronous `rdf_terms_v2::evaluate` scope around query evaluation
before `serialize_bounded`; its mode restores on success, error and unwind.
Stored blank nodes are supported. Native `BNODE()` is refused because its
legacy evaluator represents generated blank nodes as strings.
