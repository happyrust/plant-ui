"""Check the UI reference, page inventory and newly introduced literal styles."""
import argparse
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GUIDE = ROOT / "docs/ui"
SOURCES = ("crates/plant-ui/src", "crates/plant-ui-app/src")
ROLE_FILES = {
    "crates/plant-ui/src/style/tokens.rs",
    "crates/plant-ui/src/style/theme_tokens.rs",
}
ICON_FILE = "crates/plant-ui/src/style/widgets.rs"
RULES = {
    "F02 color": re.compile(
        r"\bColor32\s*::\s*(?:from_(?:rgb\w*|gray|black_alpha|white_alpha|additive\w*)"
        r"|(?!(?:TRANSPARENT|PLACEHOLDER)\b)[A-Z][A-Z_]+)\b"
    ),
    "F02 font": re.compile(
        r"\bFontId\s*::\s*(?:new|proportional|monospace)\b"
        r"|\.\s*size\s*\(\s*(?:[0-9]|d\.px\s*\(\s*[0-9])"
    ),
}


def documentation():
    errors = []
    for name, prefix, total in [
        ("foundations", "F", 3), ("components", "C", 10),
        ("interactions", "I", 3), ("acceptance", "T", 14),
        ("exceptions", "", 0), ("index", "", 0), ("inventory", "", 0),
    ]:
        path = GUIDE / (name + ".md")
        body = path.read_text(encoding="utf-8")
        for n in range(1, total + 1):
            key = f"{prefix}{n:02}"
            if not re.search(rf"^(?:### |[|]){key}(?: |[|])", body, re.M):
                errors.append(f"{path}: missing {key}")
        for link in re.findall(r"\]\(([^)]+)\)", body):
            if "://" not in link and not (GUIDE / link.split("#")[0]).exists():
                errors.append(f"{path}: broken link {link}")
        if name == "inventory":
            for release in range(45, 49):
                if not re.search(rf"^\|R{release}\|", body, re.M):
                    errors.append(f"Missing R{release} pages")
            for row in body.splitlines():
                if row.startswith("|R") and (
                    len(row.split("|")) != 9 or not re.search(r"\bT(?:0[1-9]|1[0-4])\b", row)
                ):
                    errors.append(f"Missing inventory field or acceptance case: {row}")
    template = (ROOT / ".github/pull_request_template.md").read_text(encoding="utf-8")
    if template.count("- [ ]") < 9:
        errors.append("Missing UI review checklist")
    return errors


def violations(path, number, line):
    if path in ROLE_FILES or not path.endswith(".rs"):
        return
    code = re.sub(r'"(?:[^"\\]|\\.)*"', '""', line).split("//", 1)[0]
    for name, pattern in RULES.items():
        if name == "F02 font" and path == ICON_FILE and re.fullmatch(
            r"\s*FontId::proportional\(d\.px\(15\.\)\),\s*", code
        ):
            continue
        if pattern.search(code):
            yield f"{path}:{number}: {name} — use Tokens / Font (docs/ui/foundations.md)"


def added_lines(diff):
    path = None
    number = None
    for line in diff.splitlines():
        if line.startswith("diff --git "):
            path = number = None
        elif number is None and line.startswith("+++ b/"):
            path = line[6:]
        elif line.startswith("@@ "):
            number = int(re.search(r"\+(\d+)", line).group(1))
        elif path and number is not None and line.startswith(("+", " ")):
            if line.startswith("+"):
                yield path, number, line[1:]
            number += 1


def git(*args):
    return subprocess.check_output(
        ["git", "-c", "core.quotepath=false", *args], cwd=ROOT, encoding="utf-8"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="Compare tracked files with a Git commit, including staged and local changes.")
    args = parser.parse_args()
    errors = documentation()
    if args.base:
        base = git("rev-parse", "--verify", "--end-of-options", args.base + "^{commit}").strip()
        changes = git("diff", "--no-ext-diff", "--no-color", "--no-textconv", "-U0",
                      "--diff-filter=ACMR", base, "--", *SOURCES)
        added = list(added_lines(changes))
        for path in git("ls-files", "--others", "--exclude-standard", "-z", "--", *SOURCES).split("\0"):
            if path.endswith(".rs"):
                added.extend((path, n, line) for n, line in enumerate(
                    (ROOT / path).read_text(encoding="utf-8").splitlines(), 1
                ))
        for item in added:
            errors.extend(violations(*item))
        print(f"UI styles: {len(added)} added lines checked against {base[:10]}")
    existing = sum(
        1 for source in SOURCES for path in (ROOT / source).rglob("*.rs")
        for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1)
        for _ in violations(path.relative_to(ROOT).as_posix(), n, line)
    )
    print(f"UI styles: {existing} matches in the whole tree (informational)")
    if errors:
        raise SystemExit("\n".join(errors))
    print("UI guidelines: 30 rules, inventory, links and review template checked")


if __name__ == "__main__":
    main()
