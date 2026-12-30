# Mesh2Motion (Rust Fork Desktop)

An independent desktop fork of [Mesh2Motion](https://mesh2motion.org), for rigging and animating 3D models. The application is a standalone native Rust, GTK4 and wgpu desktop. The previous Tauri/WebView application, full TypeScript frontend, WASM bridges and installers are retired from the current source tree. Historical sources and original regressions are separately archived; the current clean history does not contain the earlier application or its build tools.

**Development source, not a certified release.** The installed historical 0.1.10 application is distinct from the native candidate. Full feature and platform parity, automatic anatomical inference and native packaging are outstanding. Assets without sufficient redistribution evidence have been excluded from this source publication. A successful source build alone is not evidence that a workflow is fully supported.

## Workflows

- Explore a model and its animation library.
- Use Your Model: import an unrigged model, select and adjust a reference skeleton, and review binding.
- Use Your Rigged Model: import an existing rig and authored takes, review retargeting correspondences and export when the requested format is supported.
- Remix and New Animation: combine clips or edit animation documents.
- The local MCP sidecar exposes the supported workflow controls and observations; native GUI and MCP share the application state. Review, confirmation and format limitations are enforced by the application.

The native source includes reviewed geometry candidate workflows, FBX and GLB/glTF import/export paths, and research on secondary motion, cloth and soft bodies. These are not blanket compatibility or production physics claims. Consult the current application, format contracts and qualified receipts for a specific workflow.

## Source layout

- `crates/m2m-ui-gtk4/`: native desktop UI and workflow host.
- `crates/mcp-server/`: local MCP server.
- `crates/wgpu-renderer/`: native renderer.
- `crates/m2m-*`: shared scene, geometry, animation, document, persistence, rendering and interchange crates.
- `reference/legacy/`: minimal, immutable source/fixture evidence for independent regression tests, not an application.
- `native-assets/`: native static payload and copied upstream license texts.
- `tests/`, `tools/`: source and regression tests.
- `docs/`: technical and user documentation.

## Native Rust development (Linux)

The root [VERSION](VERSION) file is the native product release authority. See the [native release and Linux packaging plan](docs/NATIVE-RELEASE-PLAN.md) and [changelog](CHANGELOG.md). Check version mirrors with `python3 tools/check-native-version.py` and the locked native-only dependency boundary with `python3 tools/check-native-source-boundary.py` before building. Neither AppImage nor Flatpak is qualified yet.

The native GUI and MCP sidecar are separate Rust crates with their own committed Cargo lockfiles. Build them directly. The old Tauri root and directory have been retired; native Rust source lives under `crates/`. Linux development requires Rust/Cargo, a native compiler and linker, `pkg-config`, GTK4 development libraries and a compatible graphics driver for wgpu/Vulkan runtime testing. A successful build alone does not qualify a runnable release or the other platforms.

From the root of a clean source checkout, use the same revision and target directory for both binaries:

```sh
export CARGO_TARGET_DIR="$PWD/target/native"
export M2M_UI_REVISION="$(git rev-parse HEAD)"
export CARGO_BUILD_JOBS=1

cargo build --locked --manifest-path crates/m2m-ui-gtk4/Cargo.toml
cargo build --locked --manifest-path crates/mcp-server/Cargo.toml
```

The default debug artifacts are `target/native/debug/m2m-ui-gtk4` and `target/native/debug/mesh2motion-rust-fork-desktop-mcp`. No Node.js, npm, TypeScript frontend build or WebKit/Tauri launcher is required for these two native build commands. No npm manifest or npm aliases are retained in the public Rust source.

### Static asset contract and test scope

A complete, matching static payload is required **at runtime**. The native source asset root is `native-assets` (`M2M_UI_STATIC_ROOT`); it must contain the matching `assets/`, `animpreviews/` and `variation-previews/` resources. The GTK catalog checks the animated-preview manifest and actually resolves the referenced mesh, variant and preview files. Do not mix assets with binaries from a different revision or re-add withheld third-party files simply to match a historical library count.

The current native public-source inventory covers nine rig families, 326 bundled clips and 14 visible variations, including exactly five curated humanoid models (male split-face mannequin, female mannequin, zombie, Sintel and Bunny). The original gold mannequin remains a reference asset, not a second visible male card. The stock props catalog contains 48 definitions. The historical animated-preview manifest has 684 entries, not 684 distinct playable clips. See the [native curated overlay](crates/m2m-rig-catalog/data/curated-humanoid-catalog.json) and [catalog scope](crates/m2m-rig-catalog/data/public-catalog-scope.json) for exact identities and the separate frozen historical base projection. See [curated asset license supplement](docs/licenses/PUBLIC-CURATED-ASSET-LICENSES.md) for CC0 and CC BY 4.0 obligations. This is a declared/tested inventory boundary, not a proof of deformation quality, automatic anatomy inference, or complete workflow support. A model omitted for redistribution review is intentionally absent.

Selected reproducible source and asset checks (not the full release gate):

```sh
cargo test --locked --manifest-path crates/m2m-rig-catalog/Cargo.toml
cargo test --locked --manifest-path crates/m2m-archive/Cargo.toml --test envelope
cargo test --locked --manifest-path crates/fbx-loader/Cargo.toml --lib --test golden --test export --test fixes
cargo test --locked --manifest-path crates/m2m-ui-gtk4/Cargo.toml --test catalog_assets
```

See the [native MCP client guide](docs/MCP-CLIENT.md) for all 83 protocol tool names, the actual source-built startup procedure, page authority, explicit refusals and managed file limits. The protocol inventory is not a full native feature-parity claim.

The live native integration uses the explicitly selected static root and sidecar path (`M2M_MCP_SIDECAR_PATH`), with local MCP enablement from the integrations UI or `M2M_MCP_ENABLE=1`. For private live QA, use the exact built revision and hashes, a disposable HOME/XDG profile, an isolated activation-free desktop bus and a private compositor. Do not replace an installed application, reuse its profile, or activate its desktop session. The [private live QA boundary](docs/legacy-ci/PRIVATE-LIVE-QA-BOUNDARY.md) describes the outstanding public native launcher qualification; a source compile or headless test is not a substitute for live GTK/MCP acceptance.

### Installation and historical tooling

**Native prerelease packaging.** The [native packaging recipes](packaging/README.md) define source-bound AppImage and Flatpak builds, versioned artifacts, package manifests and checksum/release gates. These are development-source recipes; a distributable binary requires independent clean-host ABI, runtime and installation qualification. No automatic install, release or third-party submission is performed.

The retired application, full web frontend and legacy installer are preserved in a separate historical archive, not in this clean repository. Historical regressions require an explicitly provided archived source environment and are not an ordinary native build/test requirement. Archived CI definitions are documentation, not active GitHub Actions jobs. The public source has no npm manifest or npm build path. A qualified GTK package, install/uninstall/rollback and platform-specific acceptance are separate work.

The [technical handbook](docs/handbook/README.md) provides the system map, user workflows, interchange contracts, animation mathematics, physics and development guidance. Historical architecture snapshots describe the previous Tauri stack at their dated checkpoints rather than the current native build authority.

## Attribution and licensing

Mesh2Motion originates with Scott Petrovic and contributors; this is an unofficial independent fork. First-party fork code is licensed under [MIT](LICENSE), with upstream attribution preserved. The inherited software and art license texts remain at `native-assets/licenses/LICENSE-MIT.MD` and `native-assets/licenses/LICENSE-CC0.MD`. The specific bundled assets and third-party components have their own applicable terms and attribution. Do not infer a blanket redistribution grant from the upstream license statement. The [notices inventory](NOTICE.md) records retained license texts and known source references. The [retained art source provenance](docs/licenses/ASSET-PROVENANCE.md) and [historical embedded WASM notices](docs/licenses/WASM-DEPENDENCIES.md) record exact reviewed source/asset identities and dependency notices; known conflicting or unresolved third-party asset payloads are excluded. The retired historical embedded WASM was a [privacy-safe data-only derivative](docs/licenses/WASM-PRIVACY.md), now outside the active public source tree. These are not blanket rights or a packaged-release clearance.
