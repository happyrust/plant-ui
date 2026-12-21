"""Offline checks for timing attribution and matched comparisons."""

import copy
import unittest

from cpu_report import MARKS, summarize
from profile_matrix import compare, plan


def fixture():
    rows = []
    for n in range(4):
        row = {key: 100 + n * 20 + i for i, key in enumerate(MARKS)}
        row.update(tick=n + 2, submits=2, submitMs=0.2, next=100 + (n + 1) * 20)
        rows.append(row)
    return {
        "cpu": {
            "frames": rows,
            "loads": [
                {"start": 10, "assetRead": 11, "assetPrepared": 13, "assetDone": 17}
            ],
            "events": [[5, 60], [121, 52], [180, 55]],
        }
    }


def series():
    return [
        dict(
            scene="dense",
            look="e3d",
            kind="clean",
            mode=m,
            round=n,
            frames=240,
            size=[960, 540],
            vendor="test",
            arch="test",
            binary="x",
            records="y",
            fps=100 if m != "C" else 110,
            p95=10,
        )
        for n in (1, 2)
        for m in ("A", "B", "C", "repeat")
    ]


class Timing(unittest.TestCase):
    def test_partition(self):
        x = summarize(fixture(), 2, 4)
        self.assertEqual(x["fps"], 50)
        self.assertEqual(x["longTasks"], 1)
        self.assertEqual(x["assetTimes"]["assetRead-assetPrepared"]["total"], 2)
        t = x["timing"]
        self.assertAlmostEqual(sum(t[k]["mean"] for k in ["app", "render", "gap"]), 20)
        self.assertEqual(t["submitCalls"]["mean"], 0.2)

    def test_callback_and_queue_samples(self):
        sample = fixture()
        sample["cpu"]["animationFrames"] = [[0, 118], [1, 139], [2, 159], [3, 180]]
        sample["cpu"]["fences"] = [
            {"tick": 2, "submitted": 115, "callback": 118},
            {"tick": 3, "submitted": 135, "callback": 150},
            {"tick": 4, "submitted": 155, "failed": True},
        ]
        result = summarize(sample, 2, 4)
        self.assertEqual(result["completionBeforeNextFrame"], 1)
        self.assertEqual(result["completionSamples"], 2)
        self.assertEqual(result["completionUpperMs"]["median"], 9)
        self.assertEqual(result["callbackSamples"], 4)
        sample["cpu"]["animationFrames"].reverse()
        with self.assertRaises(ValueError):
            summarize(sample, 2, 4)

    def test_bad_timeline(self):
        for key, value in [
            ("tick", 2),
            ("lastSubmit", 0),
            ("first", 99),
            ("visible", float("nan")),
            ("submits", 0),
        ]:
            f = fixture()
            f["cpu"]["frames"][1][key] = value
            with self.assertRaises(ValueError):
                summarize(f, 2, 4)
        with self.assertRaises(ValueError):
            summarize({}, 2, 4)

    def test_pairing(self):
        rows = series()
        report = compare(rows, 2)
        self.assertAlmostEqual(report["paired"]["A-C"]["fps"]["median"], 10)
        self.assertEqual(report["paired"]["A-repeat"]["fps"]["median"], 0)
        for data in (rows[:-1], rows + [rows[0]], [], rows[:2]):
            with self.assertRaises(ValueError):
                compare(data, 2)
        for key, value in [
            ("arch", "other"),
            ("binary", "other"),
            ("records", "other"),
            ("fps", float("inf")),
        ]:
            bad = copy.deepcopy(rows)
            bad[0][key] = value
            with self.assertRaises(ValueError):
                compare(bad, 2)

    def test_order(self):
        cases = list(plan("dense", "pbr", "gpu", 6))
        self.assertEqual(len(cases), 18)
        self.assertEqual(
            len({tuple(x[4] for x in cases[i : i + 3]) for i in range(0, 18, 3)}), 6
        )


if __name__ == "__main__":
    unittest.main(verbosity=2)
