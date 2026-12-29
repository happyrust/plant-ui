"""Offline checks for reproducible full-workbench comparisons."""

import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from urllib.parse import parse_qs

from PIL import Image

from matrix import check_levels, checked, run_matrix


def sample():
    phases = range(0, 32, 8)
    return dict(
        adapter=dict(fallback=False, storage=8, vendor="amd", arch="test"),
        expected=4,
        meshRequests=1,
        size=[8, 8],
        active=32,
        idle=0,
        resumed=True,
        loadingMs=100,
        frames=[10] * 32,
        visible=[4] * 32,
        gpu=[],
        draws=[
            dict(phase=k, instances=4, triangles=10, invalidIndexedDraws=0)
            for k in phases
        ],
        captures=[dict(phase=k, file=f"view-{i}.png") for i, k in enumerate(phases)],
        pipelines={},
        stateFrames={"Reference": 32},
        phasePipelines={str(k): {"clustering": 1} for k in phases},
        lodSnapshots=[
            dict(phase=k, status="Reference enabled=false caps=2", levels=[4, 0, 0, 1])
            for k in phases
        ],
        auto="Reference enabled=false caps=2",
    )


INFO = {"summary": {"instances": 4}, "meshHash": {"a.mesh": "test"}}
OPTIONS = dict(backend="webgpu", gpu=1, count=32, audit=1)
EARLY = "mesh preprocessing (early GPU occlusion culling)"
LATE = "mesh preprocessing (late GPU occlusion culling)"


class Checks(unittest.TestCase):
    def test_active_then_cooling_needs_both_dispatches_and_hiz(self):
        d = sample()
        d.update(
            auto="Cooling enabled=false caps=2",
            stateFrames={"Trial": 8, "Cooling": 24},
            enabledFrames=8,
            pipelines={EARLY: 2, LATE: 1, "depth_2mips_fallback": 8},
        )
        d["lodSnapshots"][0]["status"] = "Trial enabled=true caps=2"
        d["phasePipelines"]["0"] = d["pipelines"].copy()
        opts = dict(OPTIONS, gpu_occlusion="auto")
        checked(d, opts, INFO)
        bad_phase = {**d, "phasePipelines": {**d["phasePipelines"], "0": {EARLY: 1}}}
        with self.assertRaises(ValueError):
            checked(bad_phase, opts, INFO)
        for key in d["pipelines"]:
            bad = {**d, "pipelines": {**d["pipelines"], key: 0}}
            with self.subTest(key=key), self.assertRaises(ValueError):
                checked(bad, opts, INFO)
        with self.assertRaises(ValueError):
            checked(d, dict(opts, gpu=0), INFO)
        with self.assertRaises(ValueError):
            checked(d, OPTIONS, INFO)

    def test_fallback_is_explicit_and_never_active(self):
        d = sample()
        d["auto"] = "Reference enabled=false caps=0"
        opts = dict(OPTIONS, gpu_occlusion="on")
        gl = dict(opts, backend="webgl2")
        with self.assertRaises(ValueError):
            checked(d, opts, INFO)
        checked(d, opts, INFO, stock=True)
        d_gl = {
            **d,
            "adapter": dict(fallback=False, unmasked=True),
            "draws": [
                {"phase": k, "instances": 2, "offscreen": True, "model": True, "pass": "main", "vertices": 18}
                for k in range(0, 32, 8)
            ],
        }
        checked(d_gl, gl, INFO)
        for data, opt, stock in ((d, opts, True), (d_gl, gl, False)):
            for extra in (
                {"history": [[0, "Trial enabled=true caps=2"]]},
                {"pipelines": {EARLY: 1}},
                {"auto": None},
            ):
                with self.subTest(extra=extra), self.assertRaises(ValueError):
                    checked({**data, **extra}, opt, INFO, stock=stock)

    def test_stock_auto_fallback_requires_explicit_expectation(self):
        d = {**sample(), "auto": "Reference enabled=false caps=0"}
        opts = dict(OPTIONS, gpu_occlusion="auto")
        with self.assertRaises(ValueError):
            checked(d, opts, INFO)
        checked(d, opts, INFO, stock=True)
        with self.assertRaises(ValueError):
            checked(sample(), opts, INFO, stock=True)

    def test_unverified_timing_must_not_count_as_forced_culling(self):
        timed = dict(OPTIONS, gpu_occlusion="on", audit=0, gpu=0)
        d = dict(sample(), draws=[], captures=[])
        with self.assertRaises(ValueError):
            checked(d, timed, INFO)
        d.update(enabledFrames=32, auto="Reference enabled=true caps=2")
        checked(d, timed, INFO)
        d["enabledFrames"] = 31
        with self.assertRaises(ValueError):
            checked(d, timed, INFO)

    def test_a_different_lod_at_one_phase_is_not_a_lossless_pair(self):
        before, after = sample(), sample()
        check_levels(before, after)
        after["lodSnapshots"][2]["levels"] = [2, 2, 0, 0.6]
        with self.assertRaisesRegex(ValueError, "LOD geometry"):
            check_levels(before, after)

    def test_foreign_look_cannot_be_relabelled_as_an_e3d_run(self):
        with self.assertRaisesRegex(ValueError, "Only E3D"):
            checked(sample(), dict(OPTIONS, look="unsupported"), INFO)

    def test_active_pass_and_loaded_model_do_not_prove_camera_coverage(self):
        opts = dict(OPTIONS, audit=0, gpu=0)
        valid = dict(
            sample(),
            expected=25346,
            captures=[],
            draws=[],
            visible=[25346, 25346, 15877, 25346] * 8,
        )
        scene = {"summary": {"instances": 25346}}
        checked(valid, opts, scene)
        for values in ([], [8, 2, 0, 4] * 8, [25346] * 31, [-1, 25346] * 16):
            with self.subTest(values=values), self.assertRaises(ValueError):
                checked(dict(valid, visible=values), opts, scene)

    def test_bad_samples(self):
        for extra in [
            dict(meshRequests=-1),
            dict(loadingMs=float("nan")),
            dict(draws=sample()["draws"][:-1]),
            dict(captures=sample()["captures"][:1] * 4),
            dict(size=[0, 8]),
        ]:
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                checked({**sample(), **extra}, OPTIONS, INFO)
        for invalid in (float("nan"), float("inf"), -1, None):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                checked(
                    {**sample(), "gpu": [invalid] + [1] * 31, "captures": []},
                    dict(OPTIONS, audit=0),
                    INFO,
                )


