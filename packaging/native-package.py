#!/usr/bin/env python3
"""Stage and verify a source-bound, Rust/GTK only native package. No Git/network."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import stat
import subprocess
import tomllib
from pathlib import Path, PurePosixPath

STATIC = "native-assets"
APP_ID = "io.github.clarke_projects.mesh2motion_rust_fork_desktop"
GUI = "mesh2motion-rust-fork-desktop"
MCP = GUI + "-mcp"
CARGO_NOTICE_SOURCE = "docs/licenses/third-party-cargo"
CARGO_NOTICE_DEST = "share/licenses/" + APP_ID + "/third-party-cargo"
# Exact reviewed evidence input. Dependency updates require re-auditing and
# explicitly changing these pins, not silently regenerating notices at build.
CARGO_NOTICE_HEADERS = {
    "CARGO-LICENSE-INVENTORY.json": "d496d641fcfe274b1e6a2c4bb8372bf0db5cd13235ceafa0f527e6399696b7f7",
    "PACKAGE-DIRECTORIES.json": "94a7579942017052429851b8d220a0a74e0a837f6911ff999c65e98005d874d6",
    "README.txt": "dbfaa7fc4691e222a59eca123b4126db3c8b02379d2f7dace37a7f79650be362",
}
CARGO_NOTICE_LOCKS = {"gtk": "crates/m2m-ui-gtk4/Cargo.lock",
                      "mcp": "crates/mcp-server/Cargo.lock"}
FAMILIES = {
    "human",
    "fox",
    "bird",
    "dragon",
    "kaiju",
    "spider",
    "snake",
    "shark",
    "horse",
}
BRAND_DATA = {
    "images/workshop-logo.png",
    "images/workshop-rig-icons.svg",
    "images/mouse-left.svg",
    "images/mouse-middle.svg",
    "images/mouse-right.svg",
}


def safe_path(raw: str, suffix: str | None = None) -> PurePosixPath:
    p = PurePosixPath(raw)
    if (
        p.is_absolute()
        or raw != p.as_posix()
        or not p.parts
        or any(
            x in (".", "..") or not re.fullmatch(r"[a-zA-Z0-9._ -]+", x)
            for x in p.parts
        )
        or (suffix is not None and not raw.endswith(suffix))
    ):
        raise ValueError(f"Unadmitted package asset path: {raw!r}")
    return p


def read_doc(root: Path, path: str) -> dict:
    return json.loads(read_regular(root, path))


def native_closure(root: Path) -> tuple[set[str], dict[str, str]]:
    """Path derivation from exact tracked native catalog source, not a scan of all static."""
    manifest = read_doc(root, f"{STATIC}/assets/manifest.json")
    props = read_doc(root, f"{STATIC}/assets/props_manifest.json")
    settings = read_doc(root, "crates/m2m-rig-catalog/data/settings.json")
    previews = read_doc(
        root, f"{STATIC}/animpreviews/animated-preview-manifest.json"
    )
    if (
        manifest["version"] != 1
        or set(manifest["rigs"]) != FAMILIES
        or props["version"] != 1
    ):
        raise ValueError("Unexpected native catalog schema/families")
    paths = {
        "assets/manifest.json",
        "assets/props_manifest.json",
        "animpreviews/animated-preview-manifest.json",
    }
    hashes: dict[str, str] = {}

    def add(
        raw: str, *, suffix: str | None = None, hash_value: str | None = None
    ) -> None:
        p = str(safe_path(raw, suffix))
        paths.add(p)
        if hash_value is not None:
            if not re.fullmatch(r"[a-f0-9]{16}|[a-f0-9]{64}", hash_value):
                raise ValueError(f"Invalid source hash metadata: {p}")
            previous = hashes.setdefault(p, hash_value)
            if previous != hash_value:
                raise ValueError(f"Conflicting source hash metadata: {p}")

    for family, rig in manifest["rigs"].items():
        for row in [
            rig["model"],
            rig["skeleton"],
            *rig["variations"],
            *rig["animations"],
        ]:
            p = str(safe_path(row["file"], ".glb"))
            if not p.startswith(f"{family}/"):
                raise ValueError(f"Catalog model escapes family: {p}")
            add("assets/" + p, suffix=".glb", hash_value=row["hash"])
        for variant in rig["variations"]:
            add(f"variation-previews/{family}/{variant['name']}.png", suffix=".png")

    # Native catalog extension is exact and independently reviewed before shipping.
    local = root / "crates/m2m-rig-catalog/data/curated-humanoid-catalog.json"
    if local.is_file():
        doc = read_doc(root, str(local.relative_to(root)))
        if doc["schema"] != "m2m-curated-humanoid-catalog/v1":
            raise ValueError("unexpected local catalog schema")
        for row in doc["restored"]:
            item = row["manifest"]
            if item["name"] not in {"sintel", "bunny"} or item["name"] != row["settings"]["name"]:
                raise ValueError("unapproved restored variant")
            rel = str(safe_path(item["file"], ".glb"))
            if rel != f"human/variations/{item['name']}.glb":
                raise ValueError("restored model does not match exact public scope")
            add("assets/" + rel, hash_value=row["model_sha256"])
            add(f"variation-previews/human/{item['name']}.png", hash_value=row["preview_sha256"])

    for prop in props["props"]:
        model = str(safe_path(prop["file"], ".glb"))
        thumb = str(safe_path(prop["preview"]["file"], ".png"))
        if not model.startswith("props/") or not thumb.startswith("props/preview/"):
            raise ValueError("Unexpected prop path")
        add("assets/" + model, suffix=".glb", hash_value=prop["hash"])
        add("assets/" + thumb, suffix=".png", hash_value=prop["preview"]["hash"])

    if {r["manifest_key"] for r in settings["rigs"]} != FAMILIES:
        raise ValueError("Rig settings disagree with asset manifest")
    for row in settings["rigs"]:
        ref = str(safe_path(row["skeleton_template_image_url"], ".png"))
        if not ref.startswith("rig-reference/"):
            raise ValueError("Unexpected rig-reference path")
        add(ref)
    for row in settings["extra_reference_models"]:
        # This is product data: current Human (A-Pose) is catalogued under
        # test-files/, so excluding that whole directory would break Create.
        add(row["model_file"], suffix=".glb")

    # Exact native catalog-only additions (m2m-rig-catalog::bundled_native_catalog).
    add("assets/human/variations/mannequin-split-face.glb")
    add("variation-previews/human/mannequin-gold.png")

    rows = previews["rows"]
    if (
        previews["schema"] != "m2m-animated-preview-candidate/v1"
        or previews["full_inventory"] is not True
        or previews["source_count"] != 684
        or previews["converted_count"] != 684
        or len(rows) != 684
    ):
        raise ValueError(
            "Animated preview inventory is not the native 684-row contract"
        )
    seen: set[str] = set()
    for row in rows:
        rel = str(safe_path(row["output"], ".anim.webp"))
        if rel in seen:
            raise ValueError(f"Duplicate preview identity: {rel}")
        seen.add(rel)
        # Native poster.rs decodes WebP; catalog stores paired source and
        # poster names. Retain animated WebP for qualified future hover, but
        # MP4s are source/oracle data, never native runtime payload.
        add("animpreviews/" + rel, suffix=".anim.webp", hash_value=row["output_sha256"])
        add("animpreviews/" + rel.removesuffix(".anim.webp") + ".webp", suffix=".webp")
    paths.update(BRAND_DATA)
    return paths, hashes



def read_regular(root: Path, rel: str) -> bytes:
    src = root.joinpath(*safe_path(rel).parts)
    if src.resolve(strict=True) != src or not stat.S_ISREG(src.lstat().st_mode):
        raise ValueError(f"unapproved source path {rel!r}")
    return src.read_bytes()


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def inventory(root: Path) -> dict[str, str]:
    result = {}
    for directory, dirs, names in os.walk(root, followlinks=False):
        folder = Path(directory)
        dirs.sort()
        if folder == root and ".git" in dirs:
            dirs.remove(".git")
        for d in dirs:
            if d in {".git", "target", "node_modules", "__pycache__", ".pytest_cache", ".ruff_cache"}:
                raise ValueError(f"non-release source directory: {folder / d}")
            if (folder / d).is_symlink():
                raise ValueError(f"symlink in immutable source: {folder / d}")
        for name in sorted(names):
            # A Git worktree metadata file (not source data) is the only file
            # skipped at the root. The caller must supply a clean source tree.
            if folder == root and name == ".git":
                continue
            item = folder / name
            if item.is_symlink() or not stat.S_ISREG(item.lstat().st_mode):
                raise ValueError(f"nonregular file: {item}")
            result[item.relative_to(root).as_posix()] = sha(item.read_bytes())
    return result


def write_json(path: Path, data: object) -> None:
    with path.open("x", encoding="utf-8") as f:
        json.dump(data, f, sort_keys=True, indent=2)
        f.write("\n")


def write_file(root: Path, rel: str, data: bytes, mode: int = 0o644) -> None:
    target = root.joinpath(*safe_path(rel).parts)
    target.parent.mkdir(parents=True, exist_ok=True)
    with target.open("xb") as f:
        f.write(data)
    target.chmod(mode)


def verify_source(root: Path, manifest_file: Path) -> dict:
    manifest = json.loads(manifest_file.read_bytes())
    if manifest["schema"] != "m2m-public-native-source/v1" or manifest["files"] != inventory(root):
        raise ValueError("source tree differs from immutable manifest")
    version = read_regular(root, "VERSION").decode().strip()
    if manifest["version"] != version or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?", version):
        raise ValueError("invalid version identity")
    return manifest


def cargo_notice_payload(root: Path, tree: str, *, check_locks: bool) -> dict[str, bytes]:
    """Fail closed on stale, incomplete or unreviewed notice evidence."""
    records = {name: read_regular(root, f"{tree}/{name}")
               for name in CARGO_NOTICE_HEADERS}
    if any(sha(records[name]) != pin for name, pin in CARGO_NOTICE_HEADERS.items()):
        raise ValueError("Cargo notice evidence header differs from reviewed pin")
    evidence = json.loads(records["CARGO-LICENSE-INVENTORY.json"])
    directories = json.loads(records["PACKAGE-DIRECTORIES.json"])
    if (evidence["schema"] != "m2m-native-cargo-notice-evidence/v1"
            or evidence["missing_notices"]
            or len(evidence["packages"]) != evidence["registry_packages"]):
        raise ValueError("Cargo notice evidence incomplete")
    locks = {}
    if check_locks:
        for lane, path in CARGO_NOTICE_LOCKS.items():
            raw = read_regular(root, path)
            if sha(raw) != evidence["source_locks"][lane]["lock_sha256"]:
                raise ValueError("Cargo lock changed; refresh reviewed notices: " + lane)
            locks[lane] = {(row["name"], row["version"], row.get("source"), row.get("checksum"))
                           for row in tomllib.loads(raw.decode())["package"]}
    seen = set()
    for row in evidence["packages"]:
        name = f'{row["package"]}-{row["version"]}'
        folder = name.replace("+", "--build--")
        if (name in seen or directories.get(name) != folder
                or not row["archive_sha256_verified"] or not row["notice_files"]
                or not row["lanes"]):
            raise ValueError("Invalid reviewed Cargo notice release: " + name)
        seen.add(name)
        if check_locks:
            identity = (row["package"], row["version"], row["registry"], row["checksum"])
            for lane in row["lanes"]:
                if lane not in locks or identity not in locks[lane]:
                    raise ValueError("Cargo notice release not in exact lock: " + name)
        for notice in row["notice_files"]:
            rel = folder + "/" + notice["path"]
            data = read_regular(root, f"{tree}/{rel}")
            if (rel in records or len(data) != notice["bytes"]
                    or sha(data) != notice["sha256"]):
                raise ValueError("Cargo notice changed or duplicated: " + rel)
            records[rel] = data
    if set(directories) != seen or len(set(directories.values())) != len(seen):
        raise ValueError("Unexpected Cargo notice directory map")
    actual = inventory(root / tree)
    if actual != {name: sha(data) for name, data in records.items()}:
        raise ValueError("Cargo notice tree has missing or unreviewed files")
    return records


def payload(root: Path) -> dict[str, bytes]:
    paths, hashes = native_closure(root)
    out = {}
    for path in sorted(paths):
        source = read_regular(root, f"{STATIC}/{path}")
        digest = sha(source)
        if path in hashes and not digest.startswith(hashes[path]):
            raise ValueError(f"catalog bytes changed: {path}")
        out["share/mesh2motion/" + path] = source
    for name in ("LICENSE", "NOTICE.md",
                 "native-assets/licenses/LICENSE-MIT.MD", "native-assets/licenses/LICENSE-CC0.MD",
                 "docs/licenses/ASSET-PROVENANCE.json", "docs/licenses/ASSET-PROVENANCE.md",
                 "docs/licenses/PUBLIC-CURATED-ASSET-LICENSES.md",
                 "docs/licenses/MESH2MOTION-ASSETS-CC0-LICENSE.txt",
                 "docs/licenses/QUATERNIUS-CC0-LICENSE.txt",
                 "docs/licenses/MESHOPTIMIZER-MIT-LICENSE.md",
                 "docs/licenses/RUST-STD-APACHE-2.0.txt", "docs/licenses/RUST-STD-MIT.txt",
                 "docs/licenses/RUST-STD-COPYRIGHT-library.html",
                 "crates/m2m-deform-physics/third_party/tiny_nedo/LICENSE",
                 "crates/m2m-deform-physics/third_party/tiny_nedo/NOTICE"):
        # Retain exact relative notice paths and license content. No copying
        # whole source directories/private test assets.
        out["share/licenses/" + APP_ID + "/" + name] = read_regular(root, name)
    # Publication stage may supply exact CC-BY text/attribution supplement.
    for name in ("CC-BY-4.0.txt", "PUBLIC-CURATED-MODELS.md", "CURATED-MODELS-CC-BY-4.0.md"):
        path = "docs/licenses/" + name
        if (root / path).exists():
            out["share/licenses/" + APP_ID + "/" + path] = read_regular(root, path)
    for name, content in cargo_notice_payload(root, CARGO_NOTICE_SOURCE, check_locks=True).items():
        out[f"{CARGO_NOTICE_DEST}/{name}"] = content
    desktop = read_regular(root, APP_ID + ".desktop")
    text = desktop.decode()
    if f"Exec={GUI}\n" not in text or f"Icon={APP_ID}\n" not in text:
        raise ValueError("desktop entry is not relocatable")
    out[f"share/applications/{APP_ID}.desktop"] = desktop
    # All runtime asset paths above come only from the reviewed native
    # catalog closure. Additional files are never copied by filename scan.
    return out


def stage(args: argparse.Namespace) -> None:
    root = args.source.resolve()
    manifest = verify_source(root, args.source_manifest)
    receipt = json.loads(args.build_receipt.read_bytes())
    if (receipt["schema"] != "m2m-native-build-receipt/v1"
            or receipt["source_manifest_sha256"] != sha(args.source_manifest.read_bytes())
            or receipt["version"] != manifest["version"]):
        raise ValueError("binary build provenance does not match source")
    prefix = args.destination.resolve()
    if prefix.exists():
        raise ValueError("destination already exists; no overwrite")
    data = payload(root)
    for logical, path in ((GUI, args.gui), (MCP, args.mcp)):
        data[f"bin/{logical}"] = path.read_bytes()
        if sha(data[f"bin/{logical}"]) != receipt["binary_sha256"][logical]:
            raise ValueError("binary bytes differ from receipt")
        if not data[f"bin/{logical}"].startswith(b"\x7fELF"):
            raise ValueError("native binary must be ELF")
        version = subprocess.check_output([str(path.resolve()), "--version"], text=True).strip()
        if not version.endswith(" " + manifest["version"]):
            raise ValueError(f"wrong binary version: {logical}")
    from io import BytesIO

    from PIL import Image
    icon = Image.open(BytesIO(read_regular(root, "app-icon.png"))).convert("RGBA")
    if icon.width != icon.height:
        raise ValueError("app icon must be square")
    for size in (128, 256, 512):
        buf = BytesIO()
        icon.resize((size, size), Image.Resampling.LANCZOS).save(buf, format="PNG")
        data[f"share/icons/hicolor/{size}x{size}/apps/{APP_ID}.png"] = buf.getvalue()
    metadata = args.metainfo.read_bytes()
    if f"<id>{APP_ID}</id>" not in metadata.decode():
        raise ValueError("metainfo identity mismatch")
    data[f"share/metainfo/{APP_ID}.metainfo.xml"] = metadata
    prefix.mkdir()
    for rel, content in data.items():
        write_file(prefix, rel, content, 0o755 if rel.startswith("bin/") else 0o644)
    meta = {"schema": "m2m-native-package/v1", "version": manifest["version"],
            "source_manifest_sha256": sha(args.source_manifest.read_bytes()),
            "build_receipt": receipt,
            "files": {name: {"sha256": sha(content), "bytes": len(content)}
                      for name, content in sorted(data.items())}}
    write_json(prefix / "package-manifest.json", meta)
    verify_prefix(prefix)


def verify_prefix(prefix: Path) -> None:
    # Both binary package routes call this validator before deployment. An
    # internally consistent but license-stripped package manifest is refused.
    cargo_notice_payload(prefix, CARGO_NOTICE_DEST, check_locks=False)
    meta = json.loads(read_regular(prefix, "package-manifest.json"))
    observed = inventory(prefix)
    expected = {name: info["sha256"] for name, info in meta["files"].items()}
    observed.pop("package-manifest.json")
    if observed != expected:
        raise ValueError("package differs from manifest")
    if {name for name in observed if name.startswith("bin/")} != {f"bin/{GUI}", f"bin/{MCP}"}:
        raise ValueError("unexpected executable inventory")
    for name in expected:
        if len(read_regular(prefix, name)) != meta["files"][name]["bytes"]:
            raise ValueError("package size mismatch")
    print(f"Verified {len(expected)} packaged files; version {meta['version']}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    freeze = sub.add_parser("freeze-source")
    freeze.add_argument("source", type=Path)
    freeze.add_argument("destination", type=Path)
    source_check = sub.add_parser("verify-source")
    source_check.add_argument("source", type=Path)
    source_check.add_argument("source_manifest", type=Path)
    closure = sub.add_parser("check-assets")
    closure.add_argument("source", type=Path)
    st = sub.add_parser("stage")
    for arg in ("source", "source_manifest", "build_receipt", "gui", "mcp", "metainfo", "destination"):
        st.add_argument(arg, type=Path)
    verify = sub.add_parser("verify")
    verify.add_argument("prefix", type=Path)
    args = parser.parse_args()
    if args.action == "freeze-source":
        root = args.source.resolve()
        cargo_notice_payload(root, CARGO_NOTICE_SOURCE, check_locks=True)
        write_json(args.destination, {"schema":"m2m-public-native-source/v1",
                   "version": read_regular(root,"VERSION").decode().strip(), "files":inventory(root)})
    elif args.action == "verify-source":
        verify_source(args.source.resolve(), args.source_manifest)
        print("Verified exact native source")
    elif args.action == "check-assets":
        paths, hashes = native_closure(args.source.resolve())
        root = args.source.resolve()
        for path in sorted(paths):
            value = sha(read_regular(root, f"{STATIC}/{path}"))
            if path in hashes and not value.startswith(hashes[path]):
                raise ValueError(f"catalog bytes changed: {path}")
        print(f"Verified {len(paths)} exact native asset paths ({len(hashes)} source hash pins).")
    elif args.action == "stage":
        stage(args)
    else:
        verify_prefix(args.prefix.resolve())


if __name__ == "__main__":
    main()
