import copy
import unittest

from startup_report import startup


def fixture():
    def resource(path, t):
        return dict(path=path, start=t, request=t+1, headers=t+2, end=t+3, bytes=7)

    frames = [
        dict(first=i, next=i + 10, lastSubmit=i + 6, gate=gate, **{gate: i + 2})
        for i, gate in zip(range(30, 80, 10), ["waitMeshes"] + ["settling"] * 4)
    ]
    frames[0].update(recordsStart=31, recordsDecoded=32, recordsQueued=33)
    frames[1].update(uploadReceipt=41, proxyStart=43, proxyEnd=44)
    frames[-1].update(tick=0)
    return dict(
        startup=dict(
            begin=1, inputs=2, wasm=10, start=20, ready=74,
            resources=[resource("/pkg/x.wasm", 3), resource("/assets/meshes/a.mesh", 25)],
        ),
        loadingMs=54,
        cpu=dict(
            startupFrames=frames,
            loads=[dict(start=36, assetRead=37, assetPrepared=38, assetDone=39)],
        ),
    )


class Startup(unittest.TestCase):
    def test_final_frame_clipped_and_overlapping_costs_separate(self):
        x = startup(fixture(), ["a.mesh"])
        self.assertEqual(x["modelMs"], 54)
        self.assertEqual(x["gateMs"]["settling"], 34)
        self.assertEqual(x["preFrameMs"] + sum(x["gateMs"].values()), 54)
        self.assertEqual(x["submitGapsMs"], 16)
        self.assertEqual(x["proxyTotalMs"], 1)
        self.assertEqual(x["lastReceiptMs"], 21)
        self.assertEqual(x["lastConversionMs"], 19)

    def test_an_interruption_requires_four_new_stable_frames(self):
        from startup_report import GATES

        for gate in GATES:
            if gate == "settling":
                continue
            data = fixture()
            rows = data["cpu"]["startupFrames"]
            # Last four frames include an interruption and only two ready frames.
            rows[2].pop("settling")
            rows[2].update({"gate": gate, gate: 52})
            with self.subTest(gate=gate), self.assertRaisesRegex(ValueError, "stable"):
                startup(data, ["a.mesh"])
            rows[-1].pop("tick")
            for t in [80, 90]:
                rows.append(dict(first=t, next=t + 10, gate="settling", settling=t + 2))
            rows[-1]["tick"] = 0
            data["startup"]["ready"] = 94
            data["loadingMs"] = 74
            self.assertEqual(startup(data, ["a.mesh"])["modelMs"], 74)

    def test_corrupt_evidence(self):
        original = fixture()
        for key, value, index in [
            ("first", 50, 1), ("next", 50, 0), ("tick", 1, -1),
            ("tick", 0, 1), ("gate", "waitScene", 2), ("proxyEnd", 42, 1),
            ("uploadReceipt", None, 1), ("lastSubmit", float("inf"), 2),
            ("recordsDecoded", 20, 0), ("settling", 75, -1),
        ]:
            d = copy.deepcopy(original)
            d["cpu"]["startupFrames"][index][key] = value
            with self.subTest(key=key, index=index), self.assertRaises(ValueError):
                startup(d, ["a.mesh"])
        for change in [
            lambda d: d.update(loadingMs=57),
            lambda d: d["cpu"].update(loads=[]),
            lambda d: d["startup"]["resources"][1].update(path="/api/v1/meshes/a.mesh"),
            lambda d: d["startup"]["resources"][0].update(end=19),
        ]:
            d = fixture()
            change(d)
            with self.assertRaises(ValueError):
                startup(d, ["a.mesh"])
