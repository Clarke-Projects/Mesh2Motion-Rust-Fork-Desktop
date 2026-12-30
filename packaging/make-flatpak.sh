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
mv -nT -- "$STAGE/$(basename "$OUT")" "$OUT"
[[ ! -e "$STAGE/$(basename "$OUT")" ]]
sha256sum "$OUT"
