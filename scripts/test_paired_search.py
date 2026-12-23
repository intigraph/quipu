import unittest

from paired_search import interval, paired


class ProjectBootstrap(unittest.TestCase):
    def test_repeats_average_before_project_draws(self):
        rows = [
            dict(project="a", task="x", round=i, reader=0, negative=False,
                 mode=mode, success=mode == "strict" and i == 0)
            for i in range(2) for mode in ("global", "strict")
        ]
        deltas = paired(rows, "global", "strict")
        self.assertEqual(interval(deltas), (0.5, 0.5, 0.5))
        deltas["b", "y"] = -1
        deltas["b", "z"] = 1
        self.assertEqual(interval(deltas), (1 / 6, 0, 0.5))
        for broken in [rows[1:], rows + rows]:
            with self.assertRaises(ValueError):
                paired(broken, "global", "strict")


if __name__ == "__main__":
    unittest.main()
