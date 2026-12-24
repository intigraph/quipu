#!/usr/bin/env python3
"""Synthetic controls for the fixed-set paired trial. No real queries or outcomes."""
import contextlib
import copy
from fractions import Fraction
import io
import json
from pathlib import Path
import tempfile
import unittest

import fixed_set_trial as trial


def make_plan(size=60):
    tasks = [{"id": f"t{i}", "family": f"f{i}", "class": "absent" if i % 5 == 0 else "why",
              "answerable": i % 5 != 0} for i in range(size)]
    arm = {"budget": {"calls": 2, "tokens": 2000}}
    return {
        "schema_version": 1, "synthetic": True, "rules": dict(trial.RULES),
        "query_set_sha256": trial.query_set_digest(tasks), "tasks": tasks,
        "spent_families": ["old"], "independence": "attested",
        "controls": [
            {"family": "c1", "class": "why", "answerable": True, "passed": True},
            {"family": "c2", "class": "absent", "answerable": False, "passed": True},
        ],
        "baseline": {"name": "global", "sha256": "a" * 64, **copy.deepcopy(arm)},
        "candidate": {"name": "strict", "sha256": "b" * 64, **copy.deepcopy(arm)},
        "scoring": {"sha256": "c" * 64, "blind": True},
    }


def make_results(plan, wins, losses, both=0):
    pairs = [(False, True)] * wins + [(True, False)] * losses + [(True, True)] * both
    pairs += [(False, False)] * (len(plan["tasks"]) - len(pairs))
    return {"plan_sha256": trial.digest(plan), "outcomes": [
        {"task": task["id"], "baseline": left, "candidate": right}
        for task, (left, right) in zip(plan["tasks"], pairs, strict=True)]}


def score(plan, results):
    return trial.score(plan, results, trial.digest(plan))


class ExactTest(unittest.TestCase):
    def test_tail_matches_hand_counts(self):
        self.assertEqual(trial.upper_tail(0, 0), 1)
        self.assertEqual(trial.upper_tail(0, 7), 1)
        self.assertEqual(trial.upper_tail(5, 5), Fraction(1, 32))
        self.assertEqual(trial.upper_tail(4, 5), Fraction(6, 32))

    def test_critical_wins_and_planned_power(self):
        self.assertIsNone(trial.critical_wins(4))
        self.assertEqual(trial.critical_wins(5), 5)
        for size, wins, power in ((20, 15, .6172), (40, 26, .9456)):
            self.assertEqual(trial.critical_wins(size), wins)
            self.assertAlmostEqual(float(trial.upper_tail(wins, size, Fraction(3, 4))), power, places=4)


class Plan(unittest.TestCase):
    def refuse(self, message, **changes):
        with self.assertRaisesRegex(ValueError, message):
            trial.validate_plan({**make_plan(), **changes})

    def test_complete_plan_supports_inference(self):
        report = trial.check(make_plan())
        self.assertEqual(report["inference_blocked_by"], [])
        self.assertEqual((report["families"], report["wins_needed_at_minimum"]), (60, 26))

    def test_every_field_is_required_and_no_other_is_accepted(self):
        for name in make_plan():
            plan = make_plan()
            del plan[name]
            with self.subTest(name), self.assertRaisesRegex(ValueError, "exactly these fields"):
                trial.validate_plan(plan)
        self.refuse("exactly these fields", interim_looks=2)

    def test_decision_rule_cannot_move(self):
        for name, value in (("alpha", .1), ("min_discordances", 39), ("planning_win_share", .8),
                            ("test", "mcnemar-two-sided"), ("ties", "drop"), ("passes", 2),
                            ("passes", True), ("extensions", 1), ("extensions", False)):
            with self.subTest(name=name, value=value):
                self.refuse("fixed decision rule", rules={**trial.RULES, name: value})

    def test_invalid_plans(self):
        plan = make_plan()
        tasks = plan["tasks"]
        self.refuse("only synthetic", synthetic=False)
        self.refuse("only synthetic", synthetic=1)
        self.refuse("schema_version", schema_version=True)
        self.refuse("does not match its digest", tasks=tasks[:-1])
        self.refuse("duplicate task id", tasks=tasks + tasks[:1])
        self.refuse("nonempty list", tasks=[])
        self.refuse("spent family", spent_families=["f3"])
        self.refuse("spent_families", spent_families=[])
        self.refuse("arms must differ", candidate=plan["baseline"])
        self.refuse("share one budget", candidate={**plan["candidate"], "budget": {"calls": 3, "tokens": 2000}})
        self.refuse("positive integer", candidate={**plan["candidate"], "budget": {"calls": True}})
        self.refuse("scoring sha256", scoring={"sha256": "tbd", "blind": True})
        self.refuse("independence", independence="probably")
        self.refuse("share a family", controls=[{**plan["controls"][0], "family": "f1"}])

    def test_query_set_digest_ignores_order_only(self):
        tasks = make_plan()["tasks"]
        self.assertEqual(trial.query_set_digest(tasks), trial.query_set_digest(tasks[::-1]))
        moved = [{**tasks[0], "family": "g"}, *tasks[1:]]
        self.assertNotEqual(trial.query_set_digest(tasks), trial.query_set_digest(moved))


