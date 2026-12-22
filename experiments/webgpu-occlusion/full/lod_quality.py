"""Compare full and auto LOD on the same frozen workbench orbit.

The screen masks and coordinates below are specific to the reference canvas.
Use matrix.py's exact comparison for lossless changes such as occlusion.
"""

import argparse
import json
from pathlib import Path

import cv2
import numpy as np
from PIL import Image

from matrix import adaptive_reference, evidence
from run import check_mesh_requests, checked, digest, verify_snapshot


def foreground(rgb, look):
    blue = rgb[:, :, 2] < 205
    if look == "e3d":
        return blue | (np.ptp(rgb, axis=2) < 8)
    if look == "pbr":
        return blue
    raise ValueError("Unknown look")


def missing(mask, other):
    near = cv2.dilate(other.astype(np.uint8), np.ones((3, 3), np.uint8))
    lost = mask & (near == 0)
    count, labels, stats, _ = cv2.connectedComponentsWithStats(
        mask.astype(np.uint8), connectivity=8
    )
    hits = np.bincount(labels[~lost], minlength=count)[1:]
    vanished = stats[1:, cv2.CC_STAT_AREA][hits == 0]
    return int(lost.sum()), int(vanished.max(initial=0))


def green(rgb):
    r, g, b = rgb.astype(np.int16).transpose(2, 0, 1)
    return int((g - np.maximum(r, b)).clip(min=0).sum())


def metrics(full, auto, look):
    if full.shape != (702, 1258, 3) or auto.shape != full.shape:
        raise ValueError("Expected 1258 by 702 RGB workbench captures")
    error = cv2.absdiff(full, auto).max(axis=2)
    windows = cv2.boxFilter(error, cv2.CV_32F, (32, 32), borderType=cv2.BORDER_CONSTANT)
    # Omit the tree, properties panel, navigation bar and desktop chrome.
    a, b = (im[215:610, 300:956] for im in (full, auto))
    masks = [foreground(x, look) for x in (a, b)]
    if not all(m.any() and not m.all() for m in masks):
        raise ValueError("Empty or unrecognizable central view")
    lost, largest = missing(*masks)
    added, _ = missing(*reversed(masks))
    return {
        "above32": int((error > 32).sum()),
        "worst32": float(windows.max()),
        "lostBeyond1": lost,
        "addedBeyond1": added,
        "largestLost": largest,
        "greenFull": green(a),
        "greenAuto": green(b),
    }


def snapshots(site, folder):
    folder = folder.resolve()
    data = json.loads((folder / "result.json").read_bytes())
    request = folder / "request.json"
    if request.is_file():
        return data, json.loads(request.read_bytes())

    # matrix.py stores a shared manifest plus an individual file receipt.
    manifest = folder.parent / "request.json"
    receipt = json.loads((folder / "evidence.json").read_bytes())
    options = receipt["options"]
    if evidence(folder, options, digest(manifest), data) != receipt:
        raise ValueError("Matrix receipt does not match this capture")
    config = json.loads(manifest.read_bytes())
    scene = options["scene"]
    info = verify_snapshot(site, scene)
    if digest(site / (scene + ".manifest.json")) != config["scenes"][scene]:
        raise ValueError("Matrix input manifest changed")
    return data, {
        "options": options,
        "recordHash": info["recordHash"],
        "wasm": config["wasm"],
        "harness": config["harness"],
        "page": config["index"],
        "stock": config["stock"],
    }


def validate_policy(lod, look, expected, rows):
    """Cold replay starts with no hysteresis history. Check the rendered levels."""
    fallback = lod == "adaptive" and adaptive_reference(look, expected) == "C"
    if not rows or any(
        not isinstance(level, list)
        or len(level) != 4
        or any(type(n) is not int or n < 0 for n in level[:3])
        or sum(level[:3]) != expected
        or not 0 < level[3] <= 1
        for level in rows
    ):
        raise ValueError("Incomplete LOD inventory")
    if fallback:
        if any(level != [expected, 0, 0, 1] for level in rows):
            raise ValueError("Adaptive fallback used a proxy")
    elif not any(sum(level[1:3]) and level[3] < 1 for level in rows):
        raise ValueError("No evidence of LOD reduction in the selected sample")
    return fallback


def compare(site, full, auto):
    a, qa = snapshots(site, full)
    b, qb = snapshots(site, auto)
    oa, ob = qa["options"], qb["options"]
    if qa.get("stock") != qb.get("stock"):
        raise ValueError("Different Bevy configurations")
    if (
        oa.get("lod") not in (None, "0", "off")
        or ob.get("lod") not in ("auto", "adaptive")
    ):
        raise ValueError("Expected a full-to-auto comparison")
    if {**oa, "lod": ob["lod"]} != ob or not oa.get("audit") or not oa.get("batch_stats"):
        raise ValueError("Use matching audited runs with LOD statistics")
    if oa.get("gpu_occlusion", "off") != "off" or oa.get("mesh_lod"):
        raise ValueError("Disable occlusion and legacy mesh LOD")
    if any(
        not qa.get(k) or qa[k] != qb.get(k)
        for k in ("wasm", "recordHash", "harness", "page")
    ):
        raise ValueError("Different binary, snapshot or harness")
    if a["adapter"] != b["adapter"] or a["visible"] != b["visible"]:
        raise ValueError("Different adapter or visibility trajectory")
    info = verify_snapshot(site, oa["scene"])
    if qa["recordHash"] != info["recordHash"]:
        raise ValueError("Unexpected input")
    optional = {}
    for p, d, q in [(full, a, qa), (auto, b, qb)]:
        checked(d, q["options"], info, stock=q.get("stock", False))
        optional[p] = check_mesh_requests(p, info, d["meshRequests"])
        if d["size"] != [1258, 702]:
            raise ValueError("Unexpected viewport size")

    def captures(folder, d):
        return {c["phase"]: folder / c["file"] for c in d["captures"]}

    x, y = captures(full, a), captures(auto, b)
    if oa["backend"] == "webgpu":
        def draws(d):
            return {row["phase"]: row["instances"] for row in d["draws"]}

        if draws(a) != draws(b):
            raise ValueError("LOD changed the number of drawn instances")
        reference = [row["levels"] for row in a["lodSnapshots"]]
        candidate = [row["levels"] for row in b["lodSnapshots"]]
    else:
        reference, candidate = [a["lod"]], [b["lod"]]
    if not reference or any(level != [a["expected"], 0, 0, 1] for level in reference):
        raise ValueError("Reference used a proxy")
    fallback = validate_policy(ob["lod"], ob["look"], b["expected"], candidate)
    if fallback and optional[auto]:
        raise ValueError("Unexpected coarse mesh request during fallback")
    results = []
    for phase in sorted(x):
        with Image.open(x[phase]) as left, Image.open(y[phase]) as right:
            images = [np.asarray(im.convert("RGB")) for im in (left, right)]
        row = metrics(*images, oa["look"])
        if fallback:
            row["fallback"] = True
            row["changed"] = int(np.any(images[0] != images[1], axis=2).sum())
        if (
            oa["scene"] == "wall"
            and oa["look"] == "e3d"
            and phase * 4 == oa["count"] * 3
        ):
            row["wallDetail"] = [
                int(foreground(im[482:484, 363:368], "e3d").sum()) for im in images
            ]
        results.append({"phase": phase, **row})
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("site", "full", "auto"):
        parser.add_argument(key, type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(args.site, args.full, args.auto), indent=2))
