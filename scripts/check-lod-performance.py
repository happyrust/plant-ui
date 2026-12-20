"""按平台核对同机、同景、相同视口的 LOD 开关对照，缺数据时不通过。"""
import argparse
import json
import math
from statistics import median

SIZES = (137, 1888, 7400, 79409)
PLATFORMS = ("desktop", "webgpu", "webgl2")
METRICS = ("first_draw_ms", "drag_p95_ms", "near_p95_ms", "peak_bytes")


def evaluate(rows, platform):
    groups = {}
    for row in rows:
        if row.get("platform") != platform:
            continue
        size = row["instances"]
        mode = row["lod"]
        if size not in SIZES or not isinstance(mode, bool):
            raise ValueError("场景规模或 LOD 档位无效")
        key = size, mode
        runs = groups.setdefault(key, {})
        index = row["round"]
        if index not in range(1, 6) or index in runs:
            raise ValueError(f"{key} 轮次缺失或重复")
        if any(not math.isfinite(row[m]) or row[m] <= 0 for m in METRICS):
            raise ValueError(f"{key} 指标必须是正数")
        runs[index] = row
    issues = []
    results = {}
    for size in SIZES:
        off, on = (groups.get((size, state), {}) for state in (False, True))
        if len(off) != 5 or len(on) != 5:
            issues.append(f"{size} 缺少完整的五轮对照")
            continue
        runs = [*off.values(), *on.values()]
        if len({r["scenario"] for r in runs}) != 1 or not all(r["scenario"] for r in runs):
            issues.append(f"{size} 场景、设备或渲染配置不一致")
        if any(not off[i]["pick"] or off[i]["pick"] != on[i]["pick"] for i in off):
            issues.append(f"{size} 拾取或精确几何不一致")
        if any(r["lod_objects"] != 0 for r in off.values()):
            issues.append(f"{size} 关闭时仍有粗网格")
        if size >= 7400 and any(r["lod_objects"] <= 0 for r in on.values()):
            issues.append(f"{size} 开启时没有可用粗网格")
        changes = {
            m: median(r[m] for r in on.values()) / median(r[m] for r in off.values()) - 1
            for m in METRICS
        }
        for name, limit in (("first_draw_ms", .05), ("near_p95_ms", .05), ("peak_bytes", .10)):
            if changes[name] > limit + 1e-9:
                issues.append(f"{size} {name} 增幅超过 {limit:.0%}")
        if size >= 7400 and changes["drag_p95_ms"] > -.10 + 1e-9:
            issues.append(f"{size} 远景拖动 P95 降幅不足 10%")
        results[size] = {m: round(v * 100, 2) for m, v in changes.items()}
    return {"platform": platform, "eligible": not issues, "issues": issues, "changes_pct": results}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("samples", help="逐行 JSON 的同机对照数据")
    parser.add_argument("--platform", choices=PLATFORMS, required=True)
    args = parser.parse_args()
    with open(args.samples, encoding="utf-8") as stream:
        result = evaluate([json.loads(line) for line in stream if line.strip()], args.platform)
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0 if result["eligible"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
