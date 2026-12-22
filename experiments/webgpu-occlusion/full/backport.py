"""Build a private Bevy 0.20.1 overlay without editing Cargo's cache or Plant UI's lock."""

import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
PACKAGES = ("bevy_render", "bevy_pbr", "bevy_core_pipeline")


def execute(repo, *args):
    return subprocess.check_output(
        ["git", "-C", repo, *args], text=True, encoding="utf-8"
    )


def apply_patch(source, patch):
    # Windows can check out a text patch with CRLF even when its target crates
    # use LF. Only normalize the private copy, never the tracked patch or cache.
    # Also keep Git from rewriting the patched crate on output.
    local_patch = source / patch.name
    local_patch.write_bytes(patch.read_bytes().replace(b"\r\n", b"\n"))
    execute(source, "-c", "core.autocrlf=false", "apply", "--check", str(local_patch))
    execute(source, "-c", "core.autocrlf=false", "apply", str(local_patch))
    execute(source, "-c", "core.autocrlf=false", "apply", "--reverse", "--check", str(local_patch))


def stage(dest):
    dest = dest.resolve()
    if os.name == "nt" and dest.drive.upper() not in ("D:", "E:"):
        raise ValueError(dest)
    if dest.exists():
        raise FileExistsError(dest)
    dest.mkdir(parents=True)
    work = dest / "plant-ui"
    source = dest / "overlay"
    cache = Path(os.environ["CARGO_HOME"])
    for name in execute(ROOT, "ls-files", "-co", "--exclude-standard", "-z").split(
        "\0"
    ):
        if not name or not name.startswith(
            (
                "crates/",
                "vendor/",
                "Cargo.",
                "resource/",
                "rust-toolchain",
                "scripts/zig",
            )
        ):
            continue
        f = ROOT / name
        if not f.is_file():
            continue
        out = work / name
        out.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(f, out)
    dep = ROOT.parent / "vendor/plant-mbd"
    for f in dep.rglob("*"):
        rel = f.relative_to(dep)
        if not f.is_file() or any(
            n in ("target", ".git", ".codegraph", "node_modules") for n in rel.parts
        ):
            continue
        if f.suffix not in (".toml", ".rs", ".json", ".md", ".txt", ".csv", ".lock"):
            continue
        other = dest / "vendor/plant-mbd" / rel
        other.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(f, other)
    config = work / "Cargo.toml"
    lock = work / "Cargo.lock"
    raw = lock.read_text(encoding="utf-8")
    package_list = tomllib.loads(raw)["package"]
    import tarfile

    for key in PACKAGES:
        record = next(
            p for p in package_list if p["name"] == key and p["version"] == "0.20.1"
        )
        archive = next(
            (cache / "registry/cache").glob(f"index.crates.io-*/{key}-0.20.1.crate")
        )
        with archive.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != record["checksum"]:
                raise ValueError("checksum " + key)
        with tarfile.open(archive, "r:gz") as tar:
            tar.extractall(source / "crates", filter="data")
        (source / "crates" / (key + "-0.20.1")).rename(source / "crates" / key)
        raw, matches = re.subn(
            r'(name = "'
            + key
            + r'"\nversion = "0.20.1"\n)source = [^\n]*\nchecksum = [^\n]*\n',
            r"\1",
            raw,
        )
        if matches != 1:
            raise ValueError(key)
    patch = ROOT / "vendor/patches/webgpu-occlusion-0.20.1.patch"
    apply_patch(source, patch)
    lines = "\n".join(f'{n} = {{ path = "../overlay/crates/{n}" }}' for n in PACKAGES)
    s = config.read_text(encoding="utf-8")
    if s.count("\n[patch.crates-io]\n") != 1:
        raise ValueError("patch section")
    config.write_text(
        s.replace("\n[patch.crates-io]\n", "\n[patch.crates-io]\n" + lines + "\n"),
        encoding="utf-8",
        newline="\n",
    )
    lock.write_text(raw, encoding="utf-8", newline="\n")
    print(work)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("destination", type=Path)
    stage(ap.parse_args().destination)
