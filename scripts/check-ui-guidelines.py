"""Check required UI documentation and review coverage without dependencies."""
from pathlib import Path
import re
import sys

root = Path(__file__).resolve().parents[1]
folder = root / "docs/ui"
errors = []
for name, prefix, total in [
    ("foundations", "F", 3), ("components", "C", 10),
    ("interactions", "I", 3), ("acceptance", "T", 14),
    ("exceptions", "", 0), ("index", "", 0),
]:
    path = folder / (name + ".md")
    body = path.read_text(encoding="utf-8")
    for n in range(1, total + 1):
        key = f"{prefix}{n:02}"
        if not re.search(rf"^(?:### |[|]){key}(?: |[|])", body, re.M):
            errors.append(f"{path}: missing {key}")
    for link in re.findall(r"\]\(([^)]+)\)", body):
        if "://" not in link and not (folder / link.split("#")[0]).exists():
            errors.append(f"{path}: broken link {link}")
template = (root / ".github/pull_request_template.md").read_text(encoding="utf-8")
if template.count("- [ ]") < 9:
    errors.append("Missing UI review checklist")
if errors:
    sys.exit(chr(10).join(errors))
print("UI guidelines: 30 rules and review template checked")
