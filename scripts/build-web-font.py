"""Regenerate embedded fonts with fonttools==4.63.0 and zstandard==0.25.0.

    python scripts/build-web-font.py [--source NotoSansSC.ttf --mono-source DejaVuSansMono.ttf]
    python scripts/build-web-font.py --check

Normal Cargo builds and --check need no network or upstream font.
"""

import argparse
import hashlib
import re
from io import BytesIO
from pathlib import Path
from urllib.request import urlopen

import zstandard
from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

ROOT = Path(__file__).resolve().parents[1]
FONTS = ROOT / "crates/plant-ui/fonts"
PHOSPHOR = ROOT / "vendor/forks/egui-phosphor"
SC_URL = "https://raw.githubusercontent.com/google/fonts/main/ofl/notosanssc/NotoSansSC%5Bwght%5D.ttf"
SC_SHA256 = "a3041811a78c361b1de50f953c805e0244951c21c5bd412f7232ef0d899af0da"
MONO_URL = ("https://raw.githubusercontent.com/matplotlib/matplotlib/v3.10.0/"
            "lib/matplotlib/mpl-data/fonts/ttf/DejaVuSansMono.ttf")
MONO_SHA256 = "602ec86b8948cfcd956482fe64f94c36c867770149ef2f791d4613f443bcecb3"
PHOSPHOR_SHA256 = "06b91e022b7ee899a63efced879392a74f0bacbda54e4467e9f663220d173a10"

ASCII = set(range(32, 127))
# Preserve all Han in the upstream font, independently of the UI source text.
HAN_RANGES = [(0x3400, 0x4DBF), (0x4E00, 0x9FFF), (0xF900, 0xFAFF), (0x20000, 0x323AF)]
TEXT_RANGES = [
    (0x20, 0x024F), (0x0370, 0x03FF), (0x2000, 0x27FF), (0x2E80, 0x303F),
    (0x3200, 0x33FF), (0xFE10, 0xFE6F), (0xFF00, 0xFFEF),
]
SYMBOLS = (
    "，。；：、！？…—“”‘’（）【】《》〈〉〔〕「」·￥％＆＃＠＋－＝"
    "°±℃℉‰¥€⚠✓✔✗✘☑☒☐∅⌀ØφΦ㎡㎥㎜㎏×÷∠≈≠≤≥∞√ΔπμΩ"
    "⏎⌘⇧↩↵←↑→↓↔⇒▶◀▲▼●○■□★☆⁰¹²³⁴⁵⁶⁷⁸⁹ⁿ⁺⁻₀₁₂₃₄₅₆₇₈₉₊₋"
)


def is_han(cp):
    return any(start <= cp <= end for start, end in HAN_RANGES)


def gb2312_han():
    # GB 2312 rows 16-87 contain 3,755 level-one and 3,008 level-two characters.
    encoded = bytes(b for hi in range(0xB0, 0xF8) for lo in range(0xA1, 0xFF) for b in (hi, lo))
    chars = {ord(c) for c in encoded.decode("gb2312", errors="ignore") if is_han(ord(c))}
    if len(chars) != 6763:
        raise SystemExit("Unexpected GB 2312 character count")
    return chars


def icon_points(text):
    declarations = (PHOSPHOR / "src/variants/codepoints.rs").read_text(encoding="utf-8")
    codes = dict(re.findall(r'pub const ([A-Z0-9_]+): &str = "\\u\{([0-9A-Fa-f]+)\}";', declarations))
    names = set(re.findall(r"\b(?:ph|egui_phosphor::regular)::([A-Z][A-Z0-9_]*)", text))
    if not names or names - codes.keys():
        raise SystemExit(f"Check Phosphor imports and names: {sorted(names - codes.keys())}")
    return {int(codes[name], 16) for name in names}


