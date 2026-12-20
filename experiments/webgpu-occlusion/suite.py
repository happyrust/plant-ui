"""Warm, rotate mode order, capture diagnostics separately, retain raw observations."""

import argparse
import hashlib
import json
import math
from pathlib import Path
import statistics as st
from urllib.parse import urlencode
from browser import run_browser, data_path

MODES = ("off", "depth", "on")
SCENES = ("single", "open", "dense", "wall", "panel")
OPAQUE = "main_opaque_pass_3d"


def check(result, options):
    if result.get("error") or result.get("errors"):
        raise RuntimeError(result.get("error") or result["errors"])
    for key in ("scene", "mode", "count", "warm"):
        if result[key] != options[key]:
            raise ValueError(f"wrong {key}")
    if result.get("profile", "plain") != options.get("profile", "plain"):
        raise ValueError("wrong camera profile")
    if (
        result["size"] != [960, 540]
        or not result["bevy"]["culling"]
        or result["bevy"]["backend"] != "BrowserWebGpu"
        or result["adapter"]["fallback"] is not False
        or "indirect-first-instance" not in result["adapter"]["features"]
    ):
        raise ValueError("invalid device, path or dimensions")
    if "audit" in options and result["audit"] != bool(options["audit"]):
        raise ValueError("wrong audit mode")
    if "gpu" in options and result["gpuTime"] != (
        bool(options["gpu"]) and not result["audit"]
    ):
        raise ValueError("wrong timestamp mode")
    if "side" in options:
        expected_side = 1 if options["scene"] == "single" else options["side"]
        expected_layers = (
            1 if options["scene"] in ("single", "open") else options["layers"]
        )
        extra = {"wall": 2, "panel": 1}.get(options["scene"], 0)
        if (result["side"], result["layers"], result["objects"]) != (
            expected_side,
            expected_layers,
            11 * expected_side**2 * expected_layers + extra,
        ):
            raise ValueError("wrong instance grid")
    if len(result["samples"]) != options["count"] or not all(
        math.isfinite(x) and x > 0 for x in result["samples"]
    ):
        raise ValueError("missing frame intervals")
    if result["gpuTime"] and (
        len(result["gpuSamples"]) != options["count"]
        or not all(math.isfinite(x) and x >= 0 for x in result["gpuSamples"])
        or sum(result["gpuSamples"]) <= 0
    ):
        raise ValueError("missing GPU timestamps")
    if result["audit"]:
        if len(result["captures"]) != 4:
            raise ValueError("missing view")
        for cap in result["captures"]:
            if not 0 < cap["instances"][OPAQUE] <= result["objects"]:
                raise ValueError("invalid instance count")
        on = result["mode"] == "on"
        for stage in ("early", "late"):
            name = f"mesh preprocessing ({stage} GPU occlusion culling)"
            if bool(result["pipelines"].get(name)) != on:
                raise ValueError(f"unexpected {name}")
        if (
            on
            and result["bevy"]["textures"] < 12
            and not result["pipelines"].get("depth_2mips_fallback")
        ):
            raise ValueError("missing depth fallback")


def compare(folder, scene):
    from PIL import Image, ImageChops, ImageStat

    out = {}
    base = folder / f"{scene}-off-audit"
    refs = json.loads((base / "result.json").read_text(encoding="utf-8"))
    for mode in MODES[1:]:
        path = folder / f"{scene}-{mode}-audit"
        rows = []
        target = json.loads((path / "result.json").read_text(encoding="utf-8"))
        for a, b in zip(refs["captures"], target["captures"], strict=True):
            if a["phase"] != b["phase"]:
                raise ValueError("view phase mismatch")
            x = Image.open(base / a["file"]).convert("RGB")
            y = Image.open(path / b["file"]).convert("RGB")
            if (
                x.size != (960, 540)
                or x.size != y.size
                or max(ImageStat.Stat(x).stddev) < 1
            ):
                raise ValueError("empty or wrong size render")
            diff = ImageChops.difference(x, y)
            high = ImageChops.lighter(
                ImageChops.lighter(*diff.split()[:2]), diff.split()[2]
            )
            hist = high.histogram()
            changed = sum(hist[9:])
            rows.append(
                {
                    "phase": a["phase"],
                    "mae": sum(ImageStat.Stat(diff).mean) / 3,
                    "pixels_gt8": changed,
                    "changed": sum(hist[1:]),
                    "instances_off": a["instances"][OPAQUE],
                    "instances": b["instances"][OPAQUE],
                    "triangles_off": a["triangles"][OPAQUE],
                    "triangles": b["triangles"][OPAQUE],
                }
            )
            if changed:
                diff.point(lambda v: min(255, v * 5)).save(
                    path / ("diff-" + str(b["phase"]) + ".png")
                )
        out[mode] = rows
    (folder / f"{scene}-comparison.json").write_text(
        json.dumps(out, indent=2), encoding="utf-8"
    )
    return out


