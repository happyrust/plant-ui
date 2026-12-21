"""Materialize a local snapshot from model/records responses and immutable assets."""

import argparse
import hashlib
import json
import re
import shutil
from pathlib import Path
from run import data_path, digest


def snapshot(out, name, source, meshes):
    if not re.fullmatch(r"[a-z0-9_-]+", name):
        raise ValueError("invalid snapshot name")
    out = data_path(out)
    out.mkdir(parents=True, exist_ok=True)
    if (out / (name + ".json")).exists():
        raise FileExistsError(name)
    rows = []
    pages = []
    cursor = None
    for i, f in enumerate(source):
        raw = f.read_bytes()
        obj = json.loads(raw)
        page_digest = hashlib.sha256(raw).hexdigest()
        if isinstance(obj, list) and len(source) == 1:
            rows = [
                v for item in obj for v in (item if isinstance(item, list) else [item])
            ]
            pages.append({"digest": page_digest, "type": "frozen model record list"})
            break
        if obj.get("complete") is False or obj.get("incomplete_roots"):
            raise ValueError("partial reply")
        if i and cursor is None:
            raise ValueError("unexpected page")
        if any(page["digest"] == page_digest for page in pages):
            raise ValueError("repeated input page")
        rows.extend(obj["items"])
        cursor = obj.get("next_cursor")
        if obj.get("truncated") and cursor is None:
            raise ValueError("truncated page")
        pages.append(
            {
                "digest": page_digest,
                **{
                    k: obj.get(k)
                    for k in (
                        "dbnum",
                        "source",
                        "generation_root",
                        "snapshot_epoch",
                        "session_vector",
                        "next_cursor",
                    )
                },
            }
        )
    if cursor is not None:
        raise ValueError("missing page")
    for key in (
        "dbnum",
        "source",
        "generation_root",
        "snapshot_epoch",
        "session_vector",
    ):
        if len({json.dumps(p.get(key), sort_keys=True) for p in pages}) > 1:
            raise ValueError(f"mixed {key}")
    keys = {
        str(x["geo_hash"])
        for r in rows
        for x in r["insts"]
        if not x.get("is_invalid_tubi")
    }
    if not keys:
        raise ValueError("empty model")
    target = out / "assets/meshes"
    target.mkdir(parents=True, exist_ok=True)
    hashes = {}
    for key in sorted(keys):
        if not re.fullmatch(r"[A-Za-z0-9_-]+", key):
            raise ValueError(key)
        src = meshes / (key + ".mesh")
        dst = target / src.name
        sha = digest(src)
        if dst.exists() and digest(dst) != sha:
            raise ValueError("use a separate directory for this geometry version")
        if not dst.exists():
            shutil.copyfile(src, dst)
        if digest(dst) != sha:
            raise ValueError("mesh changed during capture")
        hashes[src.name] = sha
    records = out / (name + ".json")
    records.write_text(
        json.dumps(rows, ensure_ascii=False, separators=(",", ":")), encoding="utf-8"
    )
    info = dict(
        recordHash=digest(records),
        meshHash=hashes,
        pages=pages,
        summary=dict(
            rows=len(rows),
            instances=sum(len(r["insts"]) for r in rows),
            unique=len(keys),
        ),
    )
    (out / (name + ".manifest.json")).write_text(
        json.dumps(info, indent=2), encoding="utf-8"
    )
    return info["summary"]


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("out", type=Path)
    p.add_argument("name")
    p.add_argument("meshes", type=Path)
    p.add_argument("source", type=Path, nargs="+")
    print(snapshot(**vars(p.parse_args())))
