#!/usr/bin/env bash
set -euo pipefail
[[ $# == 5 ]] || { echo "usage: $0 SOURCE SOURCE_MANIFEST SDK_WORK EXACT_RUST_TOOLCHAIN PROFILE" >&2; exit 64; }
SOURCE=$(realpath "$1"); MANIFEST=$(realpath "$2"); WORK=$(realpath "$3"); TOOLCHAIN=$(realpath "$4"); PROFILE=$5
SELF=$(cd "$(dirname "$0")" && pwd)
REG=$(realpath "${CARGO_HOME:-$HOME/.cargo}/registry")
[[ "$WORK" != "$SOURCE" && "$WORK" != "$SOURCE/"* ]]
[[ ! -e "$WORK/build-receipt.json" ]]
mkdir -p "$WORK/cargo-home"
[[ -e "$WORK/cargo-home/registry" ]] || ln -s "$REG" "$WORK/cargo-home/registry"
[[ $(realpath "$WORK/cargo-home/registry") == "$REG" ]]
flatpak run --unshare=network --command=sh \
  --filesystem="$TOOLCHAIN:ro" --filesystem="$REG:ro" \
  --filesystem="$SOURCE:ro" --filesystem="$SELF:ro" --filesystem="$MANIFEST:ro" \
  --filesystem="$WORK:rw" org.gnome.Sdk//50 -c '
    set -eu
    export PATH="$1/bin:$PATH" CARGO_HOME="$2/cargo-home" CARGO_NET_OFFLINE=true
    export CARGO_TARGET_DIR="$2/target" CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0
    export M2M_PACKAGE_BUILD_ENV=gnome-sdk-50
    export RUSTC="$1/bin/rustc"
    command -v cc
    pkg-config --modversion gtk4
    "$6/build-native.sh" "$3" "$4" "$2/target" "$2/build-receipt.json" "$5"
  ' sh "$TOOLCHAIN" "$WORK" "$SOURCE" "$MANIFEST" "$PROFILE" "$SELF"
