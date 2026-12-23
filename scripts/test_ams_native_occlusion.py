"""Negative tests for the offline native occlusion audit, no Vulkan device needed."""
import importlib.util
from pathlib import Path
import unittest

_spec = importlib.util.spec_from_file_location(
    "occlusion_audit", Path(__file__).with_name("ams-native-occlusion.py"))
audit = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(audit)


def fixture():
    sample = dict(triangles=10, vertices=30, gpu_spans_ms=2, late=False, pyramid=False)
    return dict(mode="Off", pair=0, on=False, stage="Reference", transitions=[],
                active=0, ramp_active=0, eligible=0, ramp_ms=768, frame_ms=4,
                times=[4] * 96, ramp_times=[4] * 192, deltas=[0] * 10,
                samples=[sample.copy() for _ in range(96)],
                live=[sample.copy() for _ in range(94)], live_late=0, live_samples=94)


class NativeReportTests(unittest.TestCase):
    def test_partial_live_mailbox_and_complete_frozen_pass(self):
        row = audit.audit_lap(fixture())
        self.assertEqual((row["receipts"], row["gpu_ms"], row["overall_ms"]), (94, 2, 4))

    def test_reject_missing_frames_bad_timing_or_pixel_mismatch(self):
        for key, item in (("times", [4] * 95), ("ramp_times", []), ("live", []),
                          ("samples", []), ("live_late", 5), ("active", 1),
                          ("ramp_ms", 1), ("frame_ms", float("nan")),
                          ("deltas", [0] * 9 + [1]), ("deltas", [0] * 8)):
            with self.subTest(key=key), self.assertRaises(ValueError):
                audit.audit_lap({**fixture(), key: item})

    def test_reject_stale_gpu_path_and_empty_draw(self):
        for key, item in (("pyramid", True), ("late", True), ("triangles", 0),
                          ("gpu_spans_ms", float("inf")), ("vertices", 0)):
            for window in ("live", "samples"):
                entry = fixture()
                entry[window][3][key] = item
                with self.subTest(window=window, key=key), self.assertRaises(ValueError):
                    audit.audit_lap(entry)

    def test_auto_trial_requires_eligible_draws(self):
        entry = dict(fixture(), mode="Auto", ramp_active=40,
                     transitions=[dict(stage="Trial"), dict(stage="Cooling")], stage="Cooling")
        with self.assertRaises(ValueError):
            audit.audit_lap(entry)
        entry["eligible"] = 44
        self.assertEqual(audit.audit_lap(entry)["stage"], "Cooling")

    def test_gain_is_paired_with_each_round(self):
        rows = []
        for i, reference in enumerate((4., 8., 16.)):
            for mode in audit.MODES:
                row = audit.audit_lap(fixture())
                row.update(round=i, mode=mode, frame_ms=reference, gpu_ms=reference)
                if mode == "Auto":
                    row.update(frame_ms=reference * .8, gpu_ms=reference * [.9, .6, .9][i])
                rows.append(row)
        result = audit.aggregate(rows)["Auto"]
        self.assertAlmostEqual(result["gpu_ms_gain_pct"], 10.)
        self.assertAlmostEqual(result["frame_ms_gain_pct"], 20.)
        self.assertEqual(result["gain_rounds"], 3)


if __name__ == "__main__":
    unittest.main()