class Matrix(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.build = self.root / "build"
        self.site = self.root / "site"
        self.out = self.root / "out"
        (self.build / "pkg").mkdir(parents=True)
        self.site.mkdir()
        for ext in [".js", "_bg.wasm"]:
            (self.build / "pkg" / ("rs-plant-webgpu" + ext)).write_bytes(b"pkg")
        (self.site / "dense.manifest.json").write_bytes(b"{}")
        self.enterContext(patch("matrix.verify_snapshot", return_value=INFO))
        self.browser = self.enterContext(
            patch("matrix.run_browser", side_effect=self.emit)
        )
        self.options = dict(
            site=self.site,
            build=self.build,
            out=self.out,
            variants="BA",
            scenes=["dense"],
            looks=["e3d"],
            backend="webgpu",
            warm=20,
            count=32,
            rounds=0,
        )

    def emit(self, site, folder, query, timeout):
        folder.mkdir(parents=True, exist_ok=True)
        d = sample()
        if parse_qs(query).get("lod") == ["auto"]:
            d["lod"] = [2, 2, 0, 0.6]
            for row in d["lodSnapshots"]:
                row["levels"] = d["lod"]
            for draw in d["draws"]:
                draw["triangles"] = 6
        if parse_qs(query)["audit"] == ["0"]:
            d.update(draws=[], captures=[], auto=None)
            if parse_qs(query)["gpu"] == ["1"]:
                d["gpu"] = [4] * 32
        for item in d["captures"]:
            image = Image.new("RGB", (8, 8), (20, 20, 20))
            image.putpixel((0, 0), (200, 200, 200))
            if "mesh_opt" in parse_qs(query):
                image.putpixel((1, 0), (21, 20, 20))
            image.save(folder / item["file"])
        (folder / "http.log").write_text('"GET /assets/meshes/a.mesh HTTP/1.1" 200 -')
        (folder / "result.json").write_text(json.dumps(d), encoding="utf-8")
        return d

    def summary(self):
        return json.loads((self.out / "summary.json").read_bytes())

    def _large_scene(self, fault=None):
        info = {"summary": {"instances": 8192}, "meshHash": {"a.mesh": "test"}}
        if fault == "no_opportunity":
            info["lodReduction"] = "none"
        self.enterContext(patch("matrix.verify_snapshot", return_value=info))
        original = self.emit

        def emit(site, folder, query, timeout):
            d = original(site, folder, query, timeout)
            mode = parse_qs(query).get("lod", ["off"])[0]
            reduced = mode in ("auto", "adaptive") and fault not in ("both", "no_opportunity")
            d.update(expected=8192, visible=[8192] * 32)
            d["lod"] = [4096, 4096, 0, 0.75] if reduced else [8192, 0, 0, 1]
            for row in d["lodSnapshots"]:
                row["levels"] = d["lod"]
            for row in d["draws"]:
                row.update(instances=8192, triangles=7500 if reduced and fault != "no_draw" else 10000)
            if mode == "adaptive" and fault == "missing":
                d["lodSnapshots"].pop(1)
            if mode == "adaptive" and fault == "middle":
                d["lodSnapshots"][1]["levels"] = [8192, 0, 0, 1]
            (folder / "result.json").write_text(json.dumps(d), encoding="utf-8")
            return d

        self.browser.side_effect = emit
        return dict(self.options, variants="S", looks=["e3d"])

    def test_both_auto_and_adaptive_staying_full_must_fail(self):
        opts = self._large_scene("both")
        for order in ["S", "SC", "CS"]:
            out = self.out / order
            with self.subTest(order=order), self.assertRaisesRegex(ValueError, "no evidence"):
                run_matrix(**dict(opts, out=out, variants=order))
            failure = json.loads((out / "failure.json").read_bytes())
            self.assertEqual((failure["status"], failure["variant"]), ("failed", "D"))

    def test_single_auto_needs_an_independent_control(self):
        opts = self._large_scene("both")
        with self.assertRaisesRegex(ValueError, "no evidence"):
            run_matrix(**dict(opts, variants="D"))

    def test_missing_phase_is_insufficient(self):
        with self.assertRaisesRegex(ValueError, "Missing or duplicate"):
            run_matrix(**self._large_scene("missing"))
        self.assertEqual(json.loads((self.out / "failure.json").read_bytes())["status"], "insufficient")

    def test_mid_orbit_fallback_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "different LOD geometry"):
            run_matrix(**self._large_scene("middle"))

    def test_unchanged_draws_cannot_claim_inventory_savings(self):
        with self.assertRaisesRegex(ValueError, "No visible geometry"):
            run_matrix(**self._large_scene("no_draw"))

    def test_declared_no_opportunity_is_not_a_speedup(self):
        self.assertEqual(run_matrix(**self._large_scene("no_opportunity")), 0)
        self.assertEqual(self.summary()["checks"][-1]["lodOutcome"], "no_opportunity")

    def test_webgl_ui_draw_is_not_a_model(self):
        d = sample()
        d["adapter"]["unmasked"] = True
        d["draws"] = [
            {"phase": k, "instances": 1, "vertices": 120, "offscreen": True,
             "model": True, "pass": "main"} for k in range(0, 32, 8)
        ]
        opts = dict(OPTIONS, backend="webgl2", gpu=0)
        checked(d, opts, INFO)
        d["draws"][1].update(model=False)
        with self.assertRaisesRegex(ValueError, "missing WebGL"):
            checked(d, opts, INFO)

    def test_adaptive_checks_the_correct_cold_start_reference(self):
        from matrix import adaptive_reference

        self.assertEqual(adaptive_reference("e3d", 8191), "C")
        self.assertEqual(adaptive_reference("e3d", 8192), "D")
        self.assertEqual(adaptive_reference("e3d", 25_344), "D")
        with self.assertRaises(ValueError):
            adaptive_reference("unsupported", 25_344)
        original = self.browser.side_effect

        def emit(site, folder, query, timeout):
            d = original(site, folder, query, timeout)
            d["lod"] = [4, 0, 0, 1]
            if parse_qs(query).get("lod") == ["adaptive"]:
                with Image.open(folder / "view-0.png") as im:
                    image = im.copy()
                image.putpixel((1, 0), (22, 20, 20))
                image.save(folder / "view-0.png")
            (folder / "result.json").write_text(json.dumps(d), encoding="utf-8")
            return d

        self.browser.side_effect = emit
        self.assertEqual(run_matrix(**dict(self.options, variants="S")), 1)
        report = self.summary()
        self.assertEqual(report["differences"], ["dense-e3d-S-0"])
        self.assertEqual(report["checks"][-1]["reference"], "C")

    def test_single_variant_gets_its_missing_control(self):
        self.assertEqual(run_matrix(**dict(self.options, variants="B")), 1)
        self.assertEqual([x["variant"] for x in self.summary()["checks"]], ["A", "B"])

    def test_reverse_order_and_one_byte_difference_still_fail(self):
        self.assertEqual(run_matrix(**self.options), 1)
        report = self.summary()
        self.assertEqual(report["differences"], ["dense-e3d-B-0"])
        case = next(x for x in report["checks"] if x["variant"] == "B")
        self.assertEqual(case["reference"], "A")
        self.assertEqual(len(case["diffs"]), 4)
        for f in case["diffs"]:
            self.assertEqual((f["changed"], f["maxChannel"], f["above1"]), (1, 1, 0))

    def test_chained_references_use_same_lod_control_even_in_reverse_order(self):
        opts = dict(self.options, variants="FDC", repeat_baseline=True)
        self.assertEqual(run_matrix(**opts), 1)
        checks = self.summary()["checks"]
        self.assertEqual(
            {x["variant"]: x.get("reference") for x in checks if not x.get("repeat")},
            {"A": None, "C": "A", "D": "C", "F": "D"},
        )
        self.assertEqual(
            [x["variant"] for x in checks if x.get("repeat")], ["A", "C", "D"]
        )

    def test_repeat_baseline_uses_identical_options_and_strict_comparison(self):
        opts = dict(self.options, variants="A", repeat_baseline=True)
        self.assertEqual(run_matrix(**opts), 0)
        a, b = self.browser.call_args_list
        self.assertEqual(a.args[2], b.args[2])
        self.assertNotEqual(a.args[1], b.args[1])
        repeated = next(row for row in self.summary()["checks"] if row.get("repeat"))
        self.assertEqual(repeated["reference"], "A")
        self.assertEqual([x["changed"] for x in repeated["diffs"]], [0] * 4)
        self.assertEqual(run_matrix(**opts), 0)
        self.assertEqual(self.browser.call_count, 2)
        image = b.args[1] / "view-0.png"
        image.write_bytes(b"corrupt")
        with self.assertRaises(ValueError):
            run_matrix(**opts)

    def test_timing_keeps_requested_order_and_summary_is_rebuilt_from_raw_cases(self):
        opts = dict(self.options, audit=False, rounds=2)
        self.assertEqual(run_matrix(**opts), 0)
        rows = self.summary()["rows"]
        self.assertEqual([r["variant"] for r in rows], list("BAAB"))
        (self.out / "summary.json").write_bytes(b"{}")
        self.assertEqual(run_matrix(**opts), 0)
        self.assertEqual(self.browser.call_count, 4)
        self.assertEqual(rows, self.summary()["rows"])

    def test_active_timing_must_follow_the_diagnostic_camera_trajectory(self):
        def different_pose(site, folder, query, timeout):
            data = self.emit(site, folder, query, timeout)
            if parse_qs(query)["audit"] == ["0"]:
                # Same frame count and peak coverage, different camera at one phase.
                data["visible"][16] = 1
                (folder / "result.json").write_text(json.dumps(data), encoding="utf-8")
            return data

        self.browser.side_effect = different_pose
        with self.assertRaisesRegex(ValueError, "camera coverage"):
            run_matrix(**dict(self.options, variants="A", rounds=1))

    def test_changed_result_or_bindings_cannot_be_reused(self):
        self.assertEqual(run_matrix(**self.options), 1)
        result = self.out / "dense-e3d-A-0" / "result.json"
        original = result.read_bytes()
        result.write_bytes(original + b" ")
        with self.assertRaises(ValueError):
            run_matrix(**self.options)
        result.write_bytes(original)
        (self.build / "pkg" / "rs-plant-webgpu.js").write_bytes(b"changed")
        with self.assertRaises(ValueError):
            run_matrix(**self.options)

    def test_reject_empty_duplicate_or_out_of_range_workloads(self):
        for extra in (
            dict(scenes=[]),
            dict(looks=[]),
            dict(looks=["e3d", "e3d"]),
            dict(looks=["unsupported"]),
            dict(scenes=["dense", "dense"]),
            dict(backend="invalid"),
            dict(timeout=0),
            dict(stock=True, audit=False, rounds=1),
            dict(stock=True, backend="webgl2"),
            dict(count=31),
            dict(warm=1201),
            dict(rounds=31),
        ):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                run_matrix(**{**self.options, **extra})
        self.browser.assert_not_called()


if __name__ == "__main__":
    unittest.main(verbosity=2)
