"""使用合成数据检查验收规则，避免误用实库或把未完成轮次计为通过。"""
import runpy
from pathlib import Path
import unittest

check = runpy.run_path(str(Path(__file__).with_name("check-scene-performance.py")))


def samples():
    return [
        dict(
            {key: "case" for key in check["IDENTITY"]},
            **{key: limit for key, (limit, _) in check["LIMITS"].items()},
            **{key: 7 for key in check["TOTALS"]},
            expected={**{key: 7 for key in check["TOTALS"]}, "geometry": "case"},
            source="snapshot", round=i, backend=b, missing=0, failed=0, pending=0, duplicates=0,
        )
        for i in range(1, 6)
        for b in check["BACKENDS"]
    ]


class Validation(unittest.TestCase):
    def test_identical_complete_runs(self):
        self.assertTrue(check["evaluate"](samples(), "snapshot")["passed"])

    def test_incomplete_or_incompatible_runs(self):
        rows = samples()
        for subset in ([], rows[:-1], rows[::-1]):
            with self.assertRaises(ValueError):
                check["evaluate"](subset, "snapshot")
        for key, value in [("cache", "other"), ("overview_fps", float("nan")), ("round", True),
                           ("source", "service"), ("viewport", ""), ("geometry", "changed")]:
            rows = samples()
            rows[1][key] = value
            with self.assertRaises(ValueError):
                check["evaluate"](rows, "snapshot")

    def test_missing_geometry_or_slow_cancel_is_never_averaged_away(self):
        for key, value in [("instances", 5), ("pending", 1), ("duplicates", 1), ("cancel_ms", 101)]:
            rows = samples()
            rows[-1][key] = value
            self.assertFalse(check["evaluate"](rows, "snapshot")["passed"])

    def test_one_slow_backend_fails_separately(self):
        rows = samples()
        for row in rows[::2]:
            row["overview_p95_ms"] = 78
        result = check["evaluate"](rows, "snapshot")
        self.assertFalse(result["passed"])
        self.assertEqual(result["medians"]["webgl2"]["overview_p95_ms"], 66.7)


if __name__ == "__main__":
    unittest.main()
