"""Recompute cold-start spans from a CPU-profiled WebGPU replay."""

import argparse
import json
import math
from pathlib import Path

from cpu_report import summarize
from run import checked, check_mesh_requests, verify_snapshot

GATES = ("waitScene", "waitCamera", "waitMeshes", "waitPipelines", "waitDisplay", "waitPrecise", "settling")


def timeline(row, *keys):
    values = [row.get(k) for k in keys]
    if not all(type(v) in (int, float) and math.isfinite(v) and v >= 0 for v in values):
        raise ValueError(f"Missing or invalid marker in {keys}")
    if values != sorted(values):
        raise ValueError(f"Non-monotonic markers in {keys}")
    return values


def startup(data, expected):
    """Wall-clock spans overlap except for preFrameMs and the gateMs partition."""
    s = data["startup"]
    begin, inputs, wasm, start, ready = timeline(s, "begin", "inputs", "wasm", "start", "ready")
    if ready <= start or not math.isclose(ready - start, data["loadingMs"], abs_tol=0.001):
        raise ValueError("Readiness timestamp disagrees with model load")
    cpu = data["cpu"]
    rows = cpu["startupFrames"]
    if len(rows) < 4 or any(r.get("gate") != "settling" for r in rows[-4:]):
        raise ValueError("Missing final stable frames")
    if rows[-1].get("tick") != 0 or any("tick" in r for r in rows[:-1]):
        raise ValueError("Startup must end on replay frame zero")
    spans = dict.fromkeys(GATES, 0.0)
    gaps, proxy, receipts = [], [], []
    first = rows[0]["first"]
    if first < start:
        raise ValueError("First application frame before start")
    previous = first
    for i, frame in enumerate(rows):
        gate = frame.get("gate")
        if gate not in spans:
            raise ValueError("Missing or unknown readiness gate")
        a, _, b = timeline(frame, "first", gate, "next")
        if a != previous or a > ready or (i < len(rows) - 1 and b > ready):
            raise ValueError("Discontinuous startup frames")
        previous = b
        # The ready mark is recorded inside the last frame, before its last submit.
        stop = min(b, ready)
        if frame[gate] > stop:
            raise ValueError("Gate outside startup")
        spans[gate] += stop - a
        if "lastSubmit" in frame:
            _, submitted, _ = timeline(frame, "first", "lastSubmit", "next")
            if submitted < stop:
                gaps.append(stop - submitted)
        if "proxyStart" in frame or "proxyEnd" in frame:
            _, p, q, _ = timeline(frame, "first", "proxyStart", "proxyEnd", "next")
            if q > ready:
                raise ValueError("Proxy generation after readiness")
            proxy.append(q - p)
        if "uploadReceipt" in frame:
            _, moment, _ = timeline(frame, "first", "uploadReceipt", "next")
            if moment <= ready:
                receipts.append(moment - start)
    if previous < ready or not receipts:
        raise ValueError("Incomplete startup or missing upload receipts")
    if not math.isclose(first - start + sum(spans.values()), ready - start, abs_tol=0.001):
        raise ValueError("Startup partition failed")
    records = [r for r in rows if "recordsStart" in r]
    if len(records) != 1:
        raise ValueError("Expected one record decode")
    _, t0, t1, t2, _ = timeline(
        records[0], "first", "recordsStart", "recordsDecoded", "recordsQueued", "next"
    )
    meshes = [r for r in s["resources"] if r["path"].startswith("/assets/meshes/")]
    binaries = [r for r in s["resources"] if r["path"].endswith(".wasm")]
    if len(binaries) != 1 or not expected or {r["path"] for r in meshes} != {
        "/assets/meshes/" + key for key in expected
    }:
        raise ValueError("Resource timing does not cover the frozen input")
    for resource in meshes + binaries:
        timeline(resource, "start", "request", "headers", "end")
        if resource["bytes"] <= 0 or resource["end"] > ready:
            raise ValueError("Empty or late resource")
    if binaries[0]["end"] > wasm or min(m["start"] for m in meshes) < start:
        raise ValueError("Resource outside its startup phase")
    loads = cpu["loads"]
    if len(loads) != len(expected):
        raise ValueError("Missing or duplicated precise asset conversions")
    for row in loads:
        a, _, _, b = timeline(row, "start", "assetRead", "assetPrepared", "assetDone")
        if a < start or b > ready:
            raise ValueError("Asset conversion outside startup")
    return {
        "inputsMs": inputs - begin,
        "wasmInitMs": wasm - inputs,
        "wasmResourceMs": binaries[0]["end"] - binaries[0]["start"],
        "webgpuInitMs": start - wasm,
        "modelMs": ready - start,
        "preFrameMs": first - start,
        "gateMs": spans,
        "recordsDecodeMs": t1 - t0,
        "recordsQueueMs": t2 - t1,
        "firstMeshMs": min(m["start"] for m in meshes) - start,
        "lastMeshMs": max(m["end"] for m in meshes) - start,
        "slowestMeshMs": max(m["end"] - m["start"] for m in meshes),
        "lastConversionMs": max(m["assetDone"] for m in loads) - start,
        "lastReceiptMs": max(receipts),
        "receiptFrames": len(receipts),
        "proxyCount": len(proxy),
        "proxyTotalMs": sum(proxy),
        "proxyMaxMs": max(proxy, default=0.0),
        "longestSubmitGapMs": max(gaps, default=0.0),
        "submitGapsMs": sum(gaps),
    }


def analyze(site, folder):
    request = json.loads((folder / "request.json").read_bytes())
    options = request["options"]
    if options["backend"] != "webgpu" or not options.get("cpu_profile"):
        raise ValueError("Use a CPU-profiled WebGPU run")
    info = verify_snapshot(site, options["scene"])
    if request["recordHash"] != info["recordHash"]:
        raise ValueError("Wrong snapshot")
    d = json.loads((folder / "result.json").read_bytes())
    checked(d, options, info, stock=request.get("stock", False))
    check_mesh_requests(folder, info, d["meshRequests"])
    detail = summarize(d, options["warm"], options["count"])
    return {**startup(d, info["meshHash"]), "assetTimes": detail["assetTimes"]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("site", type=Path)
    parser.add_argument("case", type=Path, nargs="+")
    args = parser.parse_args()
    print(json.dumps([{"case": str(p), **analyze(args.site, p)} for p in args.case], indent=2))
