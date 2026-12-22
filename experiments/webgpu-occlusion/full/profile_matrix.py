"""Run CPU-only, uninstrumented and GPU-only WebGPU comparisons serially."""

import argparse
import csv
import json
import math
import statistics
from pathlib import Path

from cpu_report import summarize
from run import data_path, measure, verify_snapshot, digest

VARIANTS = {
    "A": ("off", 0),
    "B": ("dedup", 0),
    "C": ("dedup", 1),
    "repeat": ("off", 0),
}


def plan(scene, look, kind, rounds, control=False):
    variants = list(VARIANTS) if control else list(VARIANTS)[:3]
    for i in range(rounds):
        shift = i % len(variants)
        order = variants[shift:] + variants[:shift]
        if (i // len(variants)) % 2:
            order.reverse()
        for mode in order:
            yield scene, look, kind, i + 1, mode


def run_one(site, build, output, entry, warm=90, count=240):
    scene, look, kind, round_number, variant = entry
    name = f"{scene}-{look}-{kind}-{round_number}-{variant}"
    mesh, material = VARIANTS[variant]
    options = dict(
        scene=scene,
        backend="webgpu",
        look=look,
        warm=warm,
        count=count,
        audit=int(kind == "audit"),
        gpu=int(kind == "gpu"),
        cpu_profile=int(kind == "cpu"),
        mesh_opt=mesh,
        batch_opt=material,
        batch_stats=int(kind == "audit"),
        gpu_occlusion="off",
        mesh_lod=0,
        scene_batch=0,
        scene_cull=0,
        scene_scheduling=1,
        scene_blocks=1,
        interact=0,
    )
    folder = output / name
    data = measure(site, build, folder, options)
    request = json.loads((folder / "request.json").read_bytes())
    if request["wasm"] != digest(build / "pkg" / "rs-plant-webgpu_bg.wasm"):
        raise ValueError("WebGPU binary changed")
    if (
        data["adapter"]["fallback"] is not False
        or data["active"] != count
        or data["idle"]
        or not data["resumed"]
    ):
        raise ValueError("Unexpected GPU path or viewport activity")
    if len(data["frames"]) != count or not all(
        math.isfinite(v) and v > 0 for v in data["frames"]
    ):
        raise ValueError("Invalid frame timings")
    if kind != "gpu" and data["gpu"]:
        raise ValueError("Unexpected timestamps")
    if kind != "cpu" and "cpu" in data:
        raise ValueError("CPU instrumentation leaked into a control")
    row = dict(
        name=name,
        scene=scene,
        look=look,
        kind=kind,
        round=round_number,
        mode=variant,
        load=data["loadingMs"],
        frames=count,
        fps=1000 / statistics.mean(data["frames"]),
        p95=sorted(data["frames"])[math.ceil(count * 0.95) - 1],
        wasm=data.get("wasmPeakBytes"),
        gpu=statistics.median(data["gpu"]) if data["gpu"] else None,
        size=data["size"],
        vendor=data["adapter"]["vendor"],
        arch=data["adapter"]["arch"],
        binary=request["wasm"],
        records=request["recordHash"],
    )
    if kind == "cpu":
        costs = summarize(data, warm, count)
        for key, value in costs["timing"].items():
            row[key] = value["mean"]
        row.update(
            assets=costs["assets"],
            longTasks=costs["longTasks"],
            prep=costs["assetTimes"].get("assetRead-assetPrepared", {}).get("total"),
            convert=costs["assetTimes"].get("assetPrepared-assetDone", {}).get("total"),
        )
    (folder / "metrics.json").write_text(json.dumps(row, indent=2), encoding="utf-8")
    return row


def compare(rows, rounds):
    if not rows:
        raise ValueError("Empty input")
    keys = (
        "scene",
        "look",
        "kind",
        "size",
        "binary",
        "records",
        "vendor",
        "arch",
        "frames",
    )
    if any(any(row[k] != rows[0][k] for k in keys) for row in rows):
        raise ValueError("Mismatched workload, binary or device")
    series = {}
    for row in rows:
        mode = row["mode"]
        if mode not in VARIANTS or row["round"] in series.setdefault(mode, {}):
            raise ValueError("Unknown mode or duplicate sample")
        series[mode][row["round"]] = row
    if not {"A", "B", "C"} <= set(series) or any(
        set(v) != set(range(1, rounds + 1)) for v in series.values()
    ):
        raise ValueError("Incomplete paired rounds")
    metrics = [
        k
        for k in rows[0]
        if k not in keys and k != "round" and isinstance(rows[0][k], (int, float))
    ]
    if any(
        not isinstance(row.get(k), (float, int))
        or not math.isfinite(row[k])
        or row[k] < 0
        for row in rows
        for k in metrics
    ):
        raise ValueError("Invalid metric")
    medians = {
        mode: {
            k: statistics.median(row[k] for row in entries.values()) for k in metrics
        }
        for mode, entries in series.items()
    }
    paired = {}
    for a, b in [("A", "B"), ("A", "C"), ("B", "C"), ("A", "repeat")]:
        if b not in series:
            continue
        results = {}
        for k in metrics:
            pairs = [(series[a][i][k], series[b][i][k]) for i in range(1, rounds + 1)]
            if not all(x > 0 for x, y in pairs):
                continue
            values = [100 * (y / x - 1) for x, y in pairs]
            results[k] = dict(
                median=statistics.median(values),
                low=min(values),
                high=max(values),
                improved=sum((x > 0 if k == "fps" else x < 0) for x in values),
            )
        paired[a + "-" + b] = results
    return dict(medians=medians, paired=paired, rounds=rounds)


def write_table(rows, output):
    fields = sorted(set(k for row in rows for k in row))
    with (output / "runs.csv").open("w", newline="", encoding="utf-8-sig") as stream:
        writer = csv.DictWriter(stream, fieldnames=fields)
        writer.writeheader()
        writer.writerows(rows)


def main():
    p = argparse.ArgumentParser()
    for arg in ("site", "build", "out"):
        p.add_argument(arg, type=Path)
    p.add_argument("--scene", default="dense")
    p.add_argument("--look", default="e3d", choices=["e3d", "pbr"])
    p.add_argument("--kind", default="cpu", choices=["cpu", "clean", "gpu"])
    p.add_argument("--rounds", type=int, default=6)
    p.add_argument("--control", action="store_true")
    args = p.parse_args()
    if (
        args.rounds < 1
        or not args.scene
        or not all(ch.isascii() and (ch.isalnum() or ch in "_-") for ch in args.scene)
    ):
        p.error("Invalid scene or rounds")
    site, build, output = map(data_path, (args.site, args.build, args.out))
    verify_snapshot(site, args.scene)
    output.mkdir(parents=True, exist_ok=False)
    rows = []
    for entry in plan(args.scene, args.look, args.kind, args.rounds, args.control):
        row = run_one(site, build, output, entry)
        rows.append(row)
        print(row["name"], round(row["fps"], 1), flush=True)
    result = compare(rows, args.rounds)
    write_table(rows, output)
    (output / "summary.json").write_text(json.dumps(result, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
