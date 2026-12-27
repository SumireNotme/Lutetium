"""Build notices from exactly the Windows workspace dependency tree (Python 3.11+)."""
import json
from pathlib import Path
import subprocess
import sys

target = "x86_64-pc-windows-msvc"


def cargo(*args):
    return subprocess.check_output(["cargo", *args], encoding="utf-8")


tree = cargo("tree", "--workspace", "--locked", "--target", target, "--edges", "normal,build",
             "--prefix", "none", "--format", "{p}|{l}")
metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                            "--filter-platform", target))
active = {tuple(line.split("|")[0].split()[:2]) for line in tree.splitlines() if "|" in line}
packages = [p for p in metadata["packages"] if p["source"] and (p["name"], "v"+p["version"]) in active]
assert len(packages) + 3 == len(active)
approved = {"Apache-2.0", "MIT", "Zlib", "BSD-2-Clause", "BSD-3-Clause", "Unicode-3.0", "0BSD",
            "BSL-1.0", "CC0-1.0", "Unlicense"}
blocks = {}
lines = ["Lutetium 1.0.0 | Third-party software", "",
         "Windows x64. Includes build dependencies. Original license expressions follow.",
         "Slint components use GPL-3.0-only where offered. See LICENSE.txt.",
         "Where alternatives are offered, Apache-2.0 is selected if available, otherwise MIT.",
         "All conjunctive terms apply. Source URLs refer to immutable package versions.", ""]
for p in sorted(packages, key=lambda x: (x["name"], x["version"])):
    name, version, license_id = p["name"], p["version"], p["license"]
    tag = f"{name} {version}"
    if license_id.startswith("GPL-3.0-only OR LicenseRef-Slint-"):
        assert name.startswith(("slint", "i-slint-"))
    else:
        parts = license_id.replace("/", " OR ").replace("(", "").replace(")", "").split()
        if not set(parts) <= approved | {"AND", "OR"}:
            sys.exit("Review license for " + tag)
    lines += [f"{tag} | {license_id}", f"https://crates.io/crates/{name}/{version}"]
    folder = Path(p["manifest_path"]).parent
    files = sorted(x for x in folder.iterdir() if x.is_file()
                   and x.name.lower().startswith(("license", "copying", "notice", "copyright")))
    if name == "taffy":
        files.append(Path("docs/licenses/taffy-MIT.txt"))
    if not files and not any(x in license_id for x in ["Apache-2.0", "GPL-3.0-only", "BSL-1.0"]):
        sys.exit("Missing notice: " + tag)
    for f in files:
        text = f.read_text(encoding="utf-8-sig").strip()
        if text:
            blocks.setdefault(text, []).append(tag)
lines += ["", "Common and package-specific license texts and notices",
          "Apache License 2.0 applies to all packages selecting Apache-2.0, including those",
          "without a separate file. Boost Software License 1.0 applies to both error-code and clipboard-win."]
for text, tags in blocks.items():
    lines += ["", "-" * 70, ", ".join(tags), "", text]
result = "\n".join(lines)
assert "Boost Software License" in result and "Apache License" in result
Path(sys.argv[1]).write_text(result + "\n", encoding="utf-8")
print(f"Reviewed expressions for {len(packages)} external Windows packages, {len(blocks)} unique notices.")

