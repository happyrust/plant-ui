"""Exercise frame pacing and evidence failures without requiring a browser."""
import importlib.util
from pathlib import Path
import unittest

_spec = importlib.util.spec_from_file_location(
    "frame_budget", Path(__file__).with_name("check-ams-frame-budget.py"))
budget = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(budget)


class FrameBudgetTests(unittest.TestCase):
    def test_fps_uses_elapsed_time_and_intervals(self):
        data = budget.frame_times([[t, 1, 8] for t in (0, 10, 20, 60)], 2, 7)
        self.assertEqual(data["fps"], 50)
        self.assertEqual(data["frames"], 4)
        self.assertEqual(data["p95"], 40)

    def test_idle_ui_is_not_a_model_draw(self):
        with self.assertRaisesRegex(ValueError, "missing active frame"):
            budget.frame_times([[0, 20, 8], [10, 20, 7], [20, 20, 9]], 2, 7)

    def test_bad_clocks_and_short_windows_are_rejected(self):
        for times in [(0, 0, 20), (20, 10, 30), (10, 30), (0, 20, float("nan"))]:
            with self.subTest(times=times), self.assertRaises(ValueError):
                budget.frame_times([[t, 1] for t in times], 1, 0)


if __name__ == "__main__":
    unittest.main()
