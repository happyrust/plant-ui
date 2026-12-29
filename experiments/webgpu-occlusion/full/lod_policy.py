"""Independent checks for full, automatic and adaptive frozen-scene controls."""

import math


class MissingEvidence(ValueError):
    """A diagnostic cannot establish the requested claim."""


def adaptive_reference(look, instances):
    """Cold start of a fully visible snapshot, before scene hysteresis."""
    if look != "e3d":
        raise ValueError("Expected an E3D capture")
    return "D" if instances >= 8192 else "C"


def inventory(data, phases):
    snapshots = data.get("lodSnapshots") or []
    if not isinstance(snapshots, list) or any(
        not isinstance(item, dict) or type(item.get("phase")) is not int for item in snapshots
    ):
        raise MissingEvidence("Invalid phase marker")
    if len(snapshots) != len(phases) or sorted(
        item.get("phase", -1) for item in snapshots
    ) != phases:
        raise MissingEvidence(f"Missing or duplicate LOD phases, expected {phases}")
    levels = {item["phase"]: item.get("levels") for item in snapshots}
    for phase, value in levels.items():
        if not isinstance(value, list) or len(value) != 4:
            raise MissingEvidence(f"Missing LOD inventory at phase {phase}")
    return levels


def validate_policy(lod, look, expected, rows, *, reduction="required", phases=None):
    """Validate actual inventories independently of the comparison pair."""
    if look != "e3d":
        raise ValueError("Expected an E3D capture")
    if reduction not in ("required", "none"):
        raise ValueError("Unknown lodReduction in frozen manifest")
    fallback = lod == "adaptive" and adaptive_reference(look, expected) == "C"
    full = fallback or lod in ("off", "0") or reduction == "none"
    if not rows:
        raise MissingEvidence("No LOD inventory")
    reduced = False
    for i, level in enumerate(rows):
        phase = phases[i] if phases is not None else i
        if (
            not isinstance(level, list)
            or len(level) != 4
            or any(type(n) is not int or n < 0 for n in level[:3])
            or sum(level[:3]) != expected
            or type(level[3]) not in (float, int)
            or not math.isfinite(level[3])
            or not 0 < level[3] <= 1
            or bool(sum(level[1:3])) != (level[3] < 1)
        ):
            raise MissingEvidence(f"Inconsistent LOD inventory at phase {phase}: {level}")
        if full and level != [expected, 0, 0, 1]:
            raise ValueError(f"Expected full detail at phase {phase}, got {level}")
        reduced |= level[3] < 1
    if not full and not reduced:
        raise ValueError(f"{lod}: no evidence of LOD reduction in the selected sample")
    return fallback


def validate_case(data, options, info, optional):
    """For optional reduction-free fixtures the manifest must declare it in advance."""
    phases = sorted(i * options["count"] // 4 for i in range(4))
    levels = inventory(data, phases)
    mode = options.get("lod", "off")
    expectation = info.get("lodReduction", "required")
    fallback = validate_policy(
        mode, options["look"], data["expected"], [levels[i] for i in phases],
        reduction=expectation, phases=phases,
    )
    if (fallback or mode in ("off", "0")) and optional:
        raise ValueError("Unexpected coarse request in adaptive fallback or full control")
    if fallback or mode in ("off", "0"):
        return "full"
    return "no_opportunity" if expectation == "none" else "reduced"


def geometry(data, backend):
    if backend == "webgpu":
        return {row["phase"]: (row["instances"], row["triangles"]) for row in data["draws"]}
    # The GL diagnostic records indexed model draws separately from egui.
    totals = {}
    for row in data["draws"]:
        if row.get("model") is True and row.get("pass") == "main" and row.get("offscreen"):
            phase = row["phase"]
            totals[phase] = totals.get(phase, 0) + row["instances"] * row["vertices"]
    return totals


def check_reduction(full, candidate, backend, outcome):
    a, b = geometry(full, backend), geometry(candidate, backend)
    if not a or a.keys() != b.keys():
        raise MissingEvidence("Incomplete per-phase model geometry")
    if backend == "webgpu":
        if any(a[k][0] != b[k][0] for k in a):
            raise ValueError("LOD changed the number of drawn instances")
        a, b = ({k: v[1] for k, v in rows.items()} for rows in (a, b))
    if outcome == "reduced":
        if not any(b[k] < a[k] for k in a):
            raise ValueError("No visible geometry reduction against the full control")
        if any(b[k] > a[k] for k in a):
            raise ValueError("LOD increased submitted geometry")
    elif a != b:
        raise ValueError("Expected unchanged full geometry")
