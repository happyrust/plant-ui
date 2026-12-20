"""Build in a separate directory. Never resolve plant-ui's vendored sources here."""

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
from browser import data_path
from fixture import prepare, prepare_panel

REV = "9b45d1c19ecebe01ffb7442ab8102948e5c22b89"
ARCHIVE_SHA = "27816f5b047842bea190e7459e33902e869d25599283f93e42b9deeb09f0693d"
URL = "https://codeload.github.com/motif-io/bevy/tar.gz/" + REV
HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]


def check_archive(path):
    with path.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    if digest != ARCHIVE_SHA:
        raise ValueError(
            "Bevy source checksum differs. Verify the pinned commit and archive before use."
        )


def extract(path, root):
    check_archive(path)
    target = root / ("bevy-" + REV)
    if target.exists():
        raise FileExistsError(f"Choose a new build folder. {target} already exists.")
    with tarfile.open(path, "r:gz") as tar:
        files = []
        for member in tar:
            parts = member.name.split("/")
            if parts[0] != target.name:
                raise ValueError("wrong source revision")
            if len(parts) > 1 and parts[1] in ("assets", ".github", "target", ".git"):
                continue
            files.append(member)
        tar.extractall(root, members=files, filter="data")
    if not (
        target / "crates/bevy_render/src/render_resource/tiny_u32_immediates.rs"
    ).is_file():
        raise ValueError("missing PR 27052")
    if not (
        target
        / "crates/bevy_core_pipeline/src/mip_generation/experimental/depth_2mips_fallback.wesl"
    ).is_file():
        raise ValueError("missing PR 26372")
    return target


def build(root, meshes, archive):
    root = data_path(root)
    for k in ("TMP", "TEMP", "TMPDIR"):
        data_path(os.environ[k])
    data_path(tempfile.gettempdir())
    root.mkdir(parents=True, exist_ok=True)
    os.chdir(root)
    if not archive:
        archive = root / "bevy.tar.gz"
        subprocess.run(
            [
                "curl.exe",
                "-q",
                "-fLSs",
                "--connect-timeout",
                "20",
                "--max-time",
                "600",
                "--retry",
                "2",
                "-o",
                str(archive),
                URL,
            ],
            check=True,
        )
    extract(archive, root)
    stage = root / "bench"
    site = root / "site"
    stage.mkdir()
    site.mkdir()
    for f in ("Cargo.lock", "Cargo.toml"):
        shutil.copyfile(HERE / f, stage / f)
    shutil.copytree(HERE / "src", stage / "src")
    for f in ("index.html", "bench.js"):
        shutil.copyfile(HERE / f, site / f)
    prepare(
        REPO / "crates/plant-ui-app/src/fixtures/pipe26229-member-records.json",
        meshes.resolve(),
        site / "pipe.bin",
    )
    panel = REPO.parent / "gen-model/tests/fixtures/room_panel_24381_34950_R320.mesh"
    if panel.is_file():
        prepare_panel(panel, site / "panel.bin")
    else:
        print("Optional room panel fixture absent. Skip the panel scene.")
    target = root / "target"
    if (
        subprocess.check_output(["wasm-bindgen", "--version"], text=True).strip()
        != "wasm-bindgen 0.2.130"
    ):
        raise ValueError("wasm-bindgen-cli 0.2.130 required")
    env = dict(
        os.environ,
        CARGO_TARGET_DIR=str(target),
        CARGO_BUILD_BUILD_DIR=str(root / "build"),
        CARGO_INCREMENTAL="0",
        FORGE_STORE=str(root / "forge-store"),
        RUSTFLAGS='--cfg getrandom_backend="wasm_js"',
    )
    subprocess.run(
        [
            "forge",
            "build",
            "--target",
            "wasm32-unknown-unknown",
            "--release",
            "--locked",
            "--target-dir",
            str(target),
            "-j",
            "7",
        ],
        check=True,
        cwd=stage,
        env=env,
    )
    subprocess.run(
        [
            "wasm-bindgen",
            "--target",
            "web",
            "--no-typescript",
            "--out-dir",
            str(site),
            "--out-name",
            "occ",
            str(target / "wasm32-unknown-unknown/release/plant_webgpu_occlusion.wasm"),
        ],
        check=True,
        env=env,
    )
    print("Ready", site)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("root", type=Path)
    parser.add_argument(
        "--meshes", type=Path, default=REPO.parent / "gen-model/assets/meshes"
    )
    parser.add_argument("--archive", type=Path)
    args = parser.parse_args()
    build(
        args.root,
        args.meshes.resolve(),
        args.archive.resolve() if args.archive else None,
    )
