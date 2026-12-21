"""核对同机同景两种渲染后端各五轮的验收数据。"""
import argparse
import json
import math
import statistics
import sys

BACKENDS = ("webgpu", "webgl2")
LIMITS = {
    "interactive_ms": (5000, False),
    "full_lod0_ms": (30000, False),
    "overview_fps": (15, True),
    "near_fps": (30, True),
    "overview_p95_ms": (66.7, False),
    "cancel_ms": (100, False),
}
IDENTITY = ("scenario", "hardware", "browser", "viewport", "cache", "trajectory", "build", "geometry")
TOTALS = ("refnos", "instances", "meshes", "triangles")


def evaluate(rows, source):
    if source not in ("snapshot", "service"):
        raise ValueError("来源应为 snapshot 或 service")
    samples = [row for row in rows if row["source"] == source]
    if len(samples) != 10:
        raise ValueError(f"{source} 需要 10 条记录，当前为 {len(samples)} 条")
    issues = []
    reference = samples[0]
    for index, row in enumerate(samples):
        if row["backend"] != BACKENDS[index % 2] or type(row["round"]) is not int or row["round"] != index // 2 + 1:
            raise ValueError("每轮须依次记录 WebGPU 和 WebGL2，轮次为 1 至 5")
        for name in IDENTITY:
            if not isinstance(row[name], str) or not row[name].strip() or row[name] != reference[name]:
                raise ValueError(f"配置或精确几何结果不一致 {name}")
        for name in TOTALS:
            expected = row["expected"][name]
            if type(expected) is not int or expected < 1 or expected != reference["expected"][name]:
                raise ValueError(f"缺少或变更了参考总量 {name}")
            if type(row[name]) is not int or row[name] != expected:
                issues.append(f"第 {index + 1} 条 {name} 与参考不符")
        for name in ("missing", "failed", "pending", "duplicates"):
            if type(row[name]) is not int or row[name] != 0:
                issues.append(f"第 {index + 1} 条 {name} 不为零")
        if row["geometry"] != row["expected"]["geometry"]:
            issues.append(f"第 {index + 1} 条精确拾取或测量结果不一致")
        for name in LIMITS:
            value = row[name]
            if type(value) not in (int, float) or not math.isfinite(value) or value <= 0:
                raise ValueError(f"指标 {name} 必须为有限正数")
        if row["interactive_ms"] > row["full_lod0_ms"]:
            raise ValueError("可交互时间晚于精模完成时间")
        if row["cancel_ms"] > LIMITS["cancel_ms"][0]:
            issues.append(f"第 {index + 1} 条停止响应超过 100 ms")
    medians = {}
    for backend in BACKENDS:
        group = [row for row in samples if row["backend"] == backend]
        values = medians[backend] = {}
        for name, (limit, higher) in LIMITS.items():
            values[name] = value = statistics.median(row[name] for row in group)
            if (value < limit if higher else value > limit):
                issues.append(f"{backend} 的 {name} 中位数未达标")
    return {"source": source, "passed": not issues, "issues": issues, "medians": medians}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("samples", help="按采样顺序保存的 JSONL 文件")
    parser.add_argument("--source", choices=("snapshot", "service"), required=True)
    args = parser.parse_args()
    try:
        with open(args.samples, encoding="utf-8") as source:
            report = evaluate([json.loads(line) for line in source if line.strip()], args.source)
    except (OSError, KeyError, TypeError, ValueError, OverflowError) as error:
        print(f"无法验收，数据有误 {error}", file=sys.stderr)
        return 2
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
