"""Fixed-input, same-session A/B runs for Plant UI. No service writes or remote calls."""

import argparse
import csv
import json
import math
import re
from pathlib import Path
import shutil
import statistics as st
import sys
from urllib.parse import urlencode

from run import (
    check_mesh_requests,
    checked,
    data_path,
    deploy,
    digest,
    run_browser,
    verify_snapshot,
)
from PIL import Image, ImageChops, ImageStat
from lod_policy import (
    MissingEvidence, adaptive_reference, check_reduction, geometry, validate_case,
)

OPTIONS = {
    "A": {},
    "B": {"mesh_opt": "dedup"},
    "C": {"mesh_opt": "dedup", "batch_opt": 1},
    "D": {"mesh_opt": "dedup", "batch_opt": 1, "lod": "auto"},
    "S": {"mesh_opt": "dedup", "batch_opt": 1, "lod": "adaptive"},
    "E": {"mesh_opt": "dedup", "batch_opt": 1, "lod": "auto", "gpu_occlusion": "on"},
    "F": {"mesh_opt": "dedup", "batch_opt": 1, "lod": "auto", "gpu_occlusion": "auto"},
    "I": {"batch_opt": 1},
    "L": {"lod": "auto"},
    "G": {"gpu_occlusion": "on"},
    "T": {"gpu_occlusion": "auto"},
    "O": {"lod": "0"},
    "P": {"lod": "1"},
    "Q": {"lod": "2"},
    "H": {"mesh_opt": "dedup", "batch_opt": 1, "gpu_occlusion": "on"},
    "J": {"mesh_opt": "dedup", "batch_opt": 1, "gpu_occlusion": "auto"},
}
REFERENCE = {
    "B": "A",
    "C": "A",
    "I": "A",
    "O": "A",
    "E": "D",
    "F": "D",
    "G": "A",
    "T": "A",
    "H": "C",
    "J": "C",
    "L": "A",
    "D": "C",
    "S": "D",
    "P": "A",
    "Q": "A",
}
LOSSLESS = set("BCIOEFGTHJ")


def check_levels(control, case):
    """A lossless comparison must render the same per-phase mesh levels."""

    def levels(data):
        return {r["phase"]: r.get("levels") for r in data.get("lodSnapshots", [])}

    a, b = levels(control), levels(case)
    if not a or a != b or any(not value or len(value) != 4 for value in a.values()):
        raise ValueError("different LOD geometry at the same phase")


def pixels(base, case):
    def frames(folder):
        d = json.loads((folder / "result.json").read_bytes())
        return {c["phase"]: folder / c["file"] for c in d["captures"]}

    a, b = frames(base), frames(case)
    if set(a) != set(b) or len(a) != 4:
        raise ValueError("capture phase mismatch")
    result = []
    for phase in sorted(a):
        x, y = [Image.open(p).convert("RGB") for p in (a[phase], b[phase])]
        if x.size != y.size or min(max(ImageStat.Stat(i).stddev) for i in (x, y)) < 1:
            raise ValueError("empty or mismatched view")
        diff = ImageChops.difference(x, y)
        r, g, blue = diff.split()
        hist = ImageChops.lighter(ImageChops.lighter(r, g), blue).histogram()
        result.append(
            dict(
                phase=phase,
                changed=sum(hist[1:]),
                above1=sum(hist[2:]),
                above8=sum(hist[9:]),
                maxChannel=max(i for i, n in enumerate(hist) if n),
                mae=sum(ImageStat.Stat(diff).mean) / 3,
                box=diff.getbbox(),
            )
        )
        if sum(hist[1:]):
            diff.point(lambda v: min(v * 6, 255)).save(case / f"diff-{phase}.png")
    return result


def audit_order(variants):
    selected = set(variants)
    if "S" in selected:
        selected.update(("C", "D"))
    elif "D" in selected:
        selected.add("C")
    selected.update(REFERENCE[v] for v in variants if v in LOSSLESS)
    ordered = []

    def add(v):
        if v not in ordered:
            ref = REFERENCE.get(v)
            if ref in selected:
                add(ref)
            ordered.append(v)

    for v in variants:
        add(v)
    return ordered


def write_json(path, value):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(value, indent=2, allow_nan=False), encoding="utf-8")
    tmp.replace(path)


