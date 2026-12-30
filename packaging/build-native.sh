#!/usr/bin/env bash
# Run only within the project's normal guarded build process. No install or Git.
set -euo pipefail
[[ $# == 5 ]] || { echo "usage: $0 SOURCE SOURCE_MANIFEST TARGET RECEIPT PROFILE(debug|release)" >&2; exit 64; }
SOURCE=$(realpath "$1"); MANIFEST=$(realpath "$2"); TARGET=$(realpath -m "$3"); RECEIPT=$(realpath -m "$4"); PROFILE=$5
SELF=$(cd "$(dirname "$0")" && pwd)
[[ "$TARGET" != "$SOURCE" && "$TARGET" != "$SOURCE/"* && "$RECEIPT" != "$SOURCE/"* ]]
[[ ! -e "$RECEIPT" && "$PROFILE" =~ ^(debug|release)$ ]]
python3 "$SOURCE/tools/check-native-version.py"
python3 "$SOURCE/tools/check-native-source-boundary.py"
python3 "$SELF/native-package.py" verify-source "$SOURCE" "$MANIFEST"
export M2M_UI_REVISION="source-manifest-sha256:$(sha256sum "$MANIFEST" | cut -d" " -f1)"
export CARGO_TARGET_DIR="$TARGET" CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0
# Use one encoded argument per remap, including paths containing spaces.
# Release binaries must not expose the builder's absolute project paths.
# Cargo passes registry source filenames through the logical Cargo-home
# symlink, not only its canonical target. Remap both lexical identities.
REG_LOGICAL="${CARGO_HOME:-$HOME/.cargo}/registry"
REG=$(realpath "$REG_LOGICAL")
export CARGO_ENCODED_RUSTFLAGS="$(printf '%s\037%s\037%s\037%s\037%s' "--remap-path-prefix=$HOME=/home/build" "--remap-path-prefix=$SOURCE=/usr/src/mesh2motion" "--remap-path-prefix=$TARGET=/build/target" "--remap-path-prefix=$REG=/cargo/registry" "--remap-path-prefix=$REG_LOGICAL=/cargo/registry")"
unset RUSTFLAGS
args=(--locked --offline --jobs 1)
[[ "$PROFILE" == debug ]] || args+=(--release)
cargo build "${args[@]}" --manifest-path "$SOURCE/crates/m2m-ui-gtk4/Cargo.toml" --bin m2m-ui-gtk4
cargo build "${args[@]}" --manifest-path "$SOURCE/crates/mcp-server/Cargo.toml" --bin mesh2motion-rust-fork-desktop-mcp
python3 "$SELF/native-package.py" verify-source "$SOURCE" "$MANIFEST"
python3 - "$SOURCE" "$MANIFEST" "$TARGET/$PROFILE" "$RECEIPT" "$PROFILE" <<'PY'
import hashlib,json,os,platform,subprocess,sys
from pathlib import Path
src, manifest, directory, output, profile=map(Path,sys.argv[1:])
sha=lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
files={"mesh2motion-rust-fork-desktop":directory/"m2m-ui-gtk4", "mesh2motion-rust-fork-desktop-mcp":directory/"mesh2motion-rust-fork-desktop-mcp"}
value={"schema":"m2m-native-build-receipt/v1","version":(src/"VERSION").read_text().strip(),
       "source_manifest_sha256":sha(manifest), "binary_sha256":{n:sha(p) for n,p in files.items()},
       "profile":str(profile), "architecture":platform.machine(),
       "rustc":subprocess.check_output(["rustc","-vV"],text=True),
       "build_environment":os.environ.get("M2M_PACKAGE_BUILD_ENV","host"),
       "glibc":subprocess.check_output(["getconf","GNU_LIBC_VERSION"],text=True).strip(),
       "gtk":subprocess.check_output(["pkg-config","--modversion","gtk4"],text=True).strip()}
if value["build_environment"]=="gnome-sdk-50":
    marker=Path("/.flatpak-info").read_text()
    if "org.gnome.Sdk" not in marker or "/50" not in marker:
        raise ValueError("actual SDK build identity not established")
    value["sdk_flatpak_info_sha256"]=hashlib.sha256(marker.encode()).hexdigest()
with output.open("x") as f: json.dump(value,f,sort_keys=True,indent=2); f.write("\n")
PY
