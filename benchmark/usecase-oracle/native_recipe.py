"""Translate scenario inputs into scratch-store recipes."""
import temporal_cases as tc

T0, TO, TT, TR, TD = tc.T0, tc.TO, tc.TT, tc.TR, tc.TD

def step(at, before, after, start):
    rows = [{"value": v, "from": start, "to": None, "op": "retract"} for v in before if v not in after]
    rows += [{"value": v, "from": start, "to": None, "op": "assert"} for v in after if v not in before]
    return [{"at": at, "rows": rows}] if rows else []

def recipe(case, path, given=None):
    base, ours, theirs = case["base"], case["ours"], case["theirs"]
    given = tc.INPUTS[case["case"]] if given is None else given  # inputs only
    dec = given["decision"]
    r = {"schema": "quipu-native-input/v1", "case": case["case"], "path": "fork-promote",
         "max_count": 1 if case["card"] == "one" else None,
         "base": {"at": T0, "rows": [{"value": v, "from": T0, "to": None, "op": "assert"} for v in base]},
         "fork_at": "2026-01-01T01:00:00Z",
         "ours": step(TO, base, ours, TO), "theirs": step(TT, base, theirs, TT),
         "decision_at": TD, "resolution": None, "probes": []}
    if case["case"] == "C7":  # ours closes a at To and reclaims it at Tr (design C7)
        r["ours"] = [{"at": TO, "rows": [{"value": "a", "from": TO, "to": None, "op": "retract"}]},
                     {"at": TR, "rows": [{"value": "a", "from": TR, "to": None, "op": "assert"}]}]
    side = {"ours": ours, "theirs": theirs, "base": base, "both": sorted(set(ours) | set(theirs))}
    if dec in side:
        r["resolution"] = side[dec]
    elif dec == "value":
        r["resolution"] = list(given["values"])
    # continue / defer / None: no resolution
    if path == "share":
        r["path"] = "share"
        r["decision"] = dec
        r["resolution"] = list(given["values"]) if dec == "value" else None
    if not r["base"]["rows"]:
        r["base"] = None
    return r
