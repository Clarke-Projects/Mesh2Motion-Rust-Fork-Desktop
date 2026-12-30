#!/usr/bin/env bash
# Actual standalone offscreen GPU only. No desktop host/MCP or compositor.
set -euo pipefail
[[ $# == 2 ]] || { echo "usage: $0 REVISION_STAMPED_EXAMPLE FRESH_REPORT_OUTPUT" >&2; exit 2; }
P="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
[[ "$P" == "$HOME/.cache/m2m-d1-source-time-be51be4/review" && ! -L "$P" ]]
rev=$(git -C "$P" rev-parse HEAD)
git -C "$P" diff --quiet "$rev" --
[[ -z $(git -C "$P" ls-files --others --exclude-standard -- crates tools) ]]
example=$(realpath -- "$1")
[[ -x "$example" && "$example" == "$HOME/.cache/m2m-webkit-recovery-20261226/cargo-target/release/examples/animated_source_world_diagnostic" ]]
parent=$(realpath -- "$(dirname "$2")")
[[ "$parent" == "$P/coordination/reports" && $(basename "$2") == actual-d1-native-source-clock-* && ! -e "$2" && ! -L "$2" ]]
O="$parent/$(basename "$2")"; mkdir -m 700 -- "$O"
Q=$(mktemp -d /tmp/m2m-d1-standalone.XXXXXXXX)
fingerprint() { systemctl --user show-environment | awk '/^(XDG_RUNTIME_DIR|WAYLAND_DISPLAY|DISPLAY|QT_ACCESSIBILITY|GTK_MODULES)=/' | LC_ALL=C sort; }
fingerprint > "$O/manager-before.txt"
finish() {
  result=$?
  trap - EXIT
  rm -rf -- "$Q"
  fingerprint > "$O/manager-after.txt"
  diff -u "$O/manager-before.txt" "$O/manager-after.txt" > "$O/manager-diff.log" || exit 1
  exit "$result"
}
trap finish EXIT
mkdir -m 700 "$Q"/{home,run,config,cache,data,state}
sha256sum -- "$example" > "$O/runtime-sha256.txt"
printf '%s\n' "$rev" > "$O/SOURCE_REVISION"
# The Rust example requires a genuinely empty output directory.
mkdir -m 700 "$O/pixels"
env -u DISPLAY -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS -u MESA_SHADER_CACHE_DIR \
  HOME="$Q/home" XDG_RUNTIME_DIR="$Q/run" XDG_CONFIG_HOME="$Q/config" XDG_CACHE_HOME="$Q/cache" XDG_DATA_HOME="$Q/data" XDG_STATE_HOME="$Q/state" \
  M2M_D1_EXPECTED_REVISION="$rev" M2M_D1_STANDALONE_OUTPUT="$O/pixels" M2M_D1_STANDALONE_POSE_SOURCE=native-source-clock \
  timeout 240s "$example" > "$O/vulkan.log" 2>&1
grep -q '^D1_NATIVE_SOURCE_CLOCK worlds=1046 ' "$O/vulkan.log"
grep -q '^D1_STANDALONE_RESULT pairs=216 different_pixels=0 max_channel_delta=0 ' "$O/vulkan.log"
PYTHONDONTWRITEBYTECODE=1 python3 -B "$P/tools/source-world-qa/verify-standalone-readback.py" "$O/pixels" "$rev" --native-source-clock > "$O/independent.log" 2>&1
grep -q '^D1_INDEPENDENT_RESULT ' "$O/independent.log"
echo "PASS standalone actual native source-clock Vulkan 216 frame pairs and independent raw IBM/camera/PNG validation"
