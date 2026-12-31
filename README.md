<div align="center">
  <img src="docs/branding/mesh2motion-rust-fork-logo.png" alt="Mesh2Motion Rust Fork Desktop logo" width="220">
  <h1>Mesh2Motion · Rust Fork Desktop</h1>
  <p><strong>Rig. Retarget. Animate. Export.</strong></p>
  <p>An open-source, native 3D animation workstation for game developers, technical artists and independent creators.</p>
  <p><strong>Rust · GTK4 · wgpu · Linux · MIT</strong></p>
  <p>
    <a href="#features">Features</a> ·
    <a href="#screenshots">Screenshots</a> ·
    <a href="#getting-started">Getting started</a> ·
    <a href="#mcp-integration">MCP integration</a> ·
    <a href="#documentation">Documentation</a>
  </p>
  <p><code>0.2.0-dev.1</code> — active development preview</p>
</div>

Mesh2Motion Rust Fork Desktop is an independent fork of [Mesh2Motion](https://mesh2motion.org), rebuilt around a native Rust application. Bring in a mesh, fit and skin a skeleton, reuse motion from an animation library, edit clips and export your work for use in a game engine or 3D editor.

The Industrial Workshop interface puts 3D inspection, rigging, animation and editing in one desktop workspace. A native GPU renderer and shared Rust scene, animation and interchange libraries replace the former browser-based desktop runtime. No Node.js, Tauri, WebView or WASM runtime is required.

| 326 | 9 | 14 | 83 |
| :---: | :---: | :---: | :---: |
| Bundled animation clips | Rig families | Visible model variants | MCP protocol tools |

## Screenshots

![Explore workspace: split-face mannequin previewing Attack Ground Pound, with the rig selector and animation library](docs/screenshots/explore-mannequin.png)

*Explore — native GPU viewport, curated character cards and playback timeline.*

| Creature animation | Animation authoring |
| :---: | :---: |
| [![Dragon in flight, with the animation library](docs/screenshots/explore-dragon.png)](docs/screenshots/explore-dragon.png) | [![New Animation workspace, skeleton overlay and editable timeline](docs/screenshots/new-animation.png)](docs/screenshots/new-animation.png) |
| The Dragon rig with Fly Flap selected. | New Animation with a visible skeleton and keyframe controls. |

These are real screenshots from the native GTK4 application at the initial public source revision, `e17639b`, captured using the bundled assets. No mockups or private research models are shown. Mannequin art: Quaternius and Mesh2Motion contributors, split-face adaptation by Clarke-Projects (CC0); Dragon: Mesh2Motion bundled art. Sintel and Bunny thumbnails: Blender Foundation / Blender Studio and their production teams (CC BY 4.0); see [full asset credits and modifications](docs/licenses/PUBLIC-CURATED-ASSET-LICENSES.md).

## Features

### Animation library & 3D viewport

- Browse **326 animations** for Human, Fox, Bird, Dragon, Kaiju, Spider, Snake, Fish and Horse rigs.
- Preview curated character meshes, switch rigs and filter clips by name, category or favorites.
- Inspect textured models, skeletons and wireframes with orbit, pan, zoom, framing and perspective/orthographic camera controls.
- Scrub the timeline, play or pause, select animations for export and preview supported hand-held props.

### Rigging & skinning

- Import GLB, glTF (with selected companion resources) or supported FBX models.
- Choose and fit a reference skeleton, align geometry, edit joint positions, use mirrored edits and review the result before binding.
- Compute skin weights in Rust, then inspect and refine influences using native weight painting and undo/redo.
- Review bounded geometry-informed joint suggestions for existing chains, or explicitly supplied additional branches. Preserve UVs, textures and source assets in the working-copy workflow.
- Export a new textured rigged model without overwriting the original input.

### Retargeting existing rigs

- Import a skinned model and inspect its skeleton or play its original authored takes.
- Review automatic mapping proposals, manually map bones and inspect coverage, motion limits and skin seams.
- Retarget supported library motion across compatible rigs and preview the result before export.
- Save and reload mappings; choose the appropriate model/animation export contents.

### Animation authoring & remixing

- Combine existing clips in the Remix workspace.
- Create or edit animation documents with bone transforms, timelines, keyframes and playback.
- Review local drafts, validate their rig identity and persist compatible authored clips.
- Export supported skeletal animation and model data for downstream editing.

### Native interchange & rendering

GLB/glTF and FBX are handled by Rust scene and interchange components. The project includes hierarchical transforms, skinning, animation sampling, material and texture handling, and native GPU rendering through wgpu.

| Format | Current scope |
| --- | --- |
| GLB | Supported geometry, skin and animation import/export |
| glTF | Import with explicitly selected companion buffers/images; supported export paths |
| FBX | Native binary and ASCII import paths for admitted features; supported native export |
| Animation documents (JSON) | Validated editable clips, rig identity and revision-aware storage |

Format support is bounded by the implemented contracts, not the entire FBX or glTF specification. See [interchange and format limitations](docs/handbook/INTERCHANGE.md).

## Five workspaces

| Workspace | What it is for |
| --- | --- |
| **Explore** | Browse characters and the animation library, preview and select clips |
| **Use Your Model** | Align geometry, fit and edit a skeleton, bind and inspect weights |
| **Use Your Rigged Model** | Preserve an existing rig, inspect original takes and retarget motion |
| **Remix** | Combine compatible existing animation clips |
| **New Animation** | Author and edit skeletal keyframes, validate and save a clip |

See the [complete user guide](docs/handbook/USER-GUIDE.md) for workflow instructions, review stages and limitations.

## Advanced rigging and simulation research

Our goal is to support more than ordinary human skeletons. The Rust codebase contains geometry-informed joint placement, reviewed topology extension, seam-aware skinning, adaptive motion and constraint research.

The optional GPU deformable-physics crate includes elastic rod, cloth, soft-body and contact solvers derived from [tinyNeDO](https://github.com/wrong-nebula/tinyNeDO). Isolated numerical and GPU reference tests are distinct from the user-facing workflow.

**Current boundaries:** arbitrary anatomy detection, automatic rig generation for unknown body structures, generalized collision-aware retargeting and integrated cloth/secondary-motion editing are still under development. The reviewed chain and branch workflows are not a one-click universal auto-rigger. See [rigging & animation](docs/handbook/RIGGING-ANIMATION.md), [mathematics & degrees of freedom](docs/handbook/MATHEMATICS.md) and [deformable physics](docs/handbook/DEFORMABLE-PHYSICS.md).

## MCP integration

The application includes a local, native Rust Model Context Protocol (MCP) sidecar with **83 protocol tools**. Compatible tools can inspect scenes, navigate the five workspaces, select assets, control playback, and participate in supported rigging, mapping, remix and keyframe operations using the same native application state.

- Off by default; enable explicitly in **Settings → Integrations / MCP**.
- Supports local stdio and an opt-in, bearer-authenticated loopback HTTP endpoint.
- Operations are scoped to the owning application workflow; persistent changes require the appropriate review or confirmation.

See the [MCP client guide](docs/MCP-CLIENT.md) for configuration, the tool inventory, authentication, operation contracts and explicit limitations.

## Getting started

### Linux packages

The first native Linux development prerelease, **[0.2.0-dev.1](https://github.com/Clarke-Projects/Mesh2Motion-Rust-Fork-Desktop/releases/tag/v0.2.0-dev.1)**, is available. Both x86_64 packages were qualified on the current Linux host. The release includes the matching checksums and AppImage source/relink archive. It is not a stable release or a claim of full application parity.

| Distribution | Status |
| --- | --- |
| Native Rust source build | Verified on Linux |
| [AppImage (x86_64)](https://github.com/Clarke-Projects/Mesh2Motion-Rust-Fork-Desktop/releases/download/v0.2.0-dev.1/Mesh2Motion-Rust-Fork-Desktop-0.2.0-dev.1-x86_64.AppImage) | Verified direct FUSE launch, GTK/MCP and model import/export on the current host |
| [Flatpak (x86_64)](https://github.com/Clarke-Projects/Mesh2Motion-Rust-Fork-Desktop/releases/download/v0.2.0-dev.1/Mesh2Motion-Rust-Fork-Desktop-0.2.0-dev.1-x86_64.flatpak) | Verified local bundle, native portal import/export; GNOME Platform 50, not Flathub |

See the [packaging guide](packaging/README.md) and [release plan](docs/NATIVE-RELEASE-PLAN.md). This is a Linux-first project; other platforms are not currently qualified.

### Build from source

Requirements: Rust/Cargo, a native compiler and linker, `pkg-config`, GTK4 development libraries and a compatible graphics driver for wgpu/Vulkan.

```sh
git clone https://github.com/Clarke-Projects/Mesh2Motion-Rust-Fork-Desktop.git
cd Mesh2Motion-Rust-Fork-Desktop

export CARGO_TARGET_DIR="$PWD/target/native"
export M2M_UI_REVISION="$(git rev-parse HEAD)"

cargo build --locked --manifest-path crates/m2m-ui-gtk4/Cargo.toml
cargo build --locked --manifest-path crates/mcp-server/Cargo.toml

M2M_UI_STATIC_ROOT="$PWD/native-assets" \
M2M_MCP_SIDECAR_PATH="$CARGO_TARGET_DIR/debug/mesh2motion-rust-fork-desktop-mcp" \
"$CARGO_TARGET_DIR/debug/m2m-ui-gtk4"
```

Build both binaries from the same revision and use the matching `native-assets/` payload. That directory contains model, preview, animation and prop resources; mixing it with another revision can cause catalog or compatibility problems. A source build does not install or overwrite an existing application.

### Verification

The initial clean native source revision (`e17639b`) passed 1,412 Rust tests, 16 Python checks, strict Clippy and a live native GTK/Vulkan + MCP smoke test, including all five workspaces, catalog inspection, model switching and playback/seek. This is scoped verification, not a claim that every model, format, workflow or platform is fully qualified.

Selected reproducible checks:

```sh
python3 tools/check-native-version.py
python3 tools/check-native-source-boundary.py

cargo test --locked --manifest-path crates/m2m-rig-catalog/Cargo.toml
cargo test --locked --manifest-path crates/m2m-archive/Cargo.toml --test envelope
cargo test --locked --manifest-path crates/fbx-loader/Cargo.toml --lib --test golden --test export --test fixes
cargo test --locked --manifest-path crates/m2m-ui-gtk4/Cargo.toml --test catalog_assets
```

Tests are not a substitute for inspecting rendered deformation, validating exported files or testing an actual packaged application.

## Architecture

```mermaid
flowchart TD
    UI["GTK4 desktop workspaces"] <-->|Local IPC / shared workflow state| MCP["Rust MCP sidecar"]
    UI --> CORE["Rust scene · rigging · animation"]
    CORE --> IO["GLB / glTF · FBX · documents"]
    CORE --> GPU["wgpu renderer"]
    UI --> DATA["Local models · clips · preferences"]
```

| Path | Responsibility |
| --- | --- |
| `crates/m2m-ui-gtk4/` | Native UI and workflow authority |
| `crates/mcp-server/` | Local MCP protocol and IPC |
| `crates/wgpu-renderer/` | GPU viewport rendering |
| `crates/m2m-*/`, `crates/fbx-loader/` | Shared scene, rigging, animation, interchange and persistence |
| `native-assets/` | Curated models, animation library, previews and assets |
| `packaging/` | Native AppImage and Flatpak build recipes |
| `reference/legacy/` | Minimal immutable regression references (not a runtime application) |

The old web desktop application is retired. The independent historical references that remain are for regression verification only.

## Documentation

The [technical handbook](docs/handbook/README.md) covers 60 topics in seven volumes:

| Guide | Topics |
| --- | --- |
| [User guide](docs/handbook/USER-GUIDE.md) | GUI, workflows and controls |
| [System architecture](docs/handbook/SYSTEM-ARCHITECTURE.md) | Native renderer, scene and application state |
| [Interchange](docs/handbook/INTERCHANGE.md) | FBX, GLB/glTF and file contracts |
| [Rigging & animation](docs/handbook/RIGGING-ANIMATION.md) | Joint hierarchy, weights, mapping and adaptive anatomy |
| [Mathematics](docs/handbook/MATHEMATICS.md) | Transforms, IK, constraints and degrees of freedom |
| [Deformable physics](docs/handbook/DEFORMABLE-PHYSICS.md) | Rods, cloth, soft bodies and GPU simulation |
| [Development](docs/handbook/DEVELOPMENT.md) | MCP, testing and deployment |

Additional resources: [Changelog](CHANGELOG.md) · [Version](VERSION) · [Packaging recipes](packaging/README.md) · [Asset licenses](docs/licenses/PUBLIC-CURATED-ASSET-LICENSES.md).

## Contributing

Issues and contributions are welcome. For bug reports, include the application version and build revision, your Linux distribution and GPU/driver, the workspace and steps to reproduce. Use a redistributable test asset where possible. Do not upload private models, credentials or MCP tokens.

The native Rust source and version guards should pass before submitting changes. Preserve source-specific test contracts, keep the GUI and MCP workflow behavior consistent, and document new feature boundaries.

## Attribution & licensing

This is an unofficial independent fork of **Mesh2Motion**, originally created by Scott Petrovic and contributors.

First-party fork code is licensed under the [MIT License](LICENSE), with original copyright notices preserved. Bundled art and third-party components have their own applicable licenses. The public catalog includes CC0 and CC BY 4.0 assets, including credited Blender Studio characters.

- [Asset credits and redistribution terms](docs/licenses/PUBLIC-CURATED-ASSET-LICENSES.md)
- [Third-party notices](NOTICE.md)
- [Retained art provenance](docs/licenses/ASSET-PROVENANCE.md)

<div align="center">
  <strong>Built for a native, local 3D animation workflow.</strong>
</div>