def evidence(folder, opts, request_hash, d):
    files = [folder / "result.json", folder / "http.log"]
    for capture in d["captures"]:
        f = folder / capture["file"]
        if f.resolve().parent != folder or not f.is_file():
            raise ValueError("missing or nonlocal capture")
        files.append(f)
    return dict(
        request=request_hash,
        case=folder.name,
        options=opts,
        hashes={p.name: digest(p) for p in files},
    )


def release_browser(folder):
    # Each output receives a fresh browser profile. Allow delayed Windows locks.
    folder = data_path(folder)
    if not (folder / "result.json").is_file():
        return
    for name in (
        "profile",
        "cache",
        "media",
        "shaders",
        "cuda",
        "local",
        "roaming",
        "user",
        "dumps",
    ):
        p = folder / name
        if (
            not p.is_dir()
            or p.resolve() != p
            or any(x.is_symlink() or x.is_junction() for x in p.rglob("*"))
        ):
            continue
        try:
            shutil.rmtree(p)
        except OSError:
            pass


def run_matrix(
    site,
    build,
    out,
    scenes,
    variants,
    looks,
    backend,
    rounds=6,
    warm=480,
    count=240,
    clock=True,
    audit=True,
    timeout=900,
    repeat_baseline=False,
    stock=False,
):
    site, build, out = map(data_path, (site, build, out))
    if (
        not (1 <= len(variants) <= len(OPTIONS))
        or len(set(variants)) != len(variants)
        or any(v not in OPTIONS for v in variants)
    ):
        raise ValueError("invalid variant list")
    if (
        not scenes
        or len(set(scenes)) != len(scenes)
        or any(not re.fullmatch(r"[a-z0-9_-]+", s) for s in scenes)
    ):
        raise ValueError("invalid snapshot")
    if not looks or len(set(looks)) != len(looks) or not set(looks) <= {"e3d", "pbr"}:
        raise ValueError("invalid looks")
    if backend not in ("webgpu", "webgl2") or stock and backend != "webgpu":
        raise ValueError("invalid backend")
    if (repeat_baseline or stock) and not audit:
        raise ValueError("baseline repeats and stock checks require audit")
    if not (
        all(type(n) is int for n in (rounds, warm, count, timeout))
        and 0 <= rounds <= 30
        and 20 <= warm <= 1200
        and 32 <= count <= 3600
        and timeout > 0
    ):
        raise ValueError("bad sample settings")
    if not audit and not rounds:
        raise ValueError("empty run")
    out.mkdir(exist_ok=True, parents=True)
    infos = {s: verify_snapshot(site, s) for s in scenes}
    binary = deploy(build, site, backend)
    bindings = build / "pkg"
    manifest = {
        "wasm": binary,
        "scenes": {s: digest(site / (s + ".manifest.json")) for s in scenes},
        "variants": "".join(variants),
        "looks": list(looks),
        "scene_order": list(scenes),
        "repeat_baseline": repeat_baseline,
        "stock": stock,
        "timeout": timeout,
        "options": {v: OPTIONS[v] for v in audit_order(variants)},
        "bindings": digest(bindings / f"rs-plant-{backend}.js"),
        "snippets": {
            p.relative_to(bindings).as_posix(): digest(p)
            for p in sorted((bindings / "snippets").rglob("*.js"))
        },
        "index": digest(site / "index.html"),
        "runner": digest(Path(__file__).resolve().parents[1] / "browser.py"),
        "validation": digest(Path(__file__).with_name("run.py")),
        "backend": backend,
        "rounds": rounds,
        "warm": warm,
        "count": count,
        "clock": clock,
        "audit": audit,
        "harness": digest(site / "app.js"),
        "lod_policy": digest(Path(__file__).with_name("lod_policy.py")),
    }
    f = out / "request.json"
    if f.exists() and json.loads(f.read_bytes()) != manifest:
        raise ValueError("output already contains a different workload")
    if not f.exists() and (
        any(out.glob("*/result.json")) or (out / "summary.json").exists()
    ):
        raise ValueError("existing evidence has no matching request")
    write_json(f, manifest)
    request_hash = digest(f)
    contexts = {}
    coverage = {}
    rows = []
    checks = []
    issues = []

    def measure(scene, v, look, i, repeat=False):
        diagnostic = i == 0
        opts = dict(
            scene=scene,
            backend=backend,
            look=look,
            warm=warm,
            count=count,
            audit=int(diagnostic),
            gpu=int(clock),
            batch_stats=int(diagnostic),
            **OPTIONS[v],
        )
        opts["scene_dtx"] = 0
        opts["timeout"] = max(150, timeout - 12)
        suffix = "repeat" if repeat else i
        folder = out / f"{scene}-{look}-{v}-{suffix}"
        if folder.resolve() != folder or folder.is_junction() or folder.is_symlink():
            raise ValueError("nonlocal case folder")
        result = folder / "result.json"
        receipt = folder / "evidence.json"
        cached = result.is_file()
        if cached:
            if (
                result.resolve() != result
                or receipt.resolve() != receipt
                or not receipt.is_file()
            ):
                raise ValueError(f"unverified existing result {folder.name}")
            d = json.loads(result.read_bytes())
        else:
            if receipt.exists() or folder.exists():
                raise ValueError(f"incomplete existing case {folder.name}")
            d = run_browser(site, folder, urlencode(opts), timeout)
        checked(d, opts, infos[scene], stock=stock)
        coarse_fallbacks = check_mesh_requests(folder, infos[scene], d["meshRequests"])
        # Adding a diagnostic system can change camera scheduling. Compare
        # each trajectory, including timing-only repeats, before accepting it.
        view = (scene, look, opts.get("lod"))
        if coverage.setdefault(view, d["visible"]) != d["visible"]:
            raise ValueError(f"camera coverage changed for {folder.name}")
        proof = evidence(folder, opts, request_hash, d)
        if cached:
            if proof != json.loads(receipt.read_bytes()):
                raise ValueError(f"changed evidence {folder.name}")
        else:
            for capture in d["captures"]:
                with Image.open(folder / capture["file"]) as image:
                    if (
                        list(image.size) != d["size"]
                        or max(ImageStat.Stat(image.convert("RGB")).stddev) < 1
                    ):
                        raise ValueError("empty or mismatched capture")
            write_json(receipt, proof)
            release_browser(folder)
        adapter = d.get("adapter") or {}
        context = (d["size"], adapter.get("vendor"), adapter.get("arch"), d.get("ua"))
        if contexts.setdefault((scene, look), context) != context:
            raise ValueError("mixed browser, adapter or viewport")
        row = dict(
            scene=scene,
            look=look,
            variant=v,
            round=i,
            gpu=st.median(d["gpu"]) if d["gpu"] else None,
            fps=count * 1000 / sum(d["frames"]),
            p95=sorted(d["frames"])[math.ceil(0.95 * count) - 1],
            load=d["loadingMs"],
            wasm_peak=d.get("wasmPeakBytes"),
            coarse_fallbacks=coarse_fallbacks,
            expected=d["expected"],
            visible_min=min(d["visible"]),
            visible_max=max(d["visible"]),
            active=d["active"],
            idle=d["idle"],
            resumed=d["resumed"],
            auto=d.get("auto"),
            enabled_frames=d.get("enabledFrames", 0),
            trial_frames=d.get("stateFrames", {}).get("Trial", 0),
            sustained_frames=d.get("stateFrames", {}).get("Enabled", 0),
            cooling_frames=d.get("stateFrames", {}).get("Cooling", 0),
            size=d["size"],
            vendor=adapter.get("vendor"),
            arch=adapter.get("arch"),
        )
        if diagnostic:
            ref = v if repeat else REFERENCE.get(v)
            if v in ("C", "D", "S") and ("S" in variants or "D" in variants):
                target = adaptive_reference(look, d["expected"])
                if not repeat and v == "S":
                    ref = target
                if v != "D" or target == "D" or "D" in variants:
                    row["lodOutcome"] = validate_case(d, opts, infos[scene], coarse_fallbacks)
                    if v == "D" and "C" in ordered:
                        exact = json.loads((out / f"{scene}-{look}-C-0/result.json").read_bytes())
                        if exact["visible"] != d["visible"]:
                            raise ValueError("LOD changed the visible trajectory")
                        check_reduction(exact, d, backend, row["lodOutcome"])
            if repeat:
                row["repeat"] = True
            if ref in ordered:
                baseline = out / f"{scene}-{look}-{ref}-0"
                strict = repeat or v in LOSSLESS or v == "S"
                if strict:
                    control = json.loads((baseline / "result.json").read_bytes())
                    check_levels(control, d)
                    if v == "S":
                        if (
                            control["visible"] != d["visible"]
                            or not d.get("lod")
                            or control.get("lod") != d["lod"]
                        ):
                            raise ValueError("Adaptive LOD disagrees with the reference")
                        if geometry(control, backend) != geometry(d, backend):
                            raise ValueError("Adaptive LOD changed the drawn geometry")
                row.update(reference=ref, diffs=pixels(baseline, folder))
                if strict and any(
                    x["changed"] for x in row["diffs"]
                ):
                    issues.append(folder.name)
            row.update(
                inventory=d.get("summary"),
                lod=d.get("lod"),
                lodSnapshots=d.get("lodSnapshots"),
                draws=d["draws"][:4],
                pipelines=d.get("pipelines"),
                phase_pipelines=d.get("phasePipelines"),
                passes=d.get("passes"),
            )
            checks.append(row)
        else:
            rows.append(row)
        print(
            folder.name,
            round(row["fps"], 1),
            round(row["gpu"] or 0, 3),
            str(row.get("auto"))[:40],
            flush=True,
        )
        write_json(
            out / "progress.json", dict(rows=rows, checks=checks, differences=issues)
        )

    if audit:
        ordered = audit_order(variants)
        references = {REFERENCE.get(v) for v in ordered}
        for look in looks:
            for scene in scenes:
                for v in ordered:
                    try:
                        measure(scene, v, look, 0)
                        if repeat_baseline and (
                            v in references or REFERENCE.get(v) not in ordered
                        ):
                            measure(scene, v, look, 0, repeat=True)
                    except (ValueError, RuntimeError) as exc:
                        write_json(out / "failure.json", {
                            "scene": scene, "look": look, "variant": v,
                            "status": "insufficient" if isinstance(exc, MissingEvidence) else "failed",
                            "reason": str(exc),
                        })
                        raise
    for i in range(rounds):
        r = i % len(variants)
        order = variants[r:] + variants[:r]
        if (i // len(variants)) % 2:
            order = order[::-1]
        for look in looks:
            for scene in scenes[i % len(scenes) :] + scenes[: i % len(scenes)]:
                for v in order:
                    measure(scene, v, look, i + 1)
    if rows:
        with (out / "runs.csv").open("w", newline="", encoding="utf-8-sig") as stream:
            w = csv.DictWriter(stream, fieldnames=list(rows[0]))
            w.writeheader()
            w.writerows(rows)
    if len(rows) != len(looks) * len(scenes) * len(variants) * rounds:
        raise ValueError("missing results")
    status = "failed" if issues else ("passed" if audit else "timing_only")
    write_json(out / "summary.json", dict(
        rows=rows, checks=checks, differences=issues, status=status
    ))
    print("COMPLETE", len(rows), len(checks), "pixel differences", issues, flush=True)
    return 1 if issues else 0


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    for name in ("site", "build", "out"):
        p.add_argument(name, type=Path)
    p.add_argument("--scenes", nargs="+", required=True)
    p.add_argument("--variants", default="ABCDEF")
    p.add_argument("--looks", nargs="+", choices=["e3d", "pbr"], default=["e3d", "pbr"])
    p.add_argument("--backend", choices=["webgpu", "webgl2"], default="webgpu")
    p.add_argument("--rounds", type=int, default=6)
    p.add_argument("--warm", type=int, default=480)
    p.add_argument("--count", type=int, default=240)
    p.add_argument("--no-clock", action="store_false", dest="clock")
    p.add_argument("--no-audit", action="store_false", dest="audit")
    p.add_argument("--timeout", type=int, default=900)
    p.add_argument(
        "--repeat-baseline",
        action="store_true",
        help="repeat audit controls with identical settings and compare exactly",
    )
    p.add_argument(
        "--stock",
        action="store_true",
        help="expect stock WebGPU to stay off even for forced occlusion",
    )
    sys.exit(run_matrix(**vars(p.parse_args())))
