# W3C inference-rules fixture inventory

Companion to the [rudof inference design](shacl12-inference-rules.md).
Measured 2026-12-06 against W3C data-shapes
`bbd8296379a019802b014ccf8d8597089bf8354d`, using PyOxigraph 0.5.13.
Of the 49 approved fixture entries below, 48 are reachable from the
[inference manifest](https://github.com/w3c/data-shapes/blob/bbd8296379a019802b014ccf8d8597089bf8354d/shacl12-test-suite/tests/inference-rules/manifest.ttl).
Names are relative to that manifest, with `.ttl` omitted. The `rdfs/rdfs1` entry
is an additional, unlisted fixture; it is excluded from the suite denominator.

This is a scope inventory, not a conformance result. There are **42 reachable
Infer entries and six reachable Validate entries**. The top-level directory
contributes 36 Infer and six Validate entries; its included `rdfs/` manifest
contributes six Infer entries. Counting every fixture on disk adds the unlisted
`rdfs1` case and incorrectly reports 43 Infer entries.

## Complete case mapping

The milestone column identifies proposed work, not implemented support. First
means the initial default-layer SPARQL subset; scheduler means its next extension.
Integration includes temporary/derived data lifecycle and validation entailment.

| Case | Kind | Required behavior | Milestone |
| --- | --- | --- | --- |
| `SPARQLRule-focus-nodes-isolated` | Infer | One immutable snapshot across focus nodes of a rule. | First |
| `SPARQLRule-syntax-error` | Infer | Query syntax failure propagates. | First |
| `SPARQLRuleTemplate-example-Multiply` | Infer | Shape template, parameter binding, arithmetic. | Expressions/templates |
| `SPARQLRuleTemplate-example-SymmetricProperty` | Infer | Global template, property parameter binding. | Expressions/templates |
| `SPARQLRuleTemplate-missing-param` | Infer | Missing required parameter fails. | Expressions/templates |
| `SPARQLRuleTemplate-optional-param` | Infer | Missing optional parameter remains unbound. | Expressions/templates |
| `TripleRule-cross-product` | Infer | Predicate/object sequences produce Cartesian product. | Expressions/templates |
| `TripleRule-example-childCount` | Infer | Count/path expressions, default subject, run-once. | Expressions/templates |
| `TripleRule-example-squares` | Infer | Condition shapes and path-valued expressions. | Expressions/templates |
| `TripleRule-failure` | Infer | Node-expression evaluation failure propagates. | Expressions/templates |
| `TripleRule-global` | Infer | Subject expression without a focus node. | Expressions/templates |
| `TripleRule-skips-ill-formed` | Infer | Invalid generated triples are omitted. | Expressions/templates |
| `base-graph` | Infer | Query immutable base separately from evaluation union. | Scheduler |
| `condition-shape-class-superclass` | Infer | Class-shaped conditions include relevant superclass constraints. | Scheduler/expressions |
| `deactivated-shape` | Infer | Rules of a deactivated shape do not run. | First |
| `expectedPredicate-also-inferred` | Infer | Keep derived triples also independently inferred. | Integration |
| `expectedPredicate-example` | Infer | Materialize expected values/defaults before execution. | Integration |
| `expectedPredicate-layers` | Infer | Recompute derived triples at layer boundaries. | Integration |
| `global-symmetric` | Infer | Global CONSTRUCT with no focus binding. | First |
| `layers-decimal` | Infer | Numerically equal integer/decimal layers are grouped. | Scheduler |
| `layers-example` | Infer | Run-once rules and iterative rules across layers; external result graph. | Scheduler |
| `multiple-rule-types` | Infer | Choose a supported rule type without executing twice. | First |
| `rectangle-condition` | Infer | Filter focus nodes by condition conformance. | Scheduler |
| `rectangle-deactivated` | Infer | Ignore a deactivated rule. | First |
| `rectangle-order` | Infer | Lower-order output visible to higher-order rules. | Scheduler |
| `rectangle-prefixes` | Infer | Resolve SHACL prefix declarations. | First |
| `rectangle-simple` | Infer | Target class, `this` binding, arithmetic CONSTRUCT. | First |
| `rule-order-visibility` | Infer | Fresh graph between order groups, stable graph within each group. | Scheduler |
| `ruleProcessor-unknown-at-rule` | Infer | Unknown processor on a rule fails. | Integration |
| `ruleProcessor-unknown-at-ruleset` | Infer | Unknown processor on a containing rule set fails. | Integration |
| `ruleProcessor-unknown-included` | Validate | Included rule-set processor declarations also apply. | Integration |
| `rules-entailment-ruleset-and-all` | Validate | Combine explicit rule set and RulesEntailment selection. | Integration |
| `rules-entailment-ruleset-includes` | Validate | Follow included rule sets before validation. | Integration |
| `rules-entailment-ruleset-multiple` | Validate | Execute union of selected rule sets. | Integration |
| `rules-entailment-ruleset-validation` | Validate | Execute selected rules, exclude unrelated rules, then validate. | Integration |
| `rules-entailment-validation` | Validate | RulesEntailment preprocessing makes required values available. | Integration |
| `run-once-blank-node-feed` | Infer | Newly inferred blank-node targets feed later iteration. | Scheduler |
| `run-once-example` | Infer | Layered run-once, recursive paths, RDF 1.2 triple terms and reifiers. | Scheduler/integration |
| `run-once-shared-shapes` | Infer | Deduplicate a shared rule's overlapping target nodes. | Scheduler |
| `same-order` | Infer | Equal-order rules see the same graph in each iteration. | First |
| `temp-triples-example` | Infer | Temporary triples and annotations are cleaned up after execution. | Integration |
| `unknown-rule-type` | Infer | Unsupported active rule type fails. | First |
| `rdfs/rdfs-domain-1` | Infer | Domain rule over separate data and rules documents. | Scheduler |
| `rdfs/rdfs-domain-2` | Infer | Domain with property hierarchy. | Scheduler |
| `rdfs/rdfs-range-1` | Infer | Range rule. | Scheduler |
| `rdfs/rdfs-range-2` | Infer | Range with property hierarchy. | Scheduler |
| `rdfs/rdfs-subclass-1` | Infer | Repeated subclass/type inference. | Scheduler |
| `rdfs/rdfs-subproperty-1` | Infer | Repeated subproperty inference. | Scheduler |
| `rdfs/rdfs1` (unlisted) | Infer | Inferred RDFS types enable a shape rule with conditions; additional control outside the manifest. | Scheduler |

## Reproduce the manifest count

Check out the exact W3C revision above. Run the following with the path to its
`shacl12-test-suite/tests/inference-rules` directory as the first argument, using
Python with `pyoxigraph==0.5.13`. It reads only local fixture files and prints
entry names, kinds, statuses, and totals. It follows `mf:include` and `mf:entries`
rather than counting text matches. An unreadable file or invalid manifest fails
the command instead of becoming a zero count.

```python
from collections import Counter
from pathlib import Path
import sys

from pyoxigraph import RdfFormat, Store

root = Path(sys.argv[1]).resolve()
prefixes = """
PREFIX mf: <http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#>
PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
"""
seen = set()
entries = {}


def walk(path):
    path = path.resolve()
    path.relative_to(root)
    if path in seen:
        return
    seen.add(path)
    store = Store()
    store.load(path=path, format=RdfFormat.TURTLE, base_iri=path.as_uri())
    manifest = f"<{path.as_uri()}>"
    includes = store.query(prefixes + f"""
        SELECT ?file WHERE {{ {manifest} mf:include ?file }}
    """)
    for row in includes:
        from urllib.parse import unquote, urlparse
        url = urlparse(row["file"].value)
        assert url.scheme == "file" and not url.netloc
        walk(Path(unquote(url.path)))
    rows = store.query(prefixes + f"""
        SELECT ?entry ?kind ?status WHERE {{
            {manifest} mf:entries/rdf:rest*/rdf:first ?entry .
            ?entry a ?kind ; mf:status ?status .
        }}
    """)
    for row in rows:
        key = row["entry"].value
        assert key not in entries, key
        entries[key] = (
            str(path.relative_to(root)),
            row["kind"].value.rsplit("#", 1)[-1],
            row["status"].value.rsplit("#", 1)[-1],
        )


walk(root / "manifest.ttl")
for key, value in sorted(entries.items()):
    print(*value, key)
counts = Counter(kind for _, kind, _ in entries.values())
assert counts == {"Infer": 42, "Validate": 6}, counts
assert all(status == "approved" for _, _, status in entries.values())
print(dict(counts), "total", len(entries))
```

Observed final line: `{'Infer': 42, 'Validate': 6} total 48`. Dictionary key order
does not affect the assertion. Parsing and manifest enumeration have succeeded;
the proposed Rust processor tests have not yet been implemented or run.
