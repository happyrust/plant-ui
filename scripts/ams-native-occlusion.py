"""Audit native Bevy occlusion replay logs. No browser FPS is inferred here."""
import argparse
import json
import math
import re
from collections import Counter
from pathlib import Path
from statistics import mean, median

MODES = ("Off", "On", "Auto")
FRAMES = 96


def require(ok, message):
    if not ok:
        raise ValueError(message)


def percentile(values, fraction):
    return sorted(values)[math.ceil(len(values) * fraction) - 1]


def positive(value):
    return type(value) in (int, float) and math.isfinite(value) and value > 0


def audit_lap(lap):
    mode = lap["mode"]
    require(mode in MODES, "Unknown mode")
    require(type(lap["pair"]) is int and lap["pair"] >= 0, "Invalid round")
    require(type(lap["on"]) is bool, "Invalid final switch")
    require(len(lap["times"]) == FRAMES and len(lap["ramp_times"]) == 2 * FRAMES,
            "Incomplete motion trajectory")
    require(all(positive(t) for t in lap["times"] + lap["ramp_times"]), "Invalid frame duration")
    require(positive(lap["frame_ms"]) and positive(lap["ramp_ms"]), "Invalid elapsed time")
    require(lap["frame_ms"] + 1e-5 >= mean(lap["times"]) and
            lap["ramp_ms"] + 1e-4 >= sum(lap["ramp_times"]), "Invalid queue drain timing")
    require(lap["deltas"] == [0] * 10, "Missing capture or changed pixels")
    live, samples = lap["live"], lap["samples"]
    require(len(samples) == FRAMES, "Incomplete frozen pass")
    require(FRAMES * 3 // 4 <= len(live) == lap["live_samples"] <= FRAMES,
            "Missing real-time GPU receipts")
    require(0 <= lap["active"] <= FRAMES and 0 <= lap["ramp_active"] <= FRAMES * 2,
            "Invalid activation count")
    for sample in live + samples:
        require(all(positive(sample[k]) for k in ("triangles", "vertices", "gpu_spans_ms")),
                "No measured main draw")
        require(type(sample["late"]) is bool and sample["late"] is sample["pyramid"],
                "Late pass and pyramid disagree")
    require(all(t["late"] is lap["on"] for t in samples), "Frozen GPU path did not apply")
    require(sum(s["late"] for s in live) == lap["live_late"], "Incorrect live path count")
    if mode in ("Off", "On"):
        on = mode == "On"
        require(lap["on"] is on and lap["active"] == on * FRAMES and
                lap["ramp_active"] == on * 2 * FRAMES and all(t["late"] is on for t in live),
                "Reference switch changed")
    else:
        require(lap["on"] == (lap["stage"] in ("Trial", "Enabled")), "Inconsistent auto stage")
        if lap["active"] + lap["ramp_active"]:
            require(lap["eligible"] > 0 and any(t["stage"] == "Trial" for t in lap["transitions"]),
                    "Trial without an eligible view")
    return {
        "round": lap["pair"], "mode": mode, "frame_ms": lap["frame_ms"],
        "start_ms": lap["ramp_ms"] / (2 * FRAMES),
        "overall_ms": (lap["ramp_ms"] + FRAMES * lap["frame_ms"]) / (3 * FRAMES),
        "p95": percentile(lap["times"], .95), "p99": percentile(lap["times"], .99),
        "worst": max(lap["times"]), "requests": lap["active"], "ramp_requests": lap["ramp_active"],
        "late": lap["live_late"], "receipts": len(live),
        "gpu_ms": mean(t["gpu_spans_ms"] for t in live),
        "frozen_gpu_ms": mean(t["gpu_spans_ms"] for t in samples),
        "clipper": mean(t["triangles"] for t in live),
        "vertices": mean(t["vertices"] for t in live),
        "stage": lap["stage"], "transitions": lap["transitions"],
    }