def run_suite(
    site,
    folder,
    scenes,
    rounds,
    warm,
    count,
    mode_set=MODES,
    audit=True,
    clock=True,
    side=8,
    layers=12,
    profile="plain",
):
    if not 0 <= rounds <= 30 or not 20 <= warm <= 1200 or not 30 <= count <= 3600:
        raise ValueError("invalid rounds, warmup or sample count")
    if not 1 <= side <= 20 or not 1 <= layers <= 32 or len(set(scenes)) != len(scenes):
        raise ValueError("invalid grid or duplicate scenes")
    if not rounds and not audit:
        raise ValueError("no work requested")
    if folder.exists():
        raise ValueError(f"output must be new: {folder}")
    folder.mkdir(parents=True)
    provenance = {
        f.name: hashlib.sha256(f.read_bytes()).hexdigest()
        for f in site.iterdir()
        if f.is_file()
    }
    (folder / "site-hashes.json").write_text(
        json.dumps(provenance, indent=2), encoding="utf-8"
    )

    (folder / "request.json").write_text(
        json.dumps(
            dict(
                scenes=scenes,
                rounds=rounds,
                warm=warm,
                count=count,
                profile=profile,
                side=side,
                layers=layers,
                audit=audit,
                clock=clock,
            ),
            indent=2,
        ),
        encoding="utf-8",
    )

    def measure(scene, mode, label, diagnostic=False):
        name = f"{scene}-{mode}-{label}"
        options = dict(
            scene=scene,
            mode=mode,
            count=count,
            warm=warm,
            audit=int(diagnostic),
            gpu=int(clock),
            side=side,
            layers=layers,
            profile=profile,
        )
        result = run_browser(site, folder / name, urlencode(options), 150)
        check(result, options)
        print(
            name,
            "fps",
            round(result["fps"], 2),
            "frame",
            round(st.median(result["samples"]), 3),
            "gpu",
            round(st.median(result["gpuSamples"]), 3) if result["gpuSamples"] else "-",
            flush=True,
        )
        return result

    if audit:
        for scene in scenes:
            for mode in MODES:
                measure(scene, mode, "audit", True)
            comp = compare(folder, scene)
            print(
                scene,
                "changed pixels >8",
                [[x["pixels_gt8"] for x in v] for v in comp.values()],
                "instances",
                [x["instances"] for x in comp["on"]],
                flush=True,
            )
    if audit:
        for scene in scenes:
            checks = json.loads((folder / f"{scene}-comparison.json").read_bytes())
            if any(r["pixels_gt8"] for values in checks.values() for r in values):
                raise ValueError(
                    f"{scene}: visible pixel differences. Inspect saved images before timing"
                )
    for i in range(rounds):
        for scene in scenes[i % len(scenes) :] + scenes[: i % len(scenes)]:
            shift = i % len(mode_set)
            order = mode_set[shift:] + mode_set[:shift]
            if (i // len(mode_set)) % 2:
                order = order[::-1]
            for mode in order:
                measure(scene, mode, f"r{i + 1}")


if __name__ == "__main__":
    par = argparse.ArgumentParser()
    par.add_argument("site", type=Path)
    par.add_argument("out", type=Path)
    par.add_argument("--scenes", nargs="+", choices=SCENES, default=list(SCENES[:4]))
    par.add_argument("--profile", choices=["plain", "normal", "msaa"], default="plain")
    par.add_argument("--side", type=int, default=8)
    par.add_argument("--layers", type=int, default=12)
    par.add_argument("--rounds", type=int, default=6)
    par.add_argument("--warm", type=int, default=90)
    par.add_argument("--count", type=int, default=240)
    par.add_argument("--no-audit", action="store_true")
    par.add_argument("--no-timestamps", action="store_true")
    opt = par.parse_args()
    run_suite(
        data_path(opt.site),
        data_path(opt.out),
        opt.scenes,
        opt.rounds,
        opt.warm,
        opt.count,
        audit=not opt.no_audit,
        clock=not opt.no_timestamps,
        side=opt.side,
        layers=opt.layers,
        profile=opt.profile,
    )
