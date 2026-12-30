# Native Linux release identity and packaging plan

**Development version: 0.2.0-dev.1** (no published binary release or tag is
implied). The historical installed Tauri release was 0.1.10. The native GTK4
rewrite is a new development line, not a bugfix relabel of the legacy binary.

## Release version authority

Root `VERSION` is the single source of product SemVer. Run
`python3 tools/check-native-version.py --sync` after an intentional edit, then
`python3 tools/check-native-version.py` before building. It checks the GTK and
MCP package versions, their two Cargo locks, native product development metadata, and the native package version-file mirror. The old Tauri package and frontend exist only in the pinned historical revision and are never synchronized with native VERSION. Internal crate/protocol/data-schema numbers are independent and must not be mechanically bumped. Library dependency versions
remain locked. Do not mix a version bump with dependency resolution.

Compiled GTK About and application status and both executables' `--version`
must agree with the product version. MCP initialize must advertise the
sidecar's real name and compiled version (not rmcp's implementation version).
The capability schema/protocol still has its own independent version.

The next version after the historical 0.1.10 release is 0.2.0. Use
`0.2.0-dev.N` on development source, then `v0.2.0-alpha.1` for the first
qualified experimental binary, beta/rc for declared acceptance scope, and
`v0.2.0` only after stable readiness. Increment prerelease identifiers for
subsequent immutable artifacts, patch releases for compatible fixes, minor
for feature increments, and a major for a deliberately announced breaking
contract. No tag or release is created by the version checker.

## Separate qualification before packaging and tags

1. Build both locked native Rust GTK4 and sidecar binaries from the same
   clean exact Git revision in the existing guarded external Cargo target.
   Verify source version mirrors, dependency locks and public catalog.
2. Complete the private package identity contract: pair the GTK binary's
   actual SHA-256 with the sidecar, embed the same source revision
   (M2M_UI_REVISION/M2M_MCP_REVISION), and verify headless
   `--build-info` output before any GUI/IPC activation. The existing private
   package prototype expects an explicit private-profile guard and exact
   paired SHA; do not claim these flags or relax that gate until the actual
   compiled guard and metadata are implemented and tested. A version match
   alone does not establish a safe package or pair.
3. Stage one relocatable tree containing the two ELF binaries, release
   launcher(s), verified public static assets, desktop entry, original icon,
   AppStream metadata, license/NOTICE/asset rights inventory, build manifest
   and SHA256SUMS. Exclude source tests, owner data, caches, private paths,
   withheld variants and old WebKit/Tauri launcher. Validate actual paths,
   readelf dependencies and package hashes. GLB/FBX resources remain
   native-source-qualified; do not assume distributable assets from old
   installation.
4. AppImage plan: stage AppDir from that same qualified tree, bundling
   correct shared-library/runtime dependencies with checksum-pinned
   linuxdeploy/appimagetool and explicit architecture. Launch through its
   actual relocatable AppRun, including after extraction/without FUSE on a
   clean distro. Select a baseline supported glibc/GTK runtime rather than
   packaging from arbitrary rolling-release workstation; test Wayland and
   X11 fallback, Vulkan/GPU driver compatibility, and actual local MCP path.
5. Flatpak plan: choose a stable application ID and consistent desktop,
   icon, GApplication and metainfo identifiers independent of legacy app
   profile. Select a supported GNOME GTK runtime and corresponding SDK after
   checking real GTK/wgpu ABI/build requirements. Manifest builds locked
   native crates offline from a pinned Rust source/dependency input, or
   installs verified same-ABI native artifacts. Use actual static data inside
   /app, only required Wayland/fallback-X11 and DRI permissions; prefer
   file chooser portal and the sandbox-specific app data directories.
   Local MCP requires explicit verification of host-versus-sandbox socket/
   network namespace accessibility. Use a scoped opt-in transport;
   do not grant full home/filesystem or network access merely for convenience.
   Build/export to an isolated Flatpak repository and test bundle installation
   under a disposable profile. No Flathub submission until separately approved.
6. Run mandatory source checks, isolated actual UI and MCP handshake/status
   version checks, all supported page/format routes, package relocation,
   file import/export and portal tests, settings/library preservation,
   install/uninstall/rollback and upgrade checks, and resource admission.
   Check source revision, same version, native-only executable/wgpu path,
   actual asset hashes and no old owner profile mutation. Document refusal
   boundaries and any unqualified architecture/platform.
7. Update CHANGELOG.md with user-visible scope, migration and known limits,
   seal the package manifest and checksums, and only then create an annotated
   tag matching VERSION at the tested commit. Use versioned artifact names
   (e.g. Mesh2Motion-Rust-Fork-Desktop-VERSION-x86_64.AppImage and
   Mesh2Motion-Rust-Fork-Desktop-VERSION-x86_64.flatpak); keep source/tar
   checksum and exact Git identity separate. GitHub pre-release for alpha,
   beta or rc, stable release only after stable acceptance. No overwrite of
   existing tagged release assets; an update gets a new immutable version.

See the [detailed packaging release plan](packaging/RELEASE-PLAN.md) and
[AppImage implementation plan](packaging/APPIMAGE-RELEASE-PLAN.md).

This plan borrows the useful Exile Loom release pattern (version authority,
matching package metadata and SHA-pinned packaging tools, versioned artifacts
and explicit offline QA), not its install-first scripts. The native GTK
project has separate lockfiles and different static assets, GPU and MCP
requirements. Both AppImage and Flatpak are planned, not shipped here.

Detailed implementation plans: [shared release gates](packaging/RELEASE-PLAN.md), [AppImage](packaging/APPIMAGE-RELEASE-PLAN.md), and [Flatpak](packaging/FLATPAK-RELEASE-PLAN.md).
