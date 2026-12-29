"""Run a frozen full Plant UI snapshot through a freshly built WASM package."""

import argparse
import hashlib
import json
import math
import re
import shutil
import sys
from pathlib import Path
from urllib.parse import unquote, urlencode, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from browser import run_browser, data_path
from lod_policy import MissingEvidence, inventory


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
    if not re.fullmatch(r"[a-z0-9_-]+", scene):
        raise ValueError("invalid snapshot name")
    path = site / (scene + ".json")
    info = json.loads((site / (scene + ".manifest.json")).read_bytes())
    if not info["meshHash"] or digest(path) != info["recordHash"]:
        raise ValueError("empty or changed records")
    for key, expected in info["meshHash"].items():
        if Path(key).name != key or digest(site / "assets/meshes" / key) != expected:
            raise ValueError("missing or changed mesh " + key)
    return info


def check_mesh_requests(folder, info, count):
    """Require each L0 from the frozen manifest. LOD1 can use local generation."""
    required = set(info["meshHash"])
    received = set()
    requests = optional = 0
    for line in (folder / "http.log").read_text(encoding="utf-8").splitlines():
        match = re.match(r'^"GET (\S+) HTTP/[\d.]+" (\d+)', line)
        if not match:
            continue
        target, status = match.groups()
        url = urlsplit(target)
        path = unquote(url.path)
        if not path.endswith(".mesh"):
            if status != "200":
                raise ValueError(f"unexpected response {status} for {path}")
            continue
        requests += 1
        key = Path(path).name
        if key not in required:
            raise ValueError(f"unknown mesh {key}")
        if path == f"/assets/meshes/{key}" and status == "200":
            received.add(key)
        elif (
            path == f"/api/v1/meshes/{key}" and url.query == "lod=1" and status == "404"
        ):
            optional += 1
        else:
            raise ValueError(f"unexpected mesh response {status} for {path}")
    if requests != count or received != required:
        raise ValueError("mesh request count or source manifest mismatch")
    return optional


