"""Serve only the assembled benchmark on loopback, with an isolated Chromium profile."""

import argparse
import http.server
import json
import os
from pathlib import Path
import queue
import secrets
import base64
import subprocess
import tempfile
import threading
import time


def data_path(path):
    path = Path(path).resolve()
    if os.name == "nt" and path.drive.upper() not in ("D:", "E:"):
        raise RuntimeError(f"Use a verified D: or E: directory, got {path}")
    return path


def run_browser(site, root, query, timeout, exe=None):
    for var in ("TEMP", "TMP", "TMPDIR"):
        data_path(os.environ[var])
    data_path(tempfile.gettempdir())
    root, site = data_path(root), data_path(site)
    root.mkdir(parents=True, exist_ok=True)
    token = secrets.token_hex(16)
    reply = queue.Queue()
    log_lock = threading.Lock()

    class Handler(http.server.SimpleHTTPRequestHandler):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, directory=str(site), **kwargs)

        def do_POST(self):
            if self.path != "/result/" + token:
                self.send_error(404)
                return
            size = int(self.headers.get("Content-Length", "0"))
            if not 0 < size < 16 * 1024 * 1024:
                self.send_error(413)
                return
            obj = json.loads(self.rfile.read(size))
            self.send_response(204)
            self.end_headers()
            reply.put(obj)

        def log_message(self, fmt, *args):
            # Windows can lose concurrent appends from separate file handles.
            with log_lock, (root / "http.log").open("a", encoding="utf-8") as f:
                print(fmt % args, file=f)

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        url = f"http://127.0.0.1:{server.server_port}/?{query}&report={token}"
        exe = exe or os.getenv(
            "OCC_BROWSER", r"C:\Program Files\Google\Chrome\Application\chrome.exe"
        )
        env = os.environ.copy()
        env.pop("CHROME_USER_DATA_DIR", None)
        for key, sub in {
            "LOCALAPPDATA": "local",
            "APPDATA": "roaming",
            "USERPROFILE": "user",
            "HOME": "user",
            "AMD_SHADER_CACHE_PATH": "shaders",
            "CUDA_CACHE_PATH": "cuda",
            "BREAKPAD_DUMP_LOCATION": "dumps",
        }.items():
            folder = data_path(root / sub)
            folder.mkdir(exist_ok=True)
            env[key] = str(folder)
        env["CHROME_LOG_FILE"] = str(root / "chrome.log")
        flags = [
            "--headless=new",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--disable-crash-reporter",
            "--disable-crashpad",
            "--disable-gpu-shader-disk-cache",
            "--enable-gpu",
            "--disable-background-networking",
            "--disable-component-update",
            "--no-proxy-server",
            "--disable-background-timer-throttling",
            "--disable-renderer-backgrounding",
            "--disable-backgrounding-occluded-windows",
            "--window-size=1280,800",
            "--force-device-scale-factor=1",
            "--disable-features=OptimizationHints,MediaRouter",
            "--user-data-dir=" + str(root / "profile"),
            "--disk-cache-dir=" + str(root / "cache"),
            "--media-cache-dir=" + str(root / "media"),
            "--crash-dumps-dir=" + str(root / "dumps"),
        ]
        with (root / "browser.log").open("wb") as log:
            proc = subprocess.Popen(
                [exe, *flags, url],
                env=env,
                cwd=root,
                stdout=log,
                stderr=subprocess.STDOUT,
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            )
            try:
                end = time.monotonic() + timeout
                while time.monotonic() < end:
                    try:
                        obj = reply.get(timeout=0.5)
                    except queue.Empty:
                        if proc.poll() is not None:
                            raise RuntimeError(
                                f"Browser exited with {proc.returncode}, see {root}"
                            )
                        continue
                    if "progress" in obj:
                        with (root / "events.jsonl").open("a", encoding="utf-8") as f:
                            print(json.dumps(obj, ensure_ascii=False), file=f)
                        continue
                    for i, capture in enumerate(obj.get("captures", [])):
                        if "png" in capture:
                            file = f"view-{i}.png"
                            (root / file).write_bytes(
                                base64.b64decode(capture.pop("png"), validate=True)
                            )
                            capture["file"] = file
                    (root / "result.json").write_text(
                        json.dumps(obj, ensure_ascii=False, indent=2), encoding="utf-8"
                    )
                    return obj
                raise TimeoutError(f"No report after {timeout}s. See {root}")
            finally:
                server.shutdown()
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(6)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("site", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--query", default="scene=dense&mode=on")
    parser.add_argument("--timeout", type=int, default=120)
    parser.add_argument("--browser")
    args = parser.parse_args()
    data = run_browser(args.site, args.output, args.query, args.timeout, args.browser)
    print(
        json.dumps(
            {
                k: v
                for k, v in data.items()
                if k not in ("samples", "captures", "gpuSamples")
            },
            ensure_ascii=False,
        )[:2600]
    )
    if data.get("error"):
        raise SystemExit(1)
