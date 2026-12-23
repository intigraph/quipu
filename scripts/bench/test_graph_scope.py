import io
import json
import runpy
import unittest
from collections import Counter
from contextlib import redirect_stdout
from pathlib import Path

probe = runpy.run_path(str(Path(__file__).with_name("graph-scope.py")))


def sample(graphs, ms=1):
    return dict(counts={"complete": graphs}, results=list(range(10)), partial=False,
                cpu=[500000, 2, 1, 100], load=4, ms=ms, quota="800000 100000")


class Report(unittest.TestCase):
    def test_matrix(self):
        cases = list(probe["schedule"]())
        self.assertEqual(Counter(Counter(cases).values()), {6: 96})
        data = (json.dumps(dict(case=c, rows=[dict(sample(c[1]), cache=kind)
                                              for kind in ["cold"] + ["warm"] * 5]))
                for c in cases)
        with redirect_stdout(io.StringIO()) as out:
            probe["report"](data)
        self.assertEqual(out.getvalue().count(" | yes | "), 192)

    def test_percentiles_totals_and_identity(self):
        rows = [sample(45, ms) for ms in range(1, 21)]
        summarize = probe["summarize"]
        stats = summarize(rows, 45, [sample(45)])
        self.assertEqual(stats[:-1], [20, "10.00/19.00/20.00", "10.000", 40, 20,
                                      2000, "900/0/0/0/0", 0, "yes"])
        self.assertEqual(summarize(rows, 45, [])[-2], "unknown")
        rows[0]["results"].reverse()
        self.assertEqual(summarize(rows, 45, [sample(45)])[-2], "no")
        rows[0].update(partial=True, counts=dict(complete=42, busy=1, capacity=1, timeout=1))
        del rows[1]["counts"]
        self.assertEqual(summarize(rows, 45, [sample(45)])[6:9],
                         ["852/1/1/1/0", 1, "incomplete"])


if __name__ == "__main__":
    unittest.main()
