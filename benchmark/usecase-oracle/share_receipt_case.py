"""Explicit share-only no-op contract; frozen generic cases stay unchanged.

The first successful application records one empty receive transaction. This
is an application receipt, not a zero-length fact interval or a fact change.
"""
from temporal_cases import T0, TO

CASE = {
    "schema": "quipu-usecase-oracle/v1",
    "case": "C1b-share-receipt",
    "source": "docs/design/merge-behaviour.md#3-rules-every-use-case-shares",
    "path": "share", "card": "one",
    "base": ["a"], "ours": ["b"], "theirs": ["a"],
    "expected_current": ["b"],
    "expected_history": [{"value": "a", "from": T0, "to": TO},
                         {"value": "b", "from": TO, "to": None}],
    "expected_transactions": [{"role": "receive", "close": [], "assert": []}],
    "expected_report": {"kind": "one-side", "held": 0},
}
INPUT = {"decision": None}
