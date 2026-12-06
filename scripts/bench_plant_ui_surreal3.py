#!/usr/bin/env python3
"""
plant-ui-data SurrealDB 2.1.4-fork vs 3.3.5 (RocksDB, sync=every) 五轮配对交替性能压测脚本。
"""

import argparse
import hashlib
import json
import statistics
import subprocess
import time
from pathlib import Path


def run_once(bin_path: str, cwd: str, iters: int, db_pid: int) -> dict:
    import tempfile
    with tempfile.TemporaryFile(mode="w+") as out_f, tempfile.TemporaryFile(mode="w+") as err_f:
        proc = subprocess.Popen(
            [bin_path, "--iters", str(iters)],
            cwd=cwd,
            stdout=out_f,
            stderr=err_f,
            text=True,
        )
        cpu_samples = []
        rss_samples = []
        db_cpu_samples = []
        db_rss_samples = []
        while proc.poll() is None:
            pids = [str(proc.pid)] + ([str(db_pid)] if db_pid > 0 else [])
            ps = subprocess.run(
                ["ps", "-o", "pid=,%cpu=,rss=", "-p", ",".join(pids)],
                capture_output=True,
                text=True,
                check=False,
            )
            for line in ps.stdout.splitlines():
                parts = line.split()
                if len(parts) == 3:
                    p = int(parts[0])
                    if p == proc.pid:
                        cpu_samples.append(float(parts[1]))
                        rss_samples.append(int(parts[2]))
                    elif db_pid > 0 and p == db_pid:
                        db_cpu_samples.append(float(parts[1]))
                        db_rss_samples.append(int(parts[2]))
            time.sleep(0.05)

        proc.wait()
        out_f.seek(0)
        err_f.seek(0)
        stdout = out_f.read()
        stderr = err_f.read()
    if proc.returncode != 0:
        raise RuntimeError(f"bench binary failed ({proc.returncode}):\n{stderr}\n{stdout}")

    data = None
    for line in stdout.splitlines():
        if line.startswith("BENCH_JSON:"):
            data = json.loads(line[len("BENCH_JSON:"):])
            break
    if data is None:
        raise RuntimeError(f"missing BENCH_JSON line in stdout:\n{stdout}\n{stderr}")

    digests = data.pop("digests", {})
    sha = {}
    for k, raw in digests.items():
        sha[k] = hashlib.sha256(raw.encode("utf-8")).hexdigest()
    data["sha256"] = sha
    data["client_proc"] = {
        "samples": len(cpu_samples),
        "cpu_max_pct": round(max(cpu_samples), 2) if cpu_samples else 0.0,
        "rss_max_mb": round(max(rss_samples) / 1024.0, 2) if rss_samples else 0.0,
    }
    data["db_proc"] = {
        "samples": len(db_cpu_samples),
        "cpu_max_pct": round(max(db_cpu_samples), 2) if db_cpu_samples else 0.0,
        "rss_max_mb": round(max(db_rss_samples) / 1024.0, 2) if db_rss_samples else 0.0,
    }
    return data


def summarize_stage(rounds_list: list[dict], key: str) -> dict:
    if key == "connect":
        vals = [r["connect_ms"] for r in rounds_list]
        rows = 1
        sha = "connect"
    else:
        vals = [r[key]["ms"] for r in rounds_list]
        rows = rounds_list[-1][key]["rows"]
        sha = rounds_list[-1]["sha256"][key]
    return {
        "median_ms": round(statistics.median(vals), 3),
        "min_ms": min(vals),
        "max_ms": max(vals),
        "values_ms": vals,
        "rows": rows,
        "sha256": sha,
        "errors": 0,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-21", required=True)
    parser.add_argument("--bin-335", required=True)
    parser.add_argument("--cwd-21", required=True)
    parser.add_argument("--cwd-335", required=True)
    parser.add_argument("--db-pid-21", type=int, default=0)
    parser.add_argument("--db-pid-335", type=int, default=0)
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--iters", type=int, default=5)
    parser.add_argument("--out", required=True)
    args = parser.parse_args()

    uptime_before = subprocess.check_output(["uptime"], text=True).strip()
    rounds_21 = []
    rounds_335 = []

    for r in range(1, args.rounds + 1):
        order = [
            ("2.1.4-fork", args.bin_21, args.cwd_21, args.db_pid_21),
            ("3.3.5", args.bin_335, args.cwd_335, args.db_pid_335),
        ]
        if r % 2 == 0:
            order.reverse()
        print(f"Round {r}/{args.rounds} order={[o[0] for o in order]}", flush=True)
        for arm, bin_p, cwd, db_pid in order:
            res = run_once(bin_p, cwd, args.iters, db_pid)
            res["round"] = r
            res["arm"] = arm
            if arm == "2.1.4-fork":
                rounds_21.append(res)
            else:
                rounds_335.append(res)
            print(
                f"  [{arm}] conn={res['connect_ms']}ms P1={res['P1']['ms']}ms P2={res['P2']['ms']}ms "
                f"P3={res['P3']['ms']}ms P4={res['P4']['ms']}ms P5={res['P5']['ms']}ms P6={res['P6']['ms']}ms",
                flush=True,
            )

    uptime_after = subprocess.check_output(["uptime"], text=True).strip()
    summary = {}
    for k in ["connect", "P1", "P2", "P3", "P4", "P5", "P6"]:
        s21 = summarize_stage(rounds_21, k)
        s335 = summarize_stage(rounds_335, k)
        ratio = round(s335["median_ms"] / s21["median_ms"], 3) if s21["median_ms"] > 0 else None
        speedup_pct = round((s21["median_ms"] - s335["median_ms"]) / s21["median_ms"] * 100.0, 2) if s21["median_ms"] > 0 else None
        parity_ok = (s21["rows"] == s335["rows"]) and (s21["sha256"] == s335["sha256"])
        summary[k] = {
            "2.1.4-fork": s21,
            "3.3.5": s335,
            "ratio_335_over_21": ratio,
            "speedup_pct": speedup_pct,
            "parity_ok": parity_ok,
        }

    report = {
        "suite": "plant-ui-data",
        "rounds": args.rounds,
        "iters_per_round": args.iters,
        "uptime_before": uptime_before,
        "uptime_after": uptime_after,
        "summary": summary,
        "rounds_21": rounds_21,
        "rounds_335": rounds_335,
    }
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    print("SUMMARY:", json.dumps(summary, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