class Score(unittest.TestCase):
    def test_decision_boundary_at_minimum(self):
        plan = make_plan()
        for wins, verdict in ((26, "candidate_better"), (25, "advantage_not_shown"), (0, "advantage_not_shown")):
            with self.subTest(wins):
                report = score(plan, make_results(plan, wins, 40 - wins))
                self.assertEqual((report["verdict"], report["discordances"]), (verdict, 40))
                self.assertEqual(report["p_value"] <= .05, verdict == "candidate_better")

    def test_39_discordances_are_inconclusive_even_when_all_win(self):
        plan = make_plan()
        for wins, losses in ((39, 0), (0, 39), (0, 0)):
            report = score(plan, make_results(plan, wins, losses))
            self.assertEqual((report["verdict"], report["p_value"]), ("inconclusive", None))

    def test_all_discordances_count_beyond_the_minimum(self):
        plan = make_plan()
        report = score(plan, make_results(plan, 30, 30))
        self.assertEqual((report["verdict"], report["discordances"]), ("advantage_not_shown", 60))

    def test_ties_are_separate_and_do_not_move_the_test(self):
        plan = make_plan()
        few, many = (score(plan, make_results(plan, 28, 12, both)) for both in (3, 17))
        self.assertEqual(few["p_value"], many["p_value"])
        self.assertEqual(few["overall"], {"candidate_only": 28, "baseline_only": 12,
                                          "ties_both_succeed": 3, "ties_both_fail": 17})
        for name, total in few["overall"].items():
            self.assertEqual(sum(row[name] for row in few["by_class"]), total)
        self.assertEqual([(row["class"], row["expected"]) for row in few["by_class"]],
                         [("absent", "abstain"), ("why", "answer")])

    def test_early_stop_extension_and_repeat_are_refused(self):
        plan = make_plan()
        results = make_results(plan, 40, 0)
        rows = results["outcomes"]
        for changed, message in (
                (rows[:40], "whole fixed set"), ([], "whole fixed set"),
                (rows + [{**rows[0], "task": "extra"}], "whole fixed set"),
                (rows + rows[:1], "scored twice"),
                ([{**rows[0], "candidate": 1}, *rows[1:]], "true or false"),
                ([{**rows[0], "candidate": None}, *rows[1:]], "true or false")):
            with self.subTest(message), self.assertRaisesRegex(ValueError, message):
                score(plan, {**results, "outcomes": changed})

    def test_plan_is_bound_before_scoring(self):
        plan = make_plan()
        recorded, results = trial.digest(plan), make_results(plan, 30, 10)
        edited = copy.deepcopy(plan)
        edited["candidate"]["sha256"] = "d" * 64
        with self.assertRaisesRegex(ValueError, "recorded digest"):
            trial.score(edited, results, recorded)
        with self.assertRaisesRegex(ValueError, "another plan"):
            score(edited, results)

    def test_family_floor(self):
        plan = make_plan(39)
        self.assertEqual(trial.check(plan)["inference_blocked_by"], [trial.INFEASIBLE])
        with self.assertRaisesRegex(ValueError, "infeasible"):
            score(plan, make_results(plan, 39, 0))
        plan = make_plan(40)
        self.assertEqual(score(plan, make_results(plan, 40, 0))["verdict"], "candidate_better")

    def test_unsupported_assumptions_leave_counts_only(self):
        why, absent = make_plan()["controls"]
        tasks = make_plan()["tasks"]
        linked = [{**tasks[0], "family": "f1"}, *tasks[1:]]
        cases = (
            ("dependent pairs", {"tasks": linked, "query_set_sha256": trial.query_set_digest(linked)}),
            ("independence", {"independence": "unknown"}),
            ("not blind", {"scoring": {"sha256": "c" * 64, "blind": False}}),
            ("no control", {"controls": [absent]}),
            ("no abstention", {"controls": [why]}),
            ("no abstention", {"controls": []}),
            ("control failed", {"controls": [why, {**absent, "passed": False}]}),
        )
        for reason, changes in cases:
            plan = {**make_plan(), **changes}
            with self.subTest(reason):
                report = score(plan, make_results(plan, 60, 0))
                self.assertEqual((report["verdict"], report["p_value"]), ("descriptive_only", None))
                self.assertEqual(report["overall"]["candidate_only"], 60)
                self.assertIn(reason, " ".join(report["inference_blocked_by"]))


class CommandLine(unittest.TestCase):
    def run_cli(self, *args):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = trial.main([str(arg) for arg in args])
        return code, out.getvalue(), err.getvalue()

    def test_exit_codes(self):
        with tempfile.TemporaryDirectory() as directory:
            plan_path, results_path = Path(directory, "plan.json"), Path(directory, "results.json")
            plan = make_plan()
            plan_path.write_text(json.dumps(plan))
            results_path.write_text(json.dumps(make_results(plan, 26, 14)))
            code, out, _ = self.run_cli("check", plan_path)
            recorded = json.loads(out)["plan_sha256"]
            self.assertEqual((code, recorded), (0, trial.digest(plan)))
            code, out, _ = self.run_cli("score", plan_path, results_path, "--plan-sha256", recorded)
            self.assertEqual((code, json.loads(out)["verdict"]), (0, "candidate_better"))
            code, out, err = self.run_cli("score", plan_path, results_path, "--plan-sha256", "0" * 64)
            self.assertEqual((code, out), (2, ""))
            self.assertIn("recorded digest", err)
            plan_path.write_text(json.dumps({**plan, "independence": "unknown"}))
            self.assertEqual(self.run_cli("check", plan_path)[0], 1)
            repeated = '{"synthetic": false, ' + json.dumps(plan)[1:]
            for broken, message in ((repeated, "duplicate JSON key"), ("{", "refused"), ("[]", "exactly these fields")):
                plan_path.write_text(broken)
                code, out, err = self.run_cli("check", plan_path)
                self.assertEqual((code, out), (2, ""))
                self.assertIn(message, err)


if __name__ == "__main__":
    unittest.main()
