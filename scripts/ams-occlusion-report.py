"""Validate AMS replay samples and render the 64 by 36 occluder forecast offline."""
import argparse
from html import escape
import json
import math
from pathlib import Path
import statistics as stats

from PIL import Image, ImageChops


def percentile(values, p):
    if not values:
        return None
    return round(sorted(values)[math.ceil(len(values) * p) - 1], 3)


def changed(left, right):
    with Image.open(left) as a, Image.open(right) as b:
        if a.size != b.size or a.size != (1440, 900):
            raise ValueError("Unexpected viewport")
        diff = ImageChops.difference(a.convert("RGB"), b.convert("RGB")).crop((310, 210, 1100, 730))
    r, g, b = diff.split()
    return sum(ImageChops.lighter(ImageChops.lighter(r, g), b).histogram()[1:])


def analyze(folder):
    d = json.loads((folder / "result.json").read_bytes())
    if not d.get("ok") or d.get("errors") or d["viewport"] != [1440, 900]:
        raise ValueError(f"{folder.name} did not finish cleanly")
    if d["rows"] != d["summary"]["rows"] or d["uniqueRequests"] != d["summary"]["unique"]:
        raise ValueError(f"{folder.name} incomplete assets")
    events = d.get("occlusion", [])
    device = next((e for e in events if e["event"] == "device"), {})
    forecasts = [e for e in events if e["event"] == "forecast"]
    enabled = any(e["enabled"] for e in events if e["event"] == "state")
    if enabled and not device.get("culling"):
        raise ValueError("Culling requested on an unsupported device")
    samples = d["samples"]
    if not samples or len(samples) != d["repeats"]:
        raise ValueError("Missing rounds")
    series = []
    for row in samples:
        m = row["motion"]
        frames = [f for f in m["frames"] if f[2] > m.get("drawFloor", 0)]
        if len(frames) != d["count"] - 1 or len(frames) != m["drawn"]:
            raise ValueError("Missing active 3D frames")
        gaps = [b[0] - a[0] for a, b in zip(frames, frames[1:])]
        fps = 1000 / stats.mean(gaps)
        if abs(fps - m["fps"]) > .001 or abs(percentile(gaps, .95) - m["p95"]) > .001:
            raise ValueError("Timing summary mismatch")
        if d["backend"] == "webgpu":
            if any(f[2] for f in row["idle"]["frames"]) or not all(f[4] for f in frames):
                raise ValueError("Unexpected idle draw or missing active queue submission")
        series.append(dict(fps=round(fps, 3), idle=round(row["idle"]["fps"], 3),
                           p95=percentile(gaps, .95), p99=percentile(gaps, .99), draws=len(frames),
                           over20=sum(t > 20 for t in gaps), gpu_ms=row.get("gpuMedianMs"),
                           restore_ms=row.get("queueDrainedMs"), gesture=row.get("gesture")))
    redraw = None
    if d.get("hide"):
        redraw = changed(folder / f"restored-{len(samples)-1}.png", folder / "reshown.png")
        if redraw != d["redraw"]["changed"]:
            raise ValueError("Same-pose pixels differ from browser report")
    best = max((e for e in forecasts if not e["bounded"]), key=lambda e: e["coverage"], default=None)
    return dict(case=folder.name, scene=d["scene"], mode=d["query"], backend=d["backend"],
                wasm=d["wasm"], snapshot=d["recordHash"], instances=d["summary"]["instances"],
                assets=d["uniqueRequests"], triangles=d["summary"].get("triangles"),
                rounds=len(series), frames=sum(s["draws"] for s in series), detail=series,
                median=round(stats.median(s["fps"] for s in series), 2),
                low=round(min(s["fps"] for s in series), 2),
                idle=round(stats.median(s["idle"] for s in series), 2),
                p95=max(s["p95"] for s in series), p99=max(s["p99"] for s in series),
                coverage=round(100 * best["coverage"], 3) if best else None,
                saving=round(100 * max(e["saving"] for e in forecasts), 3) if forecasts else None,
                mask=best["mask"] if best else None,
                cpu_us=percentile([e["us"] for e in forecasts], .95),
                limited=sum(e["bounded"] for e in forecasts), checks=len(forecasts),
                eligible=sum(e["eligible"] for e in forecasts), enabled=enabled,
                device=device, changed=redraw, diagnostics=d["diag"])


