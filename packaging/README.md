# Native release engineering

These recipes produce native Rust/GTK4 development candidates. No WebKit,
Tauri, Node runtime or historical frontend is required. The source version is
the root `VERSION` (currently `0.2.0-dev.1`); the two Cargo package versions,
lock entries and native version mirror must agree. First independently
qualified release could be `0.2.0-alpha.1`. A development build is not a
stable release or evidence of complete application parity.

## Source and build

Use a clean reviewed checkout/snapshot; run native source and version guards,
all applicable Rust tests, strict Clippy and actual GTK/MCP smoke tests before
publishing. The packager freezes every source file (except root Git metadata);
unknown tracked/untracked files, private assets and caches must be excluded
by the source review **before** freezing. The source fingerprint is the
SHA-256 of the canonical source manifest; package builds remap absolute builder/source/target/registry paths and require a final binary privacy scan before release; it is recorded in the GUI build
revision label and build receipt. Pass exact paths, use a fresh output outside
the checkout, and run expensive steps under the normal resource guard.

```sh
SRC=/path/to/clean/native-source
A="$SRC/packaging"
W=/path/to/fresh/external-work
mkdir "$W"
python3 "$A/native-package.py" freeze-source "$SRC" "$W/source-manifest.json"
python3 "$A/native-package.py" check-assets "$SRC"
python3 "$A/test-native-package.py"
"$A/build-native.sh" "$SRC" "$W/source-manifest.json" "$W/host-target" "$W/host-build.json" release
```

This host build is for native qualification. Do not silently substitute it
for a Flatpak SDK or older ABI build. The SDK route below uses the official
Rust toolchain and exact Cargo registry already available to the builder;
it never downloads dependencies or modifies global settings.

```sh
mkdir "$W/sdk"
"$A/build-in-sdk.sh" "$SRC" "$W/source-manifest.json" "$W/sdk" \
  "$HOME/.rustup/toolchains/stable-x86_64-unknown-linux-gnu" release
PROFILE=release
python3 "$A/native-package.py" stage "$SRC" "$W/source-manifest.json" \
  "$W/sdk/build-receipt.json" "$W/sdk/target/$PROFILE/m2m-ui-gtk4" \
  "$W/sdk/target/$PROFILE/mesh2motion-rust-fork-desktop-mcp" \
  "$A/io.github.clarke_projects.mesh2motion_rust_fork_desktop.metainfo.xml" \
  "$W/native-prefix"
python3 "$A/native-package.py" verify "$W/native-prefix"
```

GNOME SDK 50, official Rust 1.99.1, Cargo 1.99.1, GTK 4.22.5 and glibc
2.42 were independently observed through the actual sandbox with no SDK
install or network. Both locked offline dependency graphs were read (GTK
169 packages and MCP 151); this establishes build feasibility, not a passed
full build. If the future SDK has expired or any toolchain/registry dependency
is missing, stop and qualify an updated pinned builder. A dev/debug profile
can be used for bounded local testing, but should not be called a qualified
release. Pillow is required only on the staging host for deterministic PNG
icon resizing; the SDK build itself does not use it.

The asset closure is derived from the exact game-independent native rig,
clip, prop, preview and curated catalog manifests. It includes the retained
Sintel and Bunny model/preview hashes and licenses/attributions; excludes
unreviewed or owner-private content and test fixtures not actually referenced
by the application. No arbitrary entire-source/static copy. A package
manifest records every file, SHA-256, byte count and matched pair of ELF
binaries. Product identity is `io.github.clarke_projects.mesh2motion_rust_fork_desktop`.
GTK, desktop entry, icon and AppStream IDs agree. Assets and MCP resolve
relative to the installed native executable with no developer environment
variables required.

## Exact app Cargo dependency notices

`docs/licenses/third-party-cargo/` contains the pinned exact third-party
app notice payload: 233 registry releases, 421 original license/notice
files and the three inventory/directory/readme files (424 files total).
The two target-filtered Linux SDK normal + build dependency graphs are
included conservatively (including proc macros/build-only packages), not
a symbol-level linked-object analysis; dev-only and other-platform
dependencies are not part of this app-payload closure. Archive hashes
are the exact checksums in each Cargo.lock; inventory records package
identity, license options, original notice SHA/size, upstream repository
and exact VCS/source URL where available. Original license/copyright
attribution remains untouched; supplementary same-commit source notices
are identified explicitly.

The source freeze and staging validate both exact locks and all notice
files against the reviewed pins; both package formats reject a
license-stripped or modified prefix even if its own manifest agrees.
Notice bytes are inside the source manifest and staged into
`share/licenses/<app-id>/third-party-cargo/`. Review and refresh closure
and explicit pins whenever either dependency lock changes. To independently
compare the graph, capture actual SDK metadata privately (do not commit
JSON containing build paths):

