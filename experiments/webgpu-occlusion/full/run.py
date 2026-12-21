"""Run a frozen full Plant UI snapshot through a freshly built WASM package."""

import argparse
import hashlib
import json
import shutil
import sys
from pathlib import Path
from urllib.parse import urlencode

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from browser import run_browser, data_path


def digest(f):
    with f.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def deploy(build, site, api):
    build, site = data_path(build), data_path(site)
    package = build / "pkg"
    target = site / "pkg"
    target.mkdir(exist_ok=True)
    for name in ("app.js", "index.html", "cpu_probe.js"):
        shutil.copyfile(Path(__file__).with_name(name), site / name)
    if (package / "snippets").is_dir():
        shutil.copytree(package / "snippets", target / "snippets", dirs_exist_ok=True)
    for suffix in (".js", "_bg.wasm"):
        name = "rs-plant-" + api + suffix
        shutil.copyfile(package / name, target / name)
    return digest(target / name)


def verify_snapshot(site, scene):
    path = site / (scene + ".json")
    info = json.loads((site / (scene + ".manifest.json")).read_bytes())
    if not info["meshHash"] or digest(path) != info["recordHash"]:
        raise ValueError("empty or changed records")
    for key, expected in info["meshHash"].items():
        if Path(key).name != key or digest(site / "assets/meshes" / key) != expected:
            raise ValueError("missing or changed mesh " + key)
    return info


def measure(site, build, folder, options, timeout=185):
    site = data_path(site)
    info = verify_snapshot(site, options["scene"])
    binary = deploy(build, site, options["backend"])
    folder = data_path(folder)
    if folder.exists():
        raise FileExistsError(folder)
    d = run_browser(site, folder, urlencode(options), timeout)
    (folder / "request.json").write_text(
        json.dumps(
            dict(options=options, wasm=binary, recordHash=info["recordHash"]), indent=2
        ),
        encoding="utf-8",
    )
    if d.get("error") or d.get("errors"):
        raise ValueError(d.get("error") or d["errors"])
    if (
        not d.get("expected")
        or d["expected"] != info["summary"]["instances"]
        or not d["meshRequests"]
    ):
        raise ValueError("empty or partial scene")
    n = options["count"]
    if len(d["frames"]) != n or not all(x > 0 for x in d["frames"]):
        raise ValueError("incomplete frame sample")
    if options["backend"] == "webgpu":
        if (
            d["adapter"]["fallback"] is not False
            or d["active"] != n
            or d["idle"]
            or not d["resumed"]
        ):
            raise ValueError("adapter, active draw, idle or resume check failed")
        if (
            not options["audit"]
            and options["gpu"]
            and (
                len(d["gpu"]) != n
                or not all(x is not None and x >= 0 for x in d["gpu"])
                or sum(d["gpu"]) <= 0
            )
        ):
            raise ValueError("missing GPU timestamps")
    if options.get("cpu_profile"):
        from cpu_report import summarize
        report = summarize(d, options["warm"], n)
        (folder / "cpu-summary.json").write_text(
            json.dumps(report, indent=2), encoding="utf-8"
        )
    if options["audit"] and len(d["captures"]) != 4:
        raise ValueError("missing diagnostic images")
    return d


if __name__ == "__main__":
    par = argparse.ArgumentParser()
    for field in ("site", "build", "out"):
        par.add_argument(field, type=Path)
    par.add_argument("--backend", choices=["webgpu", "webgl2"], default="webgpu")
    par.add_argument("--scene", required=True)
    par.add_argument("--look", choices=["e3d", "pbr"], default="e3d")
    par.add_argument("--warm", type=int, default=90)
    par.add_argument("--count", type=int, default=240)
    par.add_argument("--audit", type=int, choices=[0, 1], default=1)
    par.add_argument("--gpu", type=int, choices=[0, 1], default=1)
    par.add_argument("--mesh_opt", choices=["off", "dedup"], default="off")
    par.add_argument("--batch_opt", type=int, choices=[0, 1], default=0)
    par.add_argument("--batch_stats", type=int, choices=[0, 1], default=1)
    par.add_argument("--lod", choices=["off", "auto", "0", "1", "2"], default="off")
    par.add_argument("--gpu_occlusion", choices=["off", "on", "auto"], default="off")
    for switch in ("interact", "scene_batch", "scene_cull", "mesh_lod"):
        par.add_argument("--" + switch, type=int, choices=[0, 1], default=0)
    for switch in ("scene_scheduling", "scene_blocks"):
        par.add_argument("--" + switch, type=int, choices=[0, 1], default=1)
    par.add_argument("--cpu_profile", type=int, choices=[0, 1], default=0)
    par.add_argument("--queue_probe", type=int, choices=[0,1], default=0)
    args = vars(par.parse_args())
    if args["queue_probe"] and not args["cpu_profile"]:
        par.error("--queue_probe requires --cpu_profile 1")
    if args["cpu_profile"]:
        if args["backend"] != "webgpu":
            par.error("CPU profiling requires the WebGPU replay")
        args.update(audit=0, gpu=0)
    print(measure(args.pop("site"), args.pop("build"), args.pop("out"), args)["fps"])