def grid(mask):
    if len(mask) != 576:
        raise ValueError("Unexpected grid shape")
    cells = []
    for pos, digit in enumerate(mask):
        for bit in range(4):
            if int(digit, 16) & (1 << bit):
                i = 4 * pos + bit
                cells.append(f'<rect x="{i%64}" y="{i//64}" width="1" height="1"/>')
    return '<svg viewBox="0 0 64 36" role="img" aria-label="候选覆盖率" fill="#23cab0">' + "".join(cells) + "</svg>"


def render(entries):
    rows, cards = [], []
    for item in entries:
        fields = ("case", "rounds", "median", "low", "p95", "p99", "idle", "coverage", "saving", "cpu_us", "changed")
        cells = "".join("<td>" + (escape(str(item[k])) if item[k] is not None else "—") + "</td>" for k in fields)
        state = "已请求" if item["enabled"] else "未开启"
        rows.append(f"<tr>{cells}<td>{state}</td></tr>")
        if item["mask"]:
            name = escape(item["case"])
            cards.append(f'<article><b>{name}</b>{grid(item["mask"])}<p>覆盖 {item["coverage"]}% · 预算受限 {item["limited"]}/{item["checks"]}</p></article>')
    device = next((t["device"] for t in entries if t["device"].get("webgpu")), {})
    detail = escape(json.dumps(device, ensure_ascii=False))
    note = "设备未报告原生剔除支持。各组帧率差异不能归因于 Hi-Z。" if not device.get("culling") else "请对照实际开启窗口、GPU 时间及帧时间判断净收益。"
    return f"""<!doctype html><html lang="zh"><meta charset="utf-8"><title>AMS 按需遮挡验证</title>
<style>body{{max-width:1460px;margin:36px auto;padding:0 22px;color:#183247;font:15px/1.7 system-ui,sans-serif;background:#f6f8fa}}
h1,h2{{line-height:1.3}}table{{width:100%;font-variant-numeric:tabular-nums;border-collapse:collapse;background:white}}th,td{{padding:8px 7px;text-align:right;border-bottom:1px solid #dbe5ec}}th{{color:white;background:#15354a}}td:first-child,th:first-child{{text-align:left}}section{{display:grid;grid-template-columns:repeat(auto-fit,minmax(230px,1fr));gap:14px}}article{{padding:14px;background:white;border:1px solid #dae3e8}}svg{{display:block;width:100%;background:#15354a;margin-top:10px}}pre{{white-space:pre-wrap}}.wrap{{overflow:auto}}</style>
<h1>AMS 按需遮挡验证</h1><p>{note}</p><pre>{detail}</pre>
<div class="wrap"><table><thead><tr><th>样本</th><th>轮数</th><th>FPS 中位</th><th>最低轮</th><th>P95 ms</th><th>P99 ms</th><th>静止 UI</th><th>覆盖 %</th><th>预计节省 %</th><th>预测 P95 μs</th><th>重绘差异</th><th>Hi-Z</th></tr></thead>
<tbody>{''.join(rows)}</tbody></table></div>
<p>固定 1440 × 900。P95、P99 为各轮中最慢的对应分位数。预测计时只覆盖计算阶段。重绘差异取最后一次静止图与同机位隐藏再显示后的中心 790 × 520 像素。WebGL2 通过离屏调用估算。横线表示无数据。</p>
<h2>有效遮挡面采样</h2><p>青色表示 64 × 36 网格中有候选面覆盖的点。每张图取该次运行中未超预算且覆盖最高的样本。节省列另取各样本最大值。两者都是预测值。</p>
<section>{''.join(cards)}</section></html>"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("runs", nargs="+", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    dest = args.output.resolve()
    if dest.drive.lower() == "c:" or dest.suffix.lower() != ".html":
        parser.error("Use an HTML file in a non-C results directory")
    entries = [analyze(p) for p in args.runs]
    dest.write_text(render(entries), encoding="utf8")
    dest.with_suffix(".json").write_text(json.dumps(entries, ensure_ascii=False, indent=2), encoding="utf8")
