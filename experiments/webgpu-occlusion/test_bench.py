"""Offline correctness checks for the WebGPU experiment."""

import copy
import json
import os
import struct
import tempfile
import unittest

from browser import data_path
from fixture import read_mesh, transform
from report import collect, deltas, percentile, summarize
from suite import check, compare, MODES, OPAQUE


def tiny_mesh():
    return (
        struct.pack("<3I", 0, 1, 2)
        + struct.pack("<9f", 0, 0, 0, 1, 0, 0, 0, 1, 0)
        + struct.pack("<9f", *(0, 0, 1) * 3)
        + bytes(28)
        + struct.pack("<8i", -112, 3, -108, 3, -80, 3, -52, 0)
    )


def sample(mode="off"):
    return dict(
        scene="open",
        mode=mode,
        side=8,
        layers=1,
        warm=20,
        count=3,
        audit=False,
        gpuTime=True,
        samples=[6, 7, 8],
        gpuSamples=[1, 2, 3],
        errors=[],
        warnings=[],
        bevy=dict(
            culling=True, backend="BrowserWebGpu", uniform=True, textures=8, buffers=16
        ),
        adapter=dict(
            fallback=False,
            features=["indirect-first-instance", "timestamp-query"],
            vendor="amd",
            architecture="gcn-4",
        ),
        size=[960, 540],
        ua="test",
        objects=704,
        triangles=287488,
        submissions=6,
    )


class Geometry(unittest.TestCase):
    def test_mesh(self):
        i, v, n = read_mesh(tiny_mesh())
        self.assertEqual((len(i), len(v), len(n)), (3, 3, 3))
        self.assertEqual(v[1], (1, 0, 0))

    def test_bad_mesh(self):
        for blob in (
            b"",
            tiny_mesh()[:-1],
            struct.pack("<I", 9) + tiny_mesh()[4:],
            tiny_mesh()[:12] + struct.pack("<f", float("nan")) + tiny_mesh()[16:],
        ):
            with self.assertRaises(ValueError):
                read_mesh(blob)

    def test_rotation_and_translation(self):
        t = dict(
            scale=[2, 1, 1],
            translation=[10.0, 3.0, 2.0],
            rotation=[0.0, 0.0, 2**-0.5, 2**-0.5],
        )
        for got, want in zip(transform(t, [1, 0, 0]), [10.0, 5.0, 2.0]):
            self.assertAlmostEqual(got, want)
        for got, want in zip(transform(t, [1, 0, 0], True), [0.0, 1.0, 0.0]):
            self.assertAlmostEqual(got, want)


class Benchmark(unittest.TestCase):
    def test_summary(self):
        row = summarize(sample())
        self.assertEqual(row["gpu_ms"], 2)
        self.assertEqual(row["p95_ms"], 8)
        self.assertAlmostEqual(row["fps"], 1000 / 7)
        self.assertEqual(percentile(list(range(1, 101)), 0.95), 95)
        rows = [
            dict(on=dict(t=a), off=dict(t=b), depth=dict(t=c))
            for a, b, c in [(1, 2, 4), (9, 6, 8), (4, 4, 2)]
        ]
        self.assertEqual(deltas(rows, "t")["off"]["median_pct"], 0)
        self.assertEqual(deltas(rows, "t")["off"]["runs_pct"], [-50, 50, 0])

    def test_reject_invalid(self):
        options = dict(scene="open", mode="off", count=3, warm=20)
        check(sample(), options)
        for key, value in [
            ("samples", [1, 2]),
            ("gpuSamples", [-1, 2, 3]),
            ("size", [0, 0]),
            ("profile", "normal"),
            ("scene", "wall"),
            ("mode", "on"),
        ]:
            with self.assertRaises(ValueError):
                check({**sample(), key: value}, options)
        for key, value in [("fallback", True), ("features", [])]:
            bad = sample()
            bad["adapter"][key] = value
            with self.assertRaises(ValueError):
                check(bad, options)
        bad = sample()
        bad["bevy"]["culling"] = False
        with self.assertRaises(ValueError):
            check(bad, options)

    def test_audit_gate(self):
        s = sample("on")
        s.update(
            audit=True,
            gpuTime=False,
            captures=[dict(instances={OPAQUE: 700}) for _ in range(4)],
            pipelines={
                "depth_2mips_fallback": 80,
                "mesh preprocessing (early GPU occlusion culling)": 8,
                "mesh preprocessing (late GPU occlusion culling)": 8,
            },
        )
        opts = dict(scene="open", mode="on", count=3, warm=20)
        check(s, opts)
        for k in s["pipelines"]:
            bad = copy.deepcopy(s)
            del bad["pipelines"][k]
            with self.assertRaises(ValueError):
                check(bad, opts)

    def test_collect_complete_and_matched_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = data_path(tmp)
            for m in MODES:
                f = root / f"open-{m}-r1"
                f.mkdir()
                (f / "result.json").write_text(json.dumps(sample(m)), encoding="utf-8")
            self.assertEqual(len(collect(root)["scenes"]["open"]["rounds"]), 1)
            (f / "result.json").write_text(
                json.dumps({**sample(m), "side": 7}), encoding="utf-8"
            )
            with self.assertRaises(ValueError):
                collect(root)
            (f / "result.json").unlink()
            with self.assertRaises(ValueError):
                collect(root)

    def test_check_grid_and_schedule(self):
        opts = dict(
            scene="open",
            mode="off",
            count=3,
            warm=20,
            profile="plain",
            audit=False,
            gpu=True,
            side=8,
            layers=12,
        )
        check(sample(), opts)
        for key, value in [
            ("side", 9),
            ("objects", 700),
            ("layers", 12),
            ("gpuTime", False),
            ("audit", True),
            ("samples", [1, float("nan"), 3]),
            ("gpuSamples", [1, float("inf"), 3]),
        ]:
            with self.assertRaises(ValueError):
                check({**sample(), key: value}, opts)
        with tempfile.TemporaryDirectory() as tmp:
            root = data_path(tmp)
            plan = dict(
                scenes=["open"],
                rounds=2,
                warm=20,
                count=3,
                profile="plain",
                side=8,
                layers=12,
                audit=False,
                clock=True,
            )
            (root / "request.json").write_text(json.dumps(plan), encoding="utf-8")
            for m in MODES:
                folder = root / f"open-{m}-r1"
                folder.mkdir()
                (folder / "result.json").write_text(
                    json.dumps(sample(m)), encoding="utf-8"
                )
            with self.assertRaisesRegex(ValueError, "Incomplete planned matrix"):
                collect(root)

    def test_pixel_difference(self):
        from PIL import Image

        with tempfile.TemporaryDirectory() as tmp:
            root = data_path(tmp)
            for mode in MODES:
                f = root / f"open-{mode}-audit"
                f.mkdir()
                pic = Image.new("RGB", (960, 540), "black")
                pic.paste("white", (0, 0, 100, 100))
                if mode == "on":
                    pic.putpixel((0, 0), (0, 0, 0))
                pic.save(f / "check.png")
                view = dict(
                    phase=0,
                    file="check.png",
                    instances={OPAQUE: 9},
                    triangles={OPAQUE: 45},
                )
                (f / "result.json").write_text(
                    json.dumps(dict(captures=[view])), encoding="utf-8"
                )
            out = compare(root, "open")
            self.assertEqual(out["on"][0]["pixels_gt8"], 1)
            self.assertEqual(out["depth"][0]["changed"], 0)


if __name__ == "__main__":
    for key in ("TEMP", "TMP", "TMPDIR"):
        data_path(os.environ[key])
    unittest.main(verbosity=2)
