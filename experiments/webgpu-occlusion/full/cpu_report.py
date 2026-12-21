"""Validate frame boundaries and report elapsed wall-clock spans in milliseconds."""

import math
import statistics

MARKS = (
    "first",
    "preUpdate",
    "update",
    "models",
    "commands",
    "updated",
    "post",
    "visible",
    "last",
    "opaque",
    "lastSubmit",
    "next",
)


def distribution(values):
    if not values or not all(math.isfinite(v) and v >= 0 for v in values):
        raise ValueError("Missing or invalid elapsed time")
    return {
        "median": statistics.median(values),
        "mean": statistics.mean(values),
        "p95": sorted(values)[math.ceil(len(values) * 0.95) - 1],
        "max": max(values),
    }


def summarize(data, warm, count):
    cpu = data.get("cpu") or {}
    rows = cpu.get("frames", [])
    if [row.get("tick") for row in rows] != list(range(warm, warm + count)):
        raise ValueError("Missing or duplicated decoded frames")
    spans = {}
    for i, row in enumerate(rows):
        if not all(
            isinstance(row.get(k), (float, int)) and math.isfinite(row[k])
            for k in MARKS
        ):
            raise ValueError(f"Missing frame marker at {i}")
        if i and row["first"] != rows[i - 1]["next"]:
            raise ValueError("Discontinuous frame timeline")
        if not row.get("submits"):
            raise ValueError("Frame has no WebGPU queue submission")
        for a, b in zip(MARKS, MARKS[1:]):
            spans.setdefault(a + "-" + b, []).append(row[b] - row[a])
        for tag, a, b in [
            ("frame", "first", "next"),
            ("app", "first", "last"),
            ("render", "last", "lastSubmit"),
            ("gap", "lastSubmit", "next"),
        ]:
            spans.setdefault(tag, []).append(row[b] - row[a])
        spans.setdefault("submitCalls", []).append(row["submitMs"])
    timing = {k: distribution(v) for k, v in spans.items()}
    loads = cpu.get("loads", [])
    costs = {}
    for a, b in [
        ("start", "assetRead"),
        ("assetRead", "assetPrepared"),
        ("assetPrepared", "assetDone"),
    ]:
        dt = [v[b] - v[a] for v in loads]
        if dt:
            costs[a + "-" + b] = {**distribution(dt), "total": sum(dt)}
    start, stop = rows[0]["first"], rows[-1]["next"]
    if stop <= start:
        raise ValueError("Invalid frame interval")
    return {
        "frames": count,
        "fps": 1000 * count / (stop - start),
        "timing": timing,
        "assets": len(loads),
        "assetTimes": costs,
        "longTasks": sum(start <= t < stop for t, d in cpu.get("events", [])),
        "meanSubmits": statistics.mean(x["submits"] for x in rows),
        "notes": "app, render and gap partition the frame. submitCalls overlaps render. "
        "The gap also includes presentation, browser scheduling and backpressure.",
    }
