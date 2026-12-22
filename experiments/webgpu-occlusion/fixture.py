"""Pack the checked-in pipe record fixture and referenced local PlantMesh geometry."""

import hashlib
import json
import math
from pathlib import Path
import re
import struct
import sys


def read_mesh(blob):
    # The final four ArchivedVecs have i32 relative pointers and u32 lengths.
    if len(blob) < 60:
        raise ValueError("truncated PlantMesh")
    arrays = []
    end = 0
    for n, fmt in enumerate(("I", "3f", "3f")):
        pos = len(blob) - 32 + 8 * n
        offset, count = struct.unpack_from("<iI", blob, pos)
        start = pos + offset
        if start != end or count == 0:
            raise ValueError("unexpected PlantMesh layout")
        end = start + count * struct.calcsize("<" + fmt)
        if end > len(blob) - 60:
            raise ValueError("out-of-range PlantMesh array")
        arrays.append(list(struct.iter_unpack("<" + fmt, blob[start:end])))
    indices, vertices, normals = arrays
    if (
        len(indices) % 3
        or len(normals) != len(vertices)
        or max(indices)[0] >= len(vertices)
    ):
        raise ValueError("bad triangle list")
    if not all(math.isfinite(v) for row in vertices + normals for v in row):
        raise ValueError("nonfinite geometry")
    return indices, vertices, normals


def transform(t, point, normal=False):
    xyz = [v / s if normal else v * s for v, s in zip(point, t["scale"], strict=True)]
    x, y, z, w = t["rotation"]
    if abs(x * x + y * y + z * z + w * w - 1) > 0.001:
        raise ValueError("invalid rotation")
    a, b, c = xyz
    i, j, k = 2 * (y * c - z * b), 2 * (z * a - x * c), 2 * (x * b - y * a)
    out = (
        a + w * i + y * k - z * j,
        b + w * j + z * i - x * k,
        c + w * k + x * j - y * i,
    )
    if normal:
        norm = math.hypot(*out)
        if norm < 1e-8:
            raise ValueError("zero normal")
        return tuple(v / norm for v in out)
    return tuple(v + d for v, d in zip(out, t["translation"], strict=True))


def prepare(records, meshes, output):
    rows = [r for group in json.loads(records.read_bytes()) for r in group]
    parts, metadata = [], []
    for record in rows:
        for instance in record["insts"]:
            key = instance["geo_hash"]
            if not re.fullmatch(r"[A-Za-z0-9_-]+", key):
                raise ValueError("invalid mesh key")
            path = meshes / (key + ".mesh")
            blob = path.read_bytes()
            indices, vertices, normals = read_mesh(blob)
            for t in [instance["transform"], record["world_trans"]]:
                vertices = [transform(t, v) for v in vertices]
                normals = [transform(t, v, True) for v in normals]
            bounds = record["world_aabb"]
            error = max(
                max(lo - v, v - hi, 0)
                for point in vertices
                for v, lo, hi in zip(point, bounds["mins"], bounds["maxs"], strict=True)
            )
            if error > 0.1:
                raise ValueError(f"vertex outside fixture bounds by {error:g} mm")
            metadata.append(
                dict(
                    kind=record["generic"],
                    vertices=len(vertices),
                    triangles=len(indices) // 3,
                    outside_mm=round(error, 4),
                    sha256=hashlib.sha256(blob).hexdigest(),
                )
            )
            parts.append((indices, vertices, normals))
    if len(parts) != 11:
        raise ValueError("unexpected pipe fixture")
    return pack(parts, metadata, output)


def pack(parts, metadata, output):
    axes = list(zip(*(v for _, vs, _ in parts for v in vs)))
    centre = [(max(a) + min(a)) / 2 for a in axes]
    extent = [max(a) - min(a) for a in axes]
    data = bytearray(struct.pack("<I", len(parts)))
    for indices, vertices, normals in parts:
        data.extend(struct.pack("<II", len(vertices), len(indices)))
        for point, normal in zip(vertices, normals, strict=True):
            # Convert PDMS Z-up to Bevy Y-up with a proper rotation.
            x, y, z = [(v - c) / 1000 for v, c in zip(point, centre, strict=True)]
            u, v, w = normal
            data.extend(struct.pack("<6f", x, z, -y, u, w, -v))
        for (index,) in indices:
            data.extend(struct.pack("<I", index))
    summary = dict(
        parts=metadata,
        extent_mm=extent,
        triangles=sum(r["triangles"] for r in metadata),
        packed_sha256=hashlib.sha256(data).hexdigest(),
    )
    output.write_bytes(data)
    output.with_suffix(".json").write_text(
        json.dumps(summary, indent=2), encoding="utf-8"
    )
    print(
        "fixture",
        len(parts),
        "parts",
        summary["triangles"],
        "triangles",
        extent,
        "max bounds overflow mm",
        max(r["outside_mm"] for r in metadata),
    )
    return summary


def prepare_panel(path, output):
    """Use the existing room-panel mesh as a second, non-box occluder."""
    blob = path.read_bytes()
    indices, vertices, normals = read_mesh(blob)
    meta = dict(
        kind="room_panel",
        vertices=len(vertices),
        triangles=len(indices) // 3,
        sha256=hashlib.sha256(blob).hexdigest(),
        outside_mm=0.0,
    )
    info = pack([(indices, vertices, normals)], [meta], output)
    width = info["extent_mm"][0]
    if abs(width - 35002.23) > 1:
        raise ValueError("unexpected panel dimensions")
    return info


if __name__ == "__main__":
    prepare(*map(Path, sys.argv[1:]))