def checked(d, opts, info, *, stock=False):
    if opts.get("look", "e3d") != "e3d":
        raise ValueError("Only E3D captures are supported")
    if d.get("error") or d.get("errors"):
        raise RuntimeError(d.get("error") or d["errors"])
    if (
        d.get("expected") != info["summary"]["instances"]
        or d["expected"] <= 0
        or d.get("meshRequests", 0) <= 0
        or not math.isfinite(d["loadingMs"])
        or d["loadingMs"] <= 0
        or len(d["size"]) != 2
        or any(type(n) is not int or n <= 0 for n in d["size"])
    ):
        raise ValueError("empty or incomplete workload")
    if len(d["frames"]) != opts["count"] or not all(
        math.isfinite(n) and n > 0 for n in d["frames"]
    ):
        raise ValueError("bad frame count")
    visible = d.get("visible", [])
    if len(visible) != opts["count"] or any(
        type(n) is not int or n < 0 for n in visible
    ):
        raise ValueError("missing replay visibility samples")
    # The frozen whole-scene orbit starts with the full view. Do not confuse
    # an active pass or successfully loaded source meshes with a rendered model.
    if not any(visible) or (
        not any(opts.get(k) for k in ("scene_cull", "scene_batch", "interact"))
        and max(visible) < d["expected"]
    ):
        raise ValueError("camera did not cover the frozen scene")
    gpu = opts["backend"] == "webgpu"
    if gpu:
        if (
            d["adapter"].get("fallback") is not False
            or d["active"] != opts["count"]
            or d["idle"]
            or not d["resumed"]
        ):
            raise ValueError("WebGPU adapter or render gate mismatch")
        if (
            opts["gpu"]
            and not opts["audit"]
            and (
                len(d["gpu"]) != opts["count"]
                or any(n is None or not math.isfinite(n) or n < 0 for n in d["gpu"])
                or sum(d["gpu"]) <= 0
            )
        ):
            raise ValueError("invalid GPU timestamp samples")

    mode = opts.get("gpu_occlusion", "off")
    forbidden = (
        not gpu
        or stock
        or opts.get("force_direct")
        or mode == "off"
        or (mode == "auto" and not opts["gpu"])
    )
    states = [x[1] for x in d.get("history", [])]
    sampled = [x.get("status") or "" for x in d.get("lodSnapshots", [])]
    final = d.get("auto") or ""
    if forbidden and any("enabled=true" in s for s in [final, *states, *sampled]):
        raise ValueError("unexpected occlusion activation")
    if not gpu:
        adapter = d.get("adapter", {})
        if not adapter.get("unmasked") or adapter.get("fallback") is not False:
            raise ValueError("WebGL renderer unknown or software")
    enabled = d.get("enabledFrames", 0)
    if type(enabled) is not int or not 0 <= enabled <= opts["count"]:
        raise ValueError("invalid active frame count")
    if forbidden and enabled:
        raise ValueError("occlusion ran on a fallback path")
    if not forbidden and mode == "on" and enabled != opts["count"]:
        raise ValueError("forced occlusion inactive during timed frames")
    if mode != "off" or opts["audit"]:
        stages = d.get("stateFrames", {})
        if (
            not stages
            or any(type(n) is not int or n < 0 for n in stages.values())
            or sum(stages.values()) != opts["count"]
        ):
            raise ValueError("incomplete occlusion state coverage")
    if mode == "auto" and enabled != sum(
        d["stateFrames"].get(k, 0) for k in ("Trial", "Enabled")
    ):
        raise ValueError("automatic trial accounting mismatch")
    if (
        gpu
        and mode != "off"
        and not stock
        and not opts.get("force_direct")
        and "caps=0" in final
    ):
        raise ValueError("unexpected unsupported WebGPU device")
    if mode != "off" and not final:
        raise ValueError("missing occlusion state")
    if stock and mode != "off" and "caps=0" not in final:
        raise ValueError("expected stock WebGPU without culling support")
    if not opts["audit"]:
        if d.get("captures") or d.get("draws") or (not opts["gpu"] and d.get("gpu")):
            raise ValueError("diagnostic work in a timing run")
        return
    if not re.search(r"\benabled=(?:true|false)\b", final):
        raise ValueError("missing audit activation status")
    if not forbidden and mode == "on" and "enabled=true" not in final:
        raise ValueError("forced occlusion did not stay active")

    phases = sorted(i * opts["count"] // 4 for i in range(4))
    inventory(d, phases)
    if (
        sorted(c["phase"] for c in d["captures"]) != phases
        or len({c["file"] for c in d["captures"]}) != 4
        or any(Path(c["file"]).name != c["file"] for c in d["captures"])
    ):
        raise MissingEvidence("invalid capture phases or files")
    if gpu:
        if sorted(x["phase"] for x in d["draws"]) != phases or any(
            x["instances"] <= 0 or x["triangles"] <= 0 for x in d["draws"]
        ):
            raise MissingEvidence("missing opaque draw")
        if any(x.get("invalidIndexedDraws", 0) for x in d["draws"]):
            raise ValueError("nonempty indirect draw has no indices")
        snapshots = d.get("lodSnapshots", [])
        if sorted(x["phase"] for x in snapshots) != phases:
            raise ValueError("missing per-phase status")
        submitted = d.get("phasePipelines", {})
        for snapshot in snapshots:
            state = snapshot.get("status") or ""
            actual = submitted.get(str(snapshot["phase"]))
            if not actual or not re.search(r"\benabled=(?:true|false)\b", state):
                raise ValueError("missing per-phase dispatch evidence")
            active = "enabled=true" in state
            if (mode == "on" and not forbidden and not active) or (
                active and forbidden
            ):
                raise ValueError("unexpected per-phase occlusion state")
            labels = [
                "mesh preprocessing (early GPU occlusion culling)",
                "mesh preprocessing (late GPU occlusion culling)",
            ]
            if d["adapter"]["storage"] < 12:
                labels.append("depth_2mips_fallback")
            for label in labels:
                n = actual.get(label, 0)
                if type(n) is not int or n < 0 or (n > 0) != active:
                    raise ValueError(
                        f"dispatch disagrees with phase {snapshot['phase']}: {label}"
                    )
    elif {
        x["phase"]
        for x in d["draws"]
        if x["instances"] > 0 and x.get("vertices", 0) > 0 and x.get("offscreen")
        and x.get("model") is True and x.get("pass") == "main"
    } != set(phases):
        raise MissingEvidence("missing WebGL model draws")

    pipelines = d["pipelines"]
    early, late = (
        pipelines.get(f"mesh preprocessing ({stage} GPU occlusion culling)", 0)
        for stage in ("early", "late")
    )
    fallback = pipelines.get("depth_2mips_fallback", 0)
    if any(type(n) is not int or n < 0 for n in (early, late, fallback)):
        raise ValueError("invalid dispatch count")
    if forbidden:
        if early or late or fallback or "enabled=false" not in final:
            raise ValueError("missing or invalid occlusion fallback")
        return
    # Pipelines are collected only at the four capture phases. The final state
    # may have cooled down after a successful trial, or a trial ran between shots.
    if (
        mode == "on"
        or early
        or late
        or fallback
        or any("enabled=true" in s for s in sampled)
    ):
        if early <= 0 or late <= 0:
            raise ValueError("incomplete early/late occlusion dispatch")
        if d["adapter"]["storage"] < 12 and fallback <= 0:
            raise ValueError("missing Hi-Z fallback")


def measure(site, build, folder, options, timeout=185, *, stock=False):
    if options.get("look", "e3d") != "e3d":
        raise ValueError("Only E3D captures are supported")
    site = data_path(site)
    info = verify_snapshot(site, options["scene"])
    binary = deploy(build, site, options["backend"])
    folder = data_path(folder)
    if folder.exists():
        raise FileExistsError(folder)
    # The legacy visibility counter expects one entry per source mesh.
    options = dict(options, scene_dtx=0)
    d = run_browser(site, folder, urlencode(options), timeout)
    (folder / "request.json").write_text(
        json.dumps(
            dict(
                options=options,
                stock=stock,
                wasm=binary,
                recordHash=info["recordHash"],
                harness=digest(site / "app.js"),
                page=digest(site / "index.html"),
            ),
            indent=2,
        ),
        encoding="utf-8",
    )
    checked(d, options, info, stock=stock)
    check_mesh_requests(folder, info, d["meshRequests"])
    n = options["count"]
    if options.get("cpu_profile"):
        from cpu_report import summarize

        report = summarize(d, options["warm"], n)
        (folder / "cpu-summary.json").write_text(
            json.dumps(report, indent=2), encoding="utf-8"
        )
    return d


if __name__ == "__main__":
    par = argparse.ArgumentParser()
    for field in ("site", "build", "out"):
        par.add_argument(field, type=Path)
    par.add_argument("--backend", choices=["webgpu", "webgl2"], default="webgpu")
    par.add_argument("--scene", required=True)
    par.add_argument("--look", choices=["e3d"], default="e3d")
    par.add_argument("--warm", type=int, default=480)
    par.add_argument("--count", type=int, default=240)
    par.add_argument("--audit", type=int, choices=[0, 1], default=1)
    par.add_argument("--gpu", type=int, choices=[0, 1], default=1)
    par.add_argument("--mesh_opt", choices=["off", "dedup"], default="off")
    par.add_argument("--batch_opt", type=int, choices=[0, 1], default=0)
    par.add_argument("--batch_stats", type=int, choices=[0, 1], default=0)
    par.add_argument("--lod", choices=["off", "auto", "adaptive", "0", "1", "2"], default="off")
    par.add_argument("--gpu_occlusion", choices=["off", "on", "auto"], default="off")
    for switch in ("interact", "scene_batch", "scene_cull", "mesh_lod"):
        par.add_argument("--" + switch, type=int, choices=[0, 1], default=0)
    for switch in ("scene_scheduling", "scene_blocks"):
        par.add_argument("--" + switch, type=int, choices=[0, 1], default=1)
    par.add_argument("--cpu_profile", type=int, choices=[0, 1], default=0)
    par.add_argument("--queue_probe", type=int, choices=[0, 1], default=0)
    par.add_argument(
        "--stock", action="store_true", help="verify an unpatched WebGPU fallback"
    )
    par.add_argument("--force_direct", type=int, choices=[0, 1], default=0)
    args = vars(par.parse_args())
    stock = args.pop("stock")
    if stock and args["backend"] != "webgpu":
        par.error("--stock requires WebGPU")
    if args["queue_probe"] and not args["cpu_profile"]:
        par.error("--queue_probe requires --cpu_profile 1")
    if args["cpu_profile"]:
        if args["backend"] != "webgpu":
            par.error("CPU profiling requires the WebGPU replay")
        args.update(audit=0, gpu=0)
    if args["audit"]:
        args["batch_stats"] = 1
    print(
        measure(
            args.pop("site"), args.pop("build"), args.pop("out"), args, stock=stock
        )["fps"]
    )
