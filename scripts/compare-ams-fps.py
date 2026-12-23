"""Compare matched AMS camera runs and verify rendered pixels using the saved PNGs."""
import argparse
import json
import statistics
from pathlib import Path

from PIL import Image, ImageChops, ImageStat


def check(value, message):
    if not value:
        raise ValueError(message)


def read_run(folder):
    data = json.loads((folder / "result.json").read_bytes())
    check(data.get("ok") and not data["errors"], f"{folder} did not finish cleanly")
    check(data["rows"] == data["summary"]["rows"], "incomplete records")
    check(data["uniqueRequests"] == data["summary"]["unique"], "incomplete geometry")
    check(data.get("diag") and data["loads"], "load_timing=1 required for comparison")
    load = data["loads"][0]
    check(load["instances_created"] == data["summary"]["instances"], "missing instances")
    check(load["completed_assets"] == data["uniqueRequests"], "missing assets")
    check(load["mesh_upload_backlog"] == 0, "uploads pending")
    check(data.get("viewport") == [1440, 900], "unexpected viewport")
    return data


def pixels(folder, name):
    with Image.open(folder / f"{name}.png") as image:
        check(image.size == (1440, 900), "unexpected image size")
        return image.crop((310, 210, 1100, 730)).convert("RGB")


def delta(a, b):
    diff = ImageChops.difference(a, b)
    rgb = diff.split()
    hist = ImageChops.lighter(ImageChops.lighter(rgb[0], rgb[1]), rgb[2]).histogram()
    return {
        "changed": sum(hist[1:]),
        "above8": sum(hist[9:]),
        "mae": round(statistics.mean(ImageStat.Stat(diff).mean), 6),
    }


def stats(frames, index, floor=0):
    times = [v[0] for v in frames if v[index] > floor]
    check(len(times) >= 2, "insufficient frames")
    gaps = sorted(b - a for a, b in zip(times, times[1:]))
    check(gaps[0] > 0, "timestamps must increase")
    return {
        "drawn": len(times),
        "ticks": len(frames),
        "fps": round(1000 / statistics.mean(gaps), 3),
        "p95": round(gaps[(len(gaps) * 95 - 1) // 100], 3),
        "max": round(gaps[-1], 3),
        "over20": sum(gap > 20 for gap in gaps),
    }


def compare(reference, candidate):
    a, b = map(read_run, (reference, candidate))
    for key in ("recordHash", "summary", "backend", "scene", "warm", "count", "viewport"):
        check(a[key] == b[key], f"mismatched {key}")
    for key in ("near", "steps", "pan", "hover", "multi"):
        check(bool(a.get(key)) == bool(b.get(key)), f"mismatched {key}")
    check(len(a["samples"]) >= len(b["samples"]) > 0, "need reference for each round")
    gpu = b["backend"] == "webgpu"
    rows = []
    for i, (baseline, sample) in enumerate(zip(a["samples"], b["samples"])):
        row = {"round": i, "gesture": sample.get("gesture", "orbit")}
        if "gesture" in baseline and "gesture" in sample:
            check(baseline["gesture"] == sample["gesture"], "mismatched gesture")
        for label, sample_data in (("before", baseline), ("after", sample)):
            idle = sample_data["idle"]["frames"]
            motion = sample_data["motion"]["frames"]
            check(len(motion) == b["count"] - 1, "short motion sequence")
            floor = 0 if gpu else max(f[2] for f in idle)
            if gpu:
                check(all(f[2] == 0 for f in idle), "unexpected 3D pass during idle")
                check(all(not f[2] or f[4] > 0 for f in motion), "missing queue submission")
            row[label] = {
                "idle": stats(idle, 1),
                "motion": stats(motion, 2, floor),
                "idle3D": sum(f[2] > 0 for f in idle) if gpu else None,
                "firstMotionMs": sample_data.get("firstMotionMs"),
                "pointerToMotionMs": sample_data.get("pointerToMotionMs"),
                "cpuRestoreMs": sample_data.get("cpuRestoredMs"),
                "queueDrainedMs": sample_data.get("queueDrainedMs"),
            }
        still = pixels(candidate, f"restored-{i}")
        moving = pixels(candidate, f"moving-{i}")
        row["restored"] = delta(pixels(reference, f"restored-{i}"), still)
        first = candidate / f"near-{i}.png"
        if first.exists():
            row["motionChange"] = delta(pixels(candidate, first.stem), moving)
            check(row["motionChange"]["above8"] > 100, "no visible camera movement")
        row["movingVsFull"] = delta(moving, still)
        row["restoredObjects"] = (sample.get("lastQuality") or {}).get("objects")
        row["restoredTriangles"] = (sample.get("lastQuality") or {}).get("triangles")
        rows.append(row)
    initial = delta(pixels(reference, "loaded"), pixels(candidate, "loaded"))
    good = [
        item["after"]["idle"]["fps"] >= 50
        and item["after"]["motion"]["fps"] >= 50
        and item["after"]["motion"]["drawn"] == item["after"]["motion"]["ticks"]
        and item["restored"]["changed"] == 0
        for item in rows
    ]
    return {
        "reference": reference.name,
        "candidate": candidate.name,
        "wasm": [a["wasm"], b["wasm"]],
        "recordHash": b["recordHash"],
        "backend": b["backend"],
        "initial": initial,
        "samples": rows,
        "medianMotion": {k: statistics.median(r[k]["motion"]["fps"] for r in rows) for k in ("before", "after")},
        "initialExact": initial["changed"] == 0,
        "allRestorationsExact": all(row["restored"]["changed"] == 0 for row in rows),
        "allRoundsAtLeast50AndExact": all(good) and initial["changed"] == 0,
        "allMotionP95Within20ms": all(item["after"]["motion"]["p95"] <= 20 for item in rows),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--strict", action="store_true", help="require 50 FPS, P95 within 20 ms and exact restored pixels")
    args = parser.parse_args()
    report = compare(args.reference, args.candidate)
    print(json.dumps(report, ensure_ascii=False, indent=2))
    if args.strict and not (report["allRoundsAtLeast50AndExact"] and report["allMotionP95Within20ms"]):
        raise SystemExit(1)
