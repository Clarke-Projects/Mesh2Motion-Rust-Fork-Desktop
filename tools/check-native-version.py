"""Check or synchronize native product version mirrors; VERSION is authority.

Run from any directory. --sync is explicit and writes only the four native Cargo
manifest/lock mirrors and native product-version mirror. Does not resolve,
upgrade or compile external dependencies or change legacy product versions.
"""

from __future__ import annotations

import argparse
import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[1]
AUTHORITY = ROOT / "VERSION"
PRODUCT_MIRROR = ROOT / "crates/m2m-ui-gtk4/data/product-version.txt"
GTK = "m2m-ui-gtk4"
MCP = "mesh2motion-rust-fork-desktop-mcp"
MANIFESTS = {
    "crates/m2m-ui-gtk4/Cargo.toml": GTK,
    "crates/mcp-server/Cargo.toml": MCP,
}
LOCKS = {
    "crates/m2m-ui-gtk4/Cargo.lock": {GTK, MCP},
    "crates/mcp-server/Cargo.lock": {MCP},
}
# Keep release identity to genuine SemVer (no leading zeros for numeric
# identifiers). Build metadata is separate from product release numbering.
VERSION_RE = re.compile(
    r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
)


def read_version() -> str:
    version = AUTHORITY.read_text(encoding="utf-8").strip()
    match = VERSION_RE.fullmatch(version)
    if not match or any(
        item.isdigit() and len(item) > 1 and item.startswith("0")
        for item in (match.group(4) or "").split(".")
    ):
        raise ValueError(f"{AUTHORITY.name}: invalid SemVer release identity")
    return version


def replace_package(text: str, package: str, version: str) -> str:
    pattern = re.compile(rf'(?m)^name = "{re.escape(package)}"\nversion = "[^"\n]+"$')
    result, count = pattern.subn(f'name = "{package}"\nversion = "{version}"', text)
    if count != 1:
        raise ValueError(f"Expected one exact local package version: {package}")
    return result


def expected_mirrors(version: str) -> dict[pathlib.Path, str]:
    mirrors = {PRODUCT_MIRROR: f"{version}\n"}
    for path, package in MANIFESTS.items():
        file = ROOT / path
        text = file.read_text(encoding="utf-8")
        if tomllib.loads(text)["package"]["name"] != package:
            raise ValueError(f"{path}: wrong package identity")
        mirrors[file] = replace_package(text, package, version)
    for path, packages in LOCKS.items():
        file = ROOT / path
        text = file.read_text(encoding="utf-8")
        inventory = tomllib.loads(text)["package"]
        for package in sorted(packages):
            matches = [row for row in inventory if row["name"] == package]
            if len(matches) != 1 or "source" in matches[0]:
                raise ValueError(f"{path}: not one unambiguous local {package} package")
            text = replace_package(text, package, version)
        mirrors[file] = text
    return mirrors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--sync", action="store_true", help="explicitly update mirrors from VERSION"
    )
    args = parser.parse_args()
    version = read_version()
    drift = []
    for path, expected in expected_mirrors(version).items():
        if not path.exists() or path.read_text(encoding="utf-8") != expected:
            drift.append(str(path.relative_to(ROOT)))
            if args.sync:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(expected, encoding="utf-8")
    if drift and not args.sync:
        print(
            "Native product version mirror mismatch: " + ", ".join(drift),
            file=sys.stderr,
        )
        return 1
    print(version)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError) as exc:
        print(str(exc), file=sys.stderr)
        raise SystemExit(1) from exc
