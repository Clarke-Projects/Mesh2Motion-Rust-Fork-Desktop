#!/usr/bin/env python3
"""Verify the standalone native release source, not a legacy WebView build."""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "crates"
ASSETS = ROOT / "native-assets"
ENTRY_POINTS = ("m2m-ui-gtk4", "mcp-server")
REQUIRED_CRATES = frozenset({
    "fbx-loader", "m2m-deform-physics", "m2m-document", "m2m-fbx-scene",
    "m2m-fbx-transfer", "m2m-glb", "m2m-glb-animation-export", "m2m-glb-scene",
    "m2m-numeric", "m2m-observation-geometry", "m2m-persistence", "m2m-remix",
    "m2m-retarget-map", "m2m-rig-catalog", "m2m-scene", "m2m-scene-render-plan",
    "m2m-skeleton-edit", "m2m-skin-core", "m2m-ui-gtk4", "mcp-server",
    "wgpu-renderer",
})
RETIRED_PATHS = (
    "mesh2motion-app", "src-tauri", ".nvmrc", "package.json", "package-lock.json", "node_modules", "crates/Cargo.toml", "crates/Cargo.lock",
    "crates/tauri.conf.json", "crates/build.rs", "crates/src",
    "crates/capabilities", "crates/m2m-wasm-core",
    "crates/m2m-wasm-digest", "crates/m2m-fbx-editor-projection",
    "scripts/install.sh", "scripts/build-desktop.sh",
    "scripts/build-desktop.ps1", "run-integration.sh", "run-staged.fish",
)


def host_target() -> str:
    output = subprocess.check_output(["rustc", "-vV"], text=True)
    return next(row.removeprefix("host: ") for row in output.splitlines()
                if row.startswith("host: "))


def check_layout() -> None:
    for relative in RETIRED_PATHS:
        path = ROOT / relative
        if path.exists() or path.is_symlink():
            raise ValueError(f"obsolete active runtime path: {relative}")
    for relative in ("assets/manifest.json", "animpreviews/animated-preview-manifest.json",
                     "variation-previews", "licenses/LICENSE-MIT.MD",
                     "licenses/LICENSE-CC0.MD"):
        if not (ASSETS / relative).exists():
            raise ValueError(f"missing native asset or license: {relative}")
    for item in ASSETS.rglob("*"):
        if item.is_file() and item.suffix.lower() in {".js", ".mjs", ".ts", ".html",
                                                     ".css", ".wasm"}:
            raise ValueError(f"legacy runtime payload in native assets: {item.relative_to(ROOT)}")


def check_graph(target: str) -> set[str]:
    local: set[str] = set()
    for entry in ENTRY_POINTS:
        manifest = NATIVE / entry / "Cargo.toml"
        payload = subprocess.check_output([
            "cargo", "metadata", "--locked", "--offline", "--format-version", "1",
            "--filter-platform", target, "--manifest-path", str(manifest),
        ], cwd=ROOT, text=True)
        graph = json.loads(payload)
        for package in graph["packages"]:
            name = package["name"]
            if any(part in name.lower() for part in ("tauri", "webkit", "javascriptcore")):
                raise ValueError(f"legacy runtime dependency in {entry}: {name}")
            if package["source"] is None:
                folder = Path(package["manifest_path"]).resolve().parent
                if folder.parent != NATIVE.resolve():
                    raise ValueError(f"unapproved local dependency in {entry}: {name}")
                local.add(folder.name)
        print(f"{entry}: {len(graph['packages'])} locked packages")
    if local != REQUIRED_CRATES:
        missing = sorted(REQUIRED_CRATES - local)
        unexpected = sorted(local - REQUIRED_CRATES)
        raise ValueError(f"review native local-crate inventory: missing={missing}, new={unexpected}")
    return local


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="cargo target; default is the installed rustc host")
    args = parser.parse_args()
    try:
        check_layout()
        crates = check_graph(args.target or host_target())
    except (OSError, ValueError, KeyError, StopIteration, subprocess.CalledProcessError) as error:
        print(f"Native source boundary failed: {error}", file=sys.stderr)
        return 1
    print(f"Standalone native source verified: {len(crates)} local Rust crates, no Tauri/WebView runtime.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
