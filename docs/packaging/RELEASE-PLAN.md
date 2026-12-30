> Historical planning checkpoint. The current native build/package recipes and release gates are in [packaging/README.md](../../packaging/README.md).

# Native release engineering and distribution

Status: development plan; the first public source baseline is `41bdbc67`. These steps do not authorize a package install, tag, release publication, or submission to an app store.

## Product version and release track

Use SemVer for the Rust GTK4/wgpu desktop and Rust MCP sidecar as a single product. Match the user's Exile Loom release conventions: a single version authority, committed changes, changelog, versioned artifacts, checksums, exact source revision and actual isolated launch evidence. Never reuse an artifact from a different revision or publish a local development checkpoint as a stable release.

| Stage | Version | Meaning |
| --- | --- | --- |
| Previous historical desktop | 0.1.10 | Legacy Tauri/WebView; installation remains untouched. |
| Native development | 0.2.0-dev.1 | Source development version; no stable package claim. |
| First qualified package candidate | 0.2.0-alpha.1 | Annotated `v0.2.0-alpha.1` tag and GitHub prerelease only after both native packaging targets pass their acceptance gates. |
| Stable native release | 0.2.0 | Only after release-grade workflow, platform, packaging, migration and data-preservation acceptance. |

Subsequent alpha/beta/RC versions follow SemVer; stable changes increment patch for fixes, minor for compatible features, major for incompatible public contracts. Native version authority, GTK About/CLI, MCP status and advertised server info must agree. Keep the historical Tauri version frozen and explicitly separate.

## Common native packaging gate

1. Reconcile native version and build identity (`--version`, display-independent `--build-info`, exact GUI/sidecar revision and SHA pair), app ID and desktop metadata. Use a single checked source version and generated/verified mirrors. No browser/Tauri installer, no unqualified sibling autostart.
2. Reuse the existing native-only staging prototype rather than copy all static assets. Develop a public normal-package verifier separate from private-only staging; native asset allowlist, reviewed license notices, exact static catalog closure, SHA-256 manifest, no JS/TS/HTML/WASM or historical video assets in the package. Current direct closure audit from the published baseline: 1,854 runtime paths, 101,988,612 bytes, all 1,137 source/catalog hash declarations matched, zero missing. Actual package staging and runtime are still unqualified.
3. Build from the same clean, locked source revision per target, use pinned toolchain/SDK and source dependencies. Flatpak uses its own SDK; AppImage uses a conservative pinned ABI builder; do not assume binaries are interchangeable across environments. Package artifacts in isolated fresh outputs; never install into the owner's current application or replace a prior artifact without approval.
4. Independent checks: package and artifact manifests, exact file/ELF/asset/license inventories, no hidden development data or credentials, reproducible inputs, version and revision agreement, safe app data/desktop identity and failure behavior.
5. Actual package smoke and broader workflow acceptance: native renderer starts with real GPU; Explore, Create, Retarget, Remix, New Animation; managed local MCP, imports, retarget, export, animation save/reopen with disposable source data; source model and asset preservation. Test Wayland, any claimed X11 fallback, graphics drivers and supported distro baselines, with a disposable profile/isolated bus. Check application closure, cleanup and no owner profile changes. No fake feature-parity claim.
6. Optional signed release after approval: annotated immutable tag, GitHub prerelease, source revision/tree, per-target build manifest, clear limitations, SHA256SUMS, actual artifacts downloaded back and independently verified. Do not mix in legacy installer output. No automatic Flathub or AppImageHub submissions.

## Planned deliverables

- `Mesh2Motion-Rust-Fork-Desktop-<version>-x86_64.AppImage`
- `Mesh2Motion-Rust-Fork-Desktop-<version>-x86_64.flatpak`
- `SHA256SUMS`, per-target build manifest, release notes, license and provenance inventory, actual test receipts.

AppImage should be tested as a portable artifact without installing; Flatpak is a standalone bundle or self-hosted OSTree remote, not a requirement to use Flathub. See the format-specific plans.

- [AppImage release plan](APPIMAGE-RELEASE-PLAN.md)
- [Flatpak release plan](FLATPAK-RELEASE-PLAN.md)

References: [Semantic Versioning 2.0](https://semver.org/), [Flatpak manifests](https://docs.flatpak.org/en/latest/manifests.html), [Flatpak single-file bundles](https://docs.flatpak.org/en/latest/single-file-bundles.html), [AppImage native binaries](https://docs.appimage.org/packaging-guide/from-source/native-binaries.html), [AppImage distribution requirements](https://docs.appimage.org/packaging-guide/distribution.html).
