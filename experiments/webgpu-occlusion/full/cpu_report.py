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
    "transformed",
    "checkStart",
    "checkEnd",
    "visible",
    "last",
    "extractApplied",
    "prepared",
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
    from bisect import bisect_left

    raf = [entry[1] for entry in cpu.get("animationFrames", [])]
    if not all(math.isfinite(t) for t in raf) or raf != sorted(raf):
        raise ValueError("Invalid animation callback timeline")
    before, after = [], []
    for row in rows:
        i = bisect_left(raf, row["lastSubmit"])
        if i < len(raf) and raf[i] <= row["next"]:
            before.append(raf[i] - row["lastSubmit"])
            after.append(row["next"] - raf[i])
    delays = []
    before_next = 0
    for event in cpu.get("fences", []):
        if event.get("failed") or "callback" not in event:
            continue
        idx = event["tick"] - warm
        if not 0 <= idx < count:
            raise ValueError("Completion sample outside the frame window")
        delays.append(event["callback"] - event["submitted"])
        before_next += int(event["callback"] <= rows[idx]["next"])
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
        "callbackSamples": len(before),
        "beforeAnimationCallback": distribution(before) if before else None,
        "afterAnimationCallback": distribution(after) if after else None,
        "completionSamples": len(delays),
        "completionBeforeNextFrame": before_next,
        "completionUpperMs": distribution(delays) if delays else None,
        "assets": len(loads),
        "assetTimes": costs,
        "longTasks": sum(start <= t < stop for t, d in cpu.get("events", [])),
        "meanSubmits": statistics.mean(x["submits"] for x in rows),
        "notes": "app, render and gap partition the frame. submitCalls overlaps render. "
        "The gap also includes presentation, browser scheduling and backpressure.",
    }