def aggregate(rows):
    groups = {mode: [r for r in rows if r["mode"] == mode] for mode in MODES}
    summary = {}
    for mode, group in groups.items():
        result = {k: median(x[k] for x in group) for k in (
            "frame_ms", "overall_ms", "start_ms", "gpu_ms", "frozen_gpu_ms", "vertices", "clipper")}
        for k in ("late", "receipts", "requests", "ramp_requests"):
            result[k] = sum(x[k] for x in group)
        for k in ("p95", "p99", "worst"):
            result["max_" + k] = max(x[k] for x in group)
        result["stage_counts"] = dict(Counter(x["stage"] for x in group))
        for k in ("gpu_ms", "frame_ms", "overall_ms", "clipper"):
            changes = [100 * (1 - b[k] / a[k]) for a, b in zip(groups["Off"], group, strict=True)]
            result[k + "_gain_pct"] = median(changes)
            result[k + "_gain_range"] = [min(changes), max(changes)]
        result["gain_rounds"] = sum(
            b["gpu_ms"] <= .9 * a["gpu_ms"] and b["frame_ms"] < a["frame_ms"]
            for a, b in zip(groups["Off"], group, strict=True))
        summary[mode] = result
    return summary


def audit_log(path, rounds=6):
    devices, rows, forecasts, packs = [], [], [], []
    success = False
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if "test result: ok. 1 passed;" in line:
            success = True
        require(not re.search(r"panicked at|ERROR\s+bevy|test result: FAILED|^error(\[|:)", line),
                f"Render or test failure in {path.name}")
        for token, dest in (("OCC_DEVICE ", devices), ("OCC_PACK ", packs),
                            ("[plant-occlusion] ", forecasts), ("OCC_LAP ", rows)):
            if token in line:
                item = json.loads(line.split(token, 1)[1])
                dest.append(audit_lap(item) if token == "OCC_LAP " else item)
                break
    require(success and len(devices) == 1 and len(rows) == rounds * 3, "Incomplete test log")
    device = devices[0]
    require(device["backend"] == "Vulkan" and all(device[k] is True for k in (
        "timestamp", "pipeline_stats", "culling", "indirect", "immediates",
        "storage_textures_ge_12", "storage_buffers_ge_10")), "Missing device support")
    require((device["width"], device["height"]) == (1440, 900), "Wrong resolution")
    require(positive(device["instances"]) and positive(device["triangles"]), "Empty scene")
    require(forecasts and all(s["event"] == "forecast" and 0 <= s["saving"] <= 1 and
            0 <= s["coverage"] <= 1 and len(s["mask"]) == 576 and
            not (s["bounded"] and s["eligible"]) for s in forecasts), "Invalid predictor events")
    require(len(packs) <= 1 and all(0 < p["bytes"] <= 64 * 1024 * 1024 for p in packs),
            "Invalid motion batch budget")
    for i in range(rounds):
        order = i // 2 % 3
        expected = MODES[order:] + MODES[:order]
        if i % 2:
            expected = expected[::-1]
        group = rows[i * 3: i * 3 + 3]
        require(all(x["round"] == i for x in group) and tuple(x["mode"] for x in group) == expected,
                "Unexpected order or missing pair")
    return dict(device=device, packed=packs, counts=dict(rounds=rounds, laps=len(rows),
                motion_frames=len(rows) * FRAMES * 3, frozen_samples=len(rows) * FRAMES,
                pixel_checks=len(rows) * 10, forecasts=len(forecasts),
                bounded=sum(s["bounded"] for s in forecasts)),
                predictor_us_p95=percentile([x["us"] for x in forecasts], .95),
                peak_coverage=max(x["coverage"] for x in forecasts),
                peak_saving=max(x["saving"] for x in forecasts),
                summary=aggregate(rows), detail=rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+")
    parser.add_argument("--rounds", type=int, default=6, choices=range(1, 21))
    args = parser.parse_args()
    scenes = {}
    for path in args.logs:
        try:
            report = audit_log(path, args.rounds)
        except (KeyError, TypeError, ValueError) as err:
            raise SystemExit(f"{path}: {err}") from err
        scene = report["device"]["scene"]
        require(scene not in scenes, f"Duplicate scene {scene}")
        scenes[scene] = report
    print(json.dumps(scenes, ensure_ascii=False, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