def build(name, raw, digest, chars, license_file=None):
    if hashlib.sha256(raw).hexdigest() != digest:
        raise SystemExit(f"Unexpected {name} source. Check its license and hash before updating.")
    font = TTFont(BytesIO(raw), recalcTimestamp=False)
    options = subset.Options()
    options.drop_tables += ["TTFA", "FFTM", "vhea", "vmtx", "BASE"]
    options.hinting = name == "Mono"
    options.layout_features = ["kern", "liga", "locl"]
    # Keep Phosphor's Latin ligature inputs for skrifa's autohinter without
    # pulling every icon back in through its ligature. See egui-phosphor/subset.rs.
    if name == "Icons":
        chars = chars | set(range(97, 123)) | {ord("-")}
        options.layout_closure = False
    options.name_IDs += [13, 14]
    subsetter = subset.Subsetter(options=options)
    subsetter.populate(unicodes=chars & font.getBestCmap().keys())
    subsetter.subset(font)
    if name == "SC":
        instantiateVariableFont(font, {"wght": (400, 400, 600)}, inplace=True)
        # Keep every regular outline. Only store weight deltas for common Han,
        # Latin, numbers and punctuation. Glyph aliases can share a single outline.
        common = gb2312_han()
        variable = {glyph for cp, glyph in font.getBestCmap().items()
                    if cp in common or not is_han(cp)}
        variations = font["gvar"].variations
        for glyph in variations:
            if glyph not in variable:
                variations[glyph] = []
    family = f"Plant UI {name}"
    names = {1: family, 2: "Regular", 3: f"{family} subset", 4: f"{family} Regular",
             6: f"PlantUI-{name}", 16: family, 17: "Regular"}
    for record in font["name"].names:
        if record.nameID in names:
            record.string = names[record.nameID].encode(record.getEncoding())
    # Keep notices in the embedded fonts even when a server only includes WASM.
    if license_file:
        font["name"].setName((FONTS / license_file).read_text(encoding="utf-8"), 13, 3, 1, 1033)
    buf = BytesIO()
    font.save(buf)
    data = buf.getvalue()
    if name == "SC":
        return zstandard.ZstdCompressor(level=19, write_checksum=True).compress(data)
    return data


def check(name, data, required):
    raw = zstandard.ZstdDecompressor().decompress(data) if name == "SC" else data
    font = TTFont(BytesIO(raw))
    cmap = font.getBestCmap()
    missing = required - cmap.keys()
    if missing:
        raise SystemExit(f"{name} missing characters: {''.join(map(chr, sorted(missing)))}")
    if name == "SC":
        axis = font["fvar"].axes[0]
        if (axis.axisTag, axis.minValue, axis.defaultValue, axis.maxValue) != ("wght", 400, 400, 600):
            raise SystemExit("Expected a variable font covering 400 to 600")
        han = {cp for cp in cmap if is_han(cp)}
        if len(han) < 27900 or any(not font["glyf"][cmap[cp]].numberOfContours for cp in han):
            raise SystemExit("Expected at least 27,900 nonempty Han characters")
        if any(not font["gvar"].variations.get(cmap[cp]) for cp in gb2312_han()):
            raise SystemExit("Missing GB 2312 weight variations")
        print(f"Han: {len(han):,} regular, all 6,763 GB 2312 Han have variable weights")
    if name == "Icons":
        if "GSUB" not in font or any(not font["glyf"][cmap[cp]].numberOfContours for cp in required):
            raise SystemExit("Expected nonempty Phosphor icons and ligature hinting")
    if name == "Mono" and len({font["hmtx"][cmap[cp]][0] for cp in ASCII}) != 1:
        raise SystemExit("Expected equal advance widths for ASCII")
    if len(font["name"].getDebugName(13) or "") < 1000:
        raise SystemExit(f"{name} missing license text")
    print(f"Plant UI {name}: {len(cmap):,} mapped, {len(data):,} bytes")
    return set(cmap)


def source(path, url):
    if path:
        return path.read_bytes()
    with urlopen(url, timeout=90) as response:
        return response.read()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path)
    parser.add_argument("--mono-source", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    paths = list((ROOT / "crates").glob("*/src/**/*.rs")) + [ROOT / "web/public/index.html"]
    text = "\n".join(
        line for path in paths for line in path.read_text(encoding="utf-8").splitlines()
        if not line.lstrip().startswith("//")
    )
    required = {ord(c) for c in text + SYMBOLS if c.isprintable()}
    icons = icon_points(text)
    files = {key: FONTS / f"PlantUI-{key}.ttf" for key in ("Mono", "Icons")}
    files["SC"] = FONTS / "PlantUI-SC.ttf.zst"
    if args.check:
        data = {key: path.read_bytes() for key, path in files.items()}
    else:
        chars = required | {cp for lo, hi in TEXT_RANGES + HAN_RANGES for cp in range(lo, hi + 1)}
        mono_chars = required | ASCII | set(range(0xA0, 0x100)) | set(range(0x2000, 0x2300))
        data = {
            "SC": build("SC", source(args.source, SC_URL), SC_SHA256, chars, "OFL.txt"),
            "Mono": build("Mono", source(args.mono_source, MONO_URL), MONO_SHA256, mono_chars),
            "Icons": build("Icons", (PHOSPHOR / "res/Phosphor.ttf").read_bytes(),
                           PHOSPHOR_SHA256, icons, "Phosphor-LICENSE.txt"),
        }
    sc = check("SC", data["SC"], gb2312_han() | ASCII)
    check("Mono", data["Mono"], ASCII | (required - sc))
    check("Icons", data["Icons"], icons)
    size = sum(map(len, data.values()))
    print(f"Total embedded: {size:,} bytes")
    if size > 6_000_000:
        raise SystemExit(f"Web fonts exceed the 6 MB budget: {size:,} bytes")
    if not args.check:
        for key, path in files.items():
            path.write_bytes(data[key])


if __name__ == "__main__":
    main()
