#!/usr/bin/env bash
# Offline AppImage development candidate; official tools must match reviewed pins.
set -euo pipefail
[[ $# == 4 ]] || { echo "usage: $0 VERIFIED_PREFIX PINNED_TOOL_DIR FRESH_WORK OUTPUT.AppImage" >&2; exit 64; }
PREFIX=$(realpath "$1"); TOOLS=$(realpath "$2"); WORK=$(realpath -m "$3"); OUT=$(realpath -m "$4")
SELF=$(cd "$(dirname "$0")" && pwd)
ID=io.github.clarke_projects.mesh2motion_rust_fork_desktop
GUI=mesh2motion-rust-fork-desktop
MCP=$GUI-mcp
[[ ! -e "$WORK" && ! -e "$OUT" && -d "$(dirname "$OUT")" ]]
python3 "$SELF/native-package.py" verify "$PREFIX"
# Exact reviewed official binaries; no latest fetch or trust in cached extraction.
(cd "$TOOLS"; sha256sum -c "$SELF/appimage-tools.sha256")
mkdir "$WORK"
APPDIR="$WORK/AppDir"
mkdir -p "$APPDIR/usr" "$WORK/linuxdeploy" "$WORK/appimagetool"
cp -a "$PREFIX/bin" "$PREFIX/share" "$APPDIR/usr/"
cp "$PREFIX/package-manifest.json" "$APPDIR/usr/share/mesh2motion/source-package-manifest.json"
(cd "$WORK/linuxdeploy"; "$TOOLS/linuxdeploy.AppImage" --appimage-extract >/dev/null)
(cd "$WORK/appimagetool"; "$TOOLS/appimagetool.AppImage" --appimage-extract >/dev/null)
# The official tool embeds its own exact type-2 runtime; after verification
# extract only the executable prefix up to the tool-reported SquashFS offset.
# No runtime fetch, arbitrary downloads, or unknown runtime substitution.
offset=$("$TOOLS/appimagetool.AppImage" --appimage-offset)
[[ "$offset" == 944632 ]]
head -c "$offset" "$TOOLS/appimagetool.AppImage" > "$WORK/runtime-x86_64"
echo '7eecb79ab37bfdea5f8d550cf03fe7b535f53ab358cc65afbaf56c25ff8cc72c  runtime-x86_64' | (cd "$WORK"; sha256sum -c -)
chmod 0755 "$WORK/runtime-x86_64"
# No strip pass: older tool binutils may corrupt modern RELR-bearing ELFs.
# Do not deploy host GPU driver/ICD objects or glibc.
export NO_STRIP=1
"$WORK/linuxdeploy/squashfs-root/AppRun" --appdir "$APPDIR" \
    --deploy-deps-only "$APPDIR/usr/bin/$GUI" --deploy-deps-only "$APPDIR/usr/bin/$MCP" \
    --desktop-file "$APPDIR/usr/share/applications/$ID.desktop" \
    --icon-file "$APPDIR/usr/share/icons/hicolor/512x512/apps/$ID.png" \
    --exclude-library 'libvulkan.so*' --exclude-library 'libGLX_mesa.so*' \
    --exclude-library 'libEGL_mesa.so*' --exclude-library 'libnvidia*' \
    --exclude-library 'libc.so*' --exclude-library 'ld-linux*'
# linuxdeploy may patch native RUNPATH. Keep the original binary identity in
# source-package-manifest; record final binary hashes in the final AppDir.
# linuxdeploy creates an AppRun symlink to the main ELF. Never follow it
# when writing the package launcher.
if [[ -L "$APPDIR/AppRun" ]]; then unlink "$APPDIR/AppRun"; fi
[[ ! -e "$APPDIR/AppRun" ]]
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
set -eu
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
unset M2M_UI_STATIC_ROOT M2M_MCP_SIDECAR_PATH
if [ "${1:-}" = --mcp ]; then
    shift
    exec "$HERE/usr/bin/mesh2motion-rust-fork-desktop-mcp" "$@"
fi
exec "$HERE/usr/bin/mesh2motion-rust-fork-desktop" "$@"
RUN
chmod 0755 "$APPDIR/AppRun"
# appimagetool normally adds this link at pack time. Materialize the exact
# root icon link before the closure manifest.
[[ -e "$APPDIR/$ID.png" ]]
[[ -e "$APPDIR/.DirIcon" || -L "$APPDIR/.DirIcon" ]] || ln -s "$ID.png" "$APPDIR/.DirIcon"
# The packer defaults to network URL validation. Validate exact metadata
# offline ourselves, then disable only its redundant network check.
appstreamcli validate --no-net "$APPDIR/usr/share/metainfo/$ID.metainfo.xml"
# Verify final AppDir and write closure manifest before packing.
python3 "$SELF/verify-appdir.py" "$APPDIR" "$PREFIX/package-manifest.json" "$WORK/appdir-manifest.json"
STAGE=$(mktemp -d "$(dirname "$OUT")/.m2m-appimage.XXXXXX")
trap 'rm -rf -- "$STAGE"' EXIT
ARCH=x86_64 "$WORK/appimagetool/squashfs-root/AppRun" --no-appstream --runtime-file "$WORK/runtime-x86_64" "$APPDIR" "$STAGE/$(basename "$OUT")"
test -s "$STAGE/$(basename "$OUT")"
chmod 0755 "$STAGE/$(basename "$OUT")"
mkdir "$WORK/reextract"
(cd "$WORK/reextract"; "$STAGE/$(basename "$OUT")" --appimage-extract >/dev/null)
python3 "$SELF/verify-appdir.py" "$WORK/reextract/squashfs-root" "$PREFIX/package-manifest.json" "$WORK/reextract-manifest.json"
cmp "$WORK/appdir-manifest.json" "$WORK/reextract-manifest.json"
"$STAGE/$(basename "$OUT")" --appimage-extract-and-run --version
"$STAGE/$(basename "$OUT")" --appimage-extract-and-run --mcp --version
mv -nT -- "$STAGE/$(basename "$OUT")" "$OUT"
[[ ! -e "$STAGE/$(basename "$OUT")" ]]
sha256sum "$OUT"
