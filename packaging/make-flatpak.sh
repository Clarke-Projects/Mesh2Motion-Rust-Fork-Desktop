#!/usr/bin/env bash
# Package the binaries built inside GNOME SDK, never a host ABI binary.
set -euo pipefail
[[ $# == 3 ]] || { echo "usage: $0 VERIFIED_PREFIX FRESH_WORK OUTPUT.flatpak" >&2; exit 64; }
PREFIX=$(realpath "$1"); WORK=$(realpath -m "$2"); OUT=$(realpath -m "$3")
SELF=$(cd "$(dirname "$0")" && pwd)
ID=io.github.clarke_projects.mesh2motion_rust_fork_desktop
[[ ! -e "$WORK" && ! -e "$OUT" && -d "$(dirname "$OUT")" ]]
python3 "$SELF/native-package.py" verify "$PREFIX"
python3 - "$PREFIX/package-manifest.json" <<'PY'
from pathlib import Path
import json,sys
m=json.loads(Path(sys.argv[1]).read_text())
r=m["build_receipt"]
if r.get("build_environment")!="gnome-sdk-50" or not r.get("sdk_flatpak_info_sha256"):
    raise SystemExit("refusing non-SDK build receipt for Flatpak")
PY
mkdir "$WORK"
cp -a "$PREFIX" "$WORK/files"
cp "$SELF/$ID.yml" "$WORK/$ID.yml"
cd "$WORK"
flatpak-builder --disable-download --disable-updates --repo="$WORK/repo" "$WORK/build" "$WORK/$ID.yml"
STAGE=$(mktemp -d "$(dirname "$OUT")/.m2m-flatpak.XXXXXX")
trap 'rm -rf -- "$STAGE"' EXIT
flatpak build-bundle "$WORK/repo" "$STAGE/$(basename "$OUT")" "$ID" master
[[ -s "$STAGE/$(basename "$OUT")" ]]
# Check the actual finished bundle, not just its build directory.
ostree --repo="$WORK/verify-repo" init --mode=archive
flatpak build-import-bundle "$WORK/verify-repo" "$STAGE/$(basename "$OUT")"
ostree --repo="$WORK/verify-repo" checkout -U "app/$ID/x86_64/master" "$WORK/verified"
python3 - "$PREFIX" "$WORK/verified" <<'PY_VERIFY'
import hashlib,json,stat,sys
from pathlib import Path
prefix,root=map(Path,sys.argv[1:])
manifest=json.loads((prefix/"package-manifest.json").read_text())
destination=root/"files"
if (destination/"share/mesh2motion/package-manifest.json").read_bytes() != (prefix/"package-manifest.json").read_bytes():
    raise ValueError("Flatpak base package manifest changed")
expected={name for name in manifest["files"] if name.startswith("share/mesh2motion/")}
actual={p.relative_to(destination).as_posix() for p in (destination/"share/mesh2motion").rglob("*") if p.is_file()}
if actual-{"share/mesh2motion/package-manifest.json"} != expected:
    raise ValueError("Flatpak runtime asset inventory changed")
for name,row in manifest["files"].items():
    path=destination/name
    mode=path.lstat().st_mode
    if not stat.S_ISREG(mode) or path.is_symlink() or mode & (stat.S_ISUID|stat.S_ISGID):
        raise ValueError(f"unsafe Flatpak payload: {name}")
    if hashlib.sha256(path.read_bytes()).hexdigest()!=row["sha256"] or path.stat().st_size!=row["bytes"]:
        raise ValueError(f"Flatpak payload changed: {name}")
metadata=(root/"metadata").read_text()
if any(x in metadata for x in ("shared=network;", "filesystems=home;", "filesystems=host;")):
    raise ValueError("unexpected Flatpak default permissions")
print(f"Verified independently extracted Flatpak {len(manifest['files'])} exact files")
PY_VERIFY

mv -nT -- "$STAGE/$(basename "$OUT")" "$OUT"
[[ ! -e "$STAGE/$(basename "$OUT")" ]]
sha256sum "$OUT"
