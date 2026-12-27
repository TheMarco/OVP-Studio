"""Collect licenses for exactly the production dependencies of the desktop bundle."""
import json
from pathlib import Path
import sys

desktop = Path(__file__).resolve().parents[1] / "apps" / "desktop"
packages = json.loads((desktop / "package-lock.json").read_text(encoding="utf-8"))["packages"]
notices = []
for folder, row in sorted(packages.items()):
    if not folder or row.get("dev"):
        continue
    root = desktop / folder
    package = json.loads((root / "package.json").read_text(encoding="utf-8"))
    if package["version"] != row["version"]:
        raise ValueError(f"Install locked dependencies before packaging {folder}")
    licenses = [p for p in sorted(root.iterdir()) if p.is_file()
                and p.name.lower().startswith(("license", "licence", "copying", "notice"))]
    if not licenses:
        raise ValueError(f"Missing license for {folder}")
    name = f"{package['name']} {row['version']} ({package.get('license','see below')})"
    notices.extend([name, "=" * len(name), *(p.read_text(encoding="utf-8") for p in licenses)])
Path(sys.argv[1]).write_text("\n".join(notices), encoding="utf-8")
