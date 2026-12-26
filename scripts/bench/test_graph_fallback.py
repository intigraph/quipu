import io
import runpy
import unittest
from collections import Counter
from contextlib import redirect_stdout
from pathlib import Path

probe = runpy.run_path(str(Path(__file__).with_name("graph-fallback.py")))


def row(case, cache="warm", timeouts=0):
    commits = dict(none=0, one=1, repeated=13)[case]
    attached = 195 if case == "none" else 0
    return dict(cache=cache, quota="800000 100000", bounded=False, commits=commits,
                eligible=195, attached=attached, independent=195 - attached,
                shared=int(case == "none"), ms=200, keyword_ms=3000,
                cpu=[1_000_000, 10, 5, 500_000], partial=timeouts > 0, results=[1, 2],
                counts={"complete": 195 - timeouts, **({"timeout": timeouts} if timeouts else {})})


def rows(case, **kwargs):
    return [row(case, cache, **kwargs) for cache in ["cold"] + ["warm"] * 5]


def render(**kwargs):
    entries = [dict(case=case, rows=rows(case, **(kwargs if case == "one" else {})))
               for case in probe["schedule"]()]
    with redirect_stdout(io.StringIO()) as out:
        probe["report"](entries)
    return out.getvalue()


class Fallback(unittest.TestCase):
    def test_schedule_balances_cases_and_positions(self):
        cases = list(probe["schedule"]())
        self.assertEqual(Counter(cases), dict(none=6, one=6, repeated=6))
        for start in range(3):
            self.assertEqual(Counter(cases[start::3]), dict(none=2, one=2, repeated=2))

    def test_control_must_share_one_complete_scan(self):
        for change in [dict(attached=194), dict(shared=0), dict(independent=1), dict(commits=1),
                       dict(partial=True), dict(counts={"complete": 194, "timeout": 1})]:
            samples = rows("none")
            samples[3].update(change)
            with self.assertRaisesRegex(ValueError, "control did not share"):
                probe["check"]("none", samples)

    def test_wrong_quota_bound_commit_count_or_length_is_refused(self):
        for change in [dict(quota="max 100000"), dict(bounded=True), dict(commits=2)]:
            samples = rows("one")
            samples[0].update(change)
            with self.assertRaises(ValueError):
                probe["check"]("one", samples)
        with self.assertRaises(ValueError):
            probe["check"]("one", rows("one")[:-1])

    def test_busy_host_is_refused(self):
        probe["admit"](8, lambda: (7.9, False))
        for state in [(8, False), (1, True)]:
            with self.assertRaises(SystemExit):
                probe["admit"](8, lambda state=state: state)

    def test_calibration_takes_the_first_size_in_the_window_or_bisects(self):
        choose = probe["choose"]
        self.assertEqual(choose(lambda n: (n / 600, 1))["root"], 120_000)
        chosen = choose(lambda n: (n / 400, 1))
        self.assertEqual([t["root"] for t in chosen["tried"]], [12_000, 48_000, 120_000, 84_000])
        self.assertEqual(chosen["root"], 84_000)
        for unreachable in [1, 9999]:
            with self.assertRaises(SystemExit):
                choose(lambda n, ms=unreachable: (ms, 1))

    def test_partial_run_is_inconclusive(self):
        with self.assertRaisesRegex(ValueError, "inconclusive"):
            probe["report"]([dict(case="none", rows=rows("none"))])

    def test_conclusion_never_claims_the_production_cause(self):
        self.assertIn("NOT reproduced", render())
        lost = render(timeouts=3)
        self.assertIn("36 of 36 one-commit searches lost coverage", lost)
        self.assertIn("does not prove", lost)


if __name__ == "__main__":
    unittest.main()
