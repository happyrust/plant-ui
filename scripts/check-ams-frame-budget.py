"""Check real AMS browser traces against a released package and the frame budget."""
import argparse
import hashlib
import json
import math
from pathlib import Path
from statistics import median

from PIL import Image, ImageChops


def check(condition, message):
    if not condition:
        raise ValueError(message)


def frame_times(frames, draw_index, floor):
    check(len(frames) >= 3, "too few frame samples")
    check(all(row[draw_index] > floor for row in frames), "missing active frame")
    gaps = sorted(b[0] - a[0] for a, b in zip(frames, frames[1:]))
    check(all(math.isfinite(ms) and ms > 0 for ms in gaps), "invalid timestamps")
    return {
        "frames": len(frames),
        "fps": 1000 * len(gaps) / sum(gaps),
        "p95": gaps[math.ceil(len(gaps) * .95) - 1],
        "p99": gaps[math.ceil(len(gaps) * .99) - 1],
        "max": gaps[-1],
    }


def image(folder, name):
    with Image.open(folder / (name + ".png")) as source:
        check(source.size == (1440, 900), "wrong screenshot size")
        return source.convert("RGB").crop((310, 210, 1100, 730))


def audit(folder, pkg, expected):
    data = json.loads((folder / "result.json").read_bytes())
    check(data["ok"] and not data["errors"] and not data["hidden"] and data["stage"] == "done",
          "incomplete run")
    check(data["diag"] and data["loads"] and data["hide"], "need timing and hide/show checks")
    check(data["recordHash"] == expected["recordHash"], "snapshot mismatch")
    check(data["summary"] == expected["summary"] and data["summary"]["invalid"] == 0,
          "model counts mismatch or invalid geometry")
    check(data["viewport"] == [1440, 900], "wrong viewport")
    check(data["info"]["backend"] == data["backend"] in ("webgpu", "webgl2"), "backend mismatch")
    gpu = data["backend"] == "webgpu"
    if gpu:
        check(data["info"]["adapter"]["fallback"] is False, "software WebGPU")
    else:
        renderer = data["info"]["renderer"].lower()
        check(renderer and not any(k in renderer for k in ("llvmpipe", "software", "swiftshader")),
              "software WebGL2")
    binary = "rs-plant-webgpu_bg.wasm" if gpu else "rs-plant_bg.wasm"
    with (pkg / binary).open("rb") as f:
        check(hashlib.file_digest(f, "sha256").hexdigest() == data["wasm"], "wrong WASM")
    load = data["loads"][0]
    size = data["summary"]
    check(data["rows"] == size["rows"] == load["records"] and
          data["uniqueRequests"] == size["unique"] == load["completed_assets"] and
          load["instances_created"] == size["instances"] and size["instances"] > 0 and
          load["mesh_upload_backlog"] == 0, "missing geometry or uploads")
    check(len(data["samples"]) == data["repeats"] >= 5, "need five complete runs")
    samples = []
    for i, row in enumerate(data["samples"]):
        check(row["viewport"] == [1440, 900] and row["round"] == i, "wrong frame sequence")
        if data.get("pauseMs", 0) > 0:
            check(row["pauseEnd"] - row["pauseStart"] >= data["pauseMs"] - 1,
                  "pause was not exercised")
            check(not any(e["event"] in ("invalidate", "resume") and
                          row["pressed"] <= e["t"] < row["release"] for e in data["navigation"]),
                  "navigation cache was dropped during the gesture")
        idle = row["idle"]["frames"]
        motion = row["motion"]["frames"]
        check(len(motion) == data["count"] - 1 and len(motion) >= 165, "short motion")
        check(len(idle) >= 50, "short idle")
        if gpu:
            check(all(f[2] == 0 for f in idle), "unexpected idle 3D draw")
            check(all(f[4] > 0 for f in motion), "missing queue submission")
        # The UI also issues offscreen GL draws. Count only frames exceeding its idle maximum.
        floor = 0 if gpu else max(f[2] for f in idle)
        metrics = frame_times(motion, 2, floor)
        idle_fps = frame_times(idle, 1, 0)["fps"]
        restored = row["lastQuality"]
        check(restored and restored["event"] == "restored" and restored["level"] == 0 and
              restored["scale"] == 2 and restored["objects"] > 0 and restored["triangles"] > 0,
              "missing full quality recovery")
        if not any(data.get(k) for k in ("near", "pan", "steps", "multi")):
            check(restored["objects"] == size["instances"] and
                  restored["triangles"] == size["triangles"], "incomplete restored scene")
        check(abs(metrics["fps"] - row["motion"]["fps"]) < .001 and
              abs(metrics["p95"] - row["motion"]["p95"]) < .001, "summary differs from trace")
        check(data["images"][f"moving-{i}"]["changed"] > 100, "no visible camera change")
        before = folder / f"near-{i}.png"
        if before.exists():
            delta = ImageChops.difference(image(folder, before.stem), image(folder, f"moving-{i}"))
            check(delta.getbbox() is not None, "camera did not move")
        metrics.update(gesture=row["gesture"], idle_fps=idle_fps,
                       first_ms=row.get("firstMotionMs"), restore_ms=row.get("cpuRestoredMs"),
                       passed=metrics["fps"] >= 50 and metrics["p95"] <= 20.0001 and idle_fps >= 50)
        samples.append(metrics)
    full = image(folder, f"restored-{len(samples)-1}")
    check(data["redraw"]["changed"] == 0 and
          ImageChops.difference(full, image(folder, "reshown")).getbbox() is None,
          "restored pixels changed on full redraw")
    return dict(case=folder.name, backend=data["backend"], wasm=data["wasm"],
                snapshot=data["recordHash"], instances=size["instances"], samples=samples,
                median_fps=median(s["fps"] for s in samples), passed=all(s["passed"] for s in samples))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("results", type=Path, nargs="+")
    parser.add_argument("--pkg", type=Path, default=Path(__file__).resolve().parents[1] / "web/public/pkg")
    args = parser.parse_args()
    source = json.loads(args.manifest.read_bytes())
    check(source["synthetic"] is False and source["project"]["project"] == "AvevaMarineSample"
          and source["project"]["mdb"] == "/ALL" and str(source["project"]["namespace"]) == "1516",
          "requires a real AMS /ALL replay")
    marker = ".manifest.json"
    check(args.manifest.name.endswith(marker), "expected a .manifest.json file")
    records = args.manifest.with_name(args.manifest.name.removesuffix(marker) + ".json")
    with records.open("rb") as f:
        check(hashlib.file_digest(f, "sha256").hexdigest() == source["recordHash"],
              "source records have changed")
    check(len(set(p.resolve() for p in args.results)) == len(args.results), "duplicate results")
    reports = []
    for folder in args.results:
        try:
            reports.append(audit(folder, args.pkg, source))
        except (KeyError, TypeError, ValueError, OSError, IndexError) as error:
            raise SystemExit(f"{folder}: {error}") from error
    print(json.dumps(reports, indent=2, allow_nan=False))
    if not all(r["passed"] for r in reports):
        raise SystemExit("frame budget exceeded")


if __name__ == "__main__":
    main()