```sh
cargo metadata --manifest-path crates/m2m-ui-gtk4/Cargo.toml --locked --offline \
  --format-version 1 --filter-platform x86_64-unknown-linux-gnu > "$W/gtk-metadata.json"
cargo metadata --manifest-path crates/mcp-server/Cargo.toml --locked --offline \
  --format-version 1 --filter-platform x86_64-unknown-linux-gnu > "$W/mcp-metadata.json"
python3 packaging/audit-cargo-notice-closure.py "$SRC" "$W/gtk-metadata.json" "$W/mcp-metadata.json"
# Optional independent pinned archive replay (no extraction, network or compile):
python3 packaging/audit-cargo-notice-closure.py "$SRC" "$W/gtk-metadata.json" "$W/mcp-metadata.json" \
  --crate-cache /path/to/registry/cache/index-directory
```

This notice closure covers the application's Rust dependencies only.
Flatpak's separately distributed GNOME Platform and AppImage's bundled
SDK libraries/static runtime have distinct obligations; do not treat
this app notice gate as their corresponding-source/relink clearance.

## Flatpak (local bundle, not Flathub)

```sh
"$A/make-flatpak.sh" "$W/native-prefix" "$W/flatpak-work" \
    "$W/Mesh2Motion-Rust-Fork-Desktop-$(cat "$SRC/VERSION")-x86_64.flatpak"
```

Requires existing GNOME Platform/SDK 50, Flatpak and flatpak-builder.
It refuses a non-SDK build receipt, builds a new local OSTree repo without
downloads or installation, and uses conservative permissions: Wayland,
X11 fallback and GPU render device. No network or host/home filesystem permissions are granted by default. For local-loopback MCP HTTP, opt in explicitly for that invocation with `flatpak run --share=network io.github.clarke_projects.mesh2motion_rust_fork_desktop`. Test real
application startup, file chooser, imports/exports via portals and MCP
loopback with a disposable profile in a dedicated local test installation
before claiming Flatpak functionality; no install or Flathub submission by
these scripts. Check app ID/taskbar association, the runtime's exact build
commit, dependency licenses and ABI before release.

## AppImage (offline packing)

Place the exact reviewed official tool files `linuxdeploy.AppImage` and
`appimagetool.AppImage` in a separate directory. `appimage-tools.sha256`
contains the pins. They must pass verification before extraction or
execution. The packing tool's verified type-2 runtime prefix is extracted
at the exact audited offset and checked by its own hash; no network fetch
of a changing runtime. Run dependency deployment inside the same SDK or
qualified older ABI builder for portable candidates. Running dependency
deployment on the host instead produces a host ABI candidate.

```sh
"$A/make-appimage.sh" "$W/native-prefix" /path/to/verified-tools "$W/appimage-work" \
    "$W/Mesh2Motion-Rust-Fork-Desktop-$(cat "$SRC/VERSION")-x86_64.AppImage"
```

This stages the actual GTK and MCP pair, exact native data, desktop metadata,
icon and licenses. Linuxdeploy gathers linked libraries without its strip
pass. Its RUNPATH changes are recorded in the final AppDir manifest; exact
original GTK and MCP hashes remain in the base package receipt. The script
does not embed a vendor GPU driver/ICD. It re-extracts the packaged artifact
and checks every file/link/mode/hash against the verified AppDir, then
probes GUI and MCP versions by the real extract-and-run entry point. The
AppRun resolves only its package sibling and assets; `--mcp` invokes its
bundled MCP sidecar. FUSE mounting requires a host with FUSE (not available
on the inspected development host). Actual clean-host GTK/GPU tests,
GSettings schemas, GdkPixbuf/GIO loaders, source notices for bundled
libraries, dynamic loading/driver compatibility, and glibc floor must be
qualified separately. A current host smoke cannot establish compatibility
with older distributions. Do not publish a binary merely because packaging
succeeds.

## Tag, checksums and release gate

1. Confirm exact source manifest, Cargo/version mirrors, dependency and
   asset license review, complete native tests, actual GTK/MCP workflows,
   and final format-specific installation/startup/ABI tests.
2. Keep the candidate artifacts and all package/build/qualification
   manifests outside the source checkout. Record architecture, selected
   SDK/builder/toolchain and source identity. Compute `sha256sum` for files
   with deterministic basenames into `SHA256SUMS`; verify from an independent
   copy. Keep artifact sizes and exact final binaries.
3. No automated tag, push, upload, publish, installation or third-party
   submission occurs. After an explicit release decision, use an annotated
   tag `v<exact VERSION>` pointing only to the independently qualified
   source revision and publish its matching artifacts/checksums. Do not
   relabel existing debug binaries as release artifacts. Download and hash
   published artifacts again. Preserve earlier version history; never reuse
   a tag for different source. Record verified hosts, known limitations and
   actual runtime requirements in release notes.
