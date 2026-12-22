"""Summarize matched runs. The experimental unit is a run, not a frame."""

import argparse
import json
import math
import statistics as st
from pathlib import Path

from browser import data_path
from suite import MODES, SCENES, check


def percentile(values, q):
    return sorted(values)[math.ceil(len(values) * q) - 1]


def summarize(data):
    result = dict(
        fps=1000 / st.mean(data["samples"]),
        frame_ms=st.median(data["samples"]),
        p95_ms=percentile(data["samples"], 0.95),
    )
    if data["gpuTime"]:
        result.update(
            gpu_ms=st.median(data["gpuSamples"]),
            gpu_mean_ms=st.mean(data["gpuSamples"]),
            gpu_p95_ms=percentile(data["gpuSamples"], 0.95),
        )
    return result


def deltas(rows, key):
    result = {}
    for ref in ("off", "depth"):
        pairs = [100 * (r["on"][key] / r[ref][key] - 1) for r in rows]
        result[ref] = {
            "median_pct": st.median(pairs),
            "min_pct": min(pairs),
            "max_pct": max(pairs),
            "runs_pct": pairs,
        }
    return result


def collect(folder):
    data = {}
    request = folder / "request.json"
    plan = json.loads(request.read_bytes()) if request.exists() else None
    device = None
    for scene in SCENES:
        rounds = {}
        settings = None
        for mode in MODES:
            for path in folder.glob(f"{scene}-{mode}-r*/result.json"):
                num = int(path.parent.name.rsplit("-r", 1)[1])
                obj = json.loads(path.read_text(encoding="utf-8"))
                check(
                    obj,
                    dict(
                        scene=scene,
                        mode=mode,
                        count=obj["count"],
                        warm=obj["warm"],
                        profile=obj.get("profile", "plain"),
                    ),
                )
                if plan:
                    check(
                        obj,
                        dict(
                            scene=scene,
                            mode=mode,
                            count=plan["count"],
                            warm=plan["warm"],
                            profile=plan["profile"],
                            audit=False,
                            gpu=plan["clock"],
                            side=plan["side"],
                            layers=plan["layers"],
                        ),
                    )
                adapter = obj["adapter"]
                hardware = [
                    obj["ua"],
                    adapter["vendor"],
                    adapter["architecture"],
                    sorted(adapter["features"]),
                    obj["bevy"],
                    obj["size"],
                ]
                if device is None:
                    device = hardware
                if device != hardware:
                    raise ValueError("Device or feature set changed")
                dims = {
                    k: obj[k]
                    for k in (
                        "side",
                        "layers",
                        "objects",
                        "triangles",
                        "count",
                        "warm",
                        "gpuTime",
                    )
                }
                dims["profile"] = obj.get("profile", "plain")
                if settings is None:
                    settings = dims
                if settings != dims or obj["audit"]:
                    raise ValueError(f"Mismatched workloads in {path}")
                rounds.setdefault(num, {})[mode] = summarize(obj)
        if not rounds:
            continue
        if sorted(rounds) != list(range(1, len(rounds) + 1)) or any(
            set(r) != set(MODES) for r in rounds.values()
        ):
            raise ValueError(f"Incomplete comparison for {scene}")
        rows = [rounds[i] for i in sorted(rounds)]
        stats = {
            m: {k: st.median(r[m][k] for r in rows) for k in rows[0][m]} for m in MODES
        }
        out = dict(
            settings=settings,
            rounds=rows,
            median=stats,
            deltas={k: deltas(rows, k) for k in rows[0]["on"]},
        )
        comparison = folder / f"{scene}-comparison.json"
        if comparison.is_file():
            captures = json.loads(comparison.read_text(encoding="utf-8"))
            out["audit"] = dict(
                captures=captures,
                changed=sum(r["changed"] for arr in captures.values() for r in arr),
                culled_pct=100
                * (
                    1
                    - sum(r["instances"] for r in captures["on"])
                    / sum(r["instances_off"] for r in captures["on"])
                ),
                triangles_removed_pct=100
                * (
                    1
                    - sum(r["triangles"] for r in captures["on"])
                    / sum(r["triangles_off"] for r in captures["on"])
                ),
            )
        data[scene] = out
    if plan and (
        set(data) != set(plan["scenes"])
        or any(len(item["rounds"]) != plan["rounds"] for item in data.values())
        or plan["audit"]
        and any("audit" not in item for item in data.values())
    ):
        raise ValueError("Incomplete planned matrix")
    if not data:
        raise ValueError("No measured runs")
    return dict(device=device, scenes=data)


def write(folder):
    all_data = collect(folder)
    out = folder / "summary.json"
    out.write_text(json.dumps(all_data, indent=2, ensure_ascii=False), encoding="utf-8")
    for name, v in all_data["scenes"].items():
        print(name, v["settings"], "rounds", len(v["rounds"]))
        for metric in ("fps", "p95_ms", "gpu_ms", "gpu_mean_ms"):
            if metric not in v["deltas"]:
                continue
            vals = [round(v["median"][m][metric], 3) for m in MODES]
            changes = [
                tuple(
                    round(v["deltas"][metric][m][k], 2)
                    for k in ("median_pct", "min_pct", "max_pct")
                )
                for m in MODES[:2]
            ]
            print(metric, vals, "paired % median / min / max", changes)
        if "audit" in v:
            print(
                "audit",
                {k: round(n, 3) for k, n in v["audit"].items() if k != "captures"},
            )
    return all_data


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("folder", type=Path)
    write(data_path(parser.parse_args().folder))
