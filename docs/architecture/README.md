# Mesh2Motion Rust Fork Desktop — architecture atlas

**Purpose:** one source-backed entry point for future debugging, review, cross-agent handoffs and Rust migration. This describes the current implementation, not just the intended architecture. Source checkpoint 2026-12-26 00:58 CET. Latest fully qualified ordinary staged package `460172f` is not the installed 0.1.10 runtime (`a5d570a`): 805 frontend tests, 31 live MCP workflows/277 calls, all-nine actual GUI matrix 27/27 and approximately 60 native FPS at 2× backing. Private rig-source `e649726` verified 57 actual choices and exact saved original reopen, including real mouse paths; private Remix `18ee4be` verified three actual native computed/playback/GLB export combinations against independent references. `ea42d3b` strict FBX structural validation and `c00ee8e` opt-in GPU/camera diagnostics are committed, not default editor routes. Newer C2/normal-default-off C4 and GPU source requires the ongoing ordinary integrated stage; actual native pose capture, FBX authority and writable native storage still distinct. [STATE](../../coordination/STATE.md) and [TASKS](../../coordination/TASKS.md) are the moving status sources.

**Historical checkpoint:** the migration atlas below records the earlier Tauri/WebView source layout. The current native source is under `crates/` and assets under `native-assets/`; consult the [current source README](../../README.md) for active build paths. Historical `src-tauri/` and frontend paths below are not current runtime dependencies.

## 1. Read this first: current versus target

- **Live/normal staged:** Tauri shell and native host, local MCP sidecar and IPC host, TypeScript application state and GUI, Three.js rig/pose/weight/retarget/composer and existing import/export, native wgpu qualified rendering with shared `m2m-glb` decoder, `m2m-document` DTO and validator in the Rust MCP layer. Installed older release may lag the staged runtime.
- **Isolated candidate:** strict GLB preflight and `m2m-glb-scene` projection to `m2m-scene`, Rust FBX loader/exporter, `m2m-persistence` repository + authority journal, guarded Linux synthetic migration QA features. Standalone tests do not activate any of these as the normal editor's state owner. Retain active TS paths until independently qualified replacement and real GUI/MCP acceptance.
- **Target:** one validated scene/document/library authority underneath GUI and MCP; Rust codecs and render projections consume the same scene; no duplicate editable stores, hidden second routes or guessed bind transforms. A visual fallback may be explicit and qualified but must not silently become the file-export authority. Pure validation, durable storage, operation-specific capability and transport are different concerns.

```mermaid
flowchart TD
  USER[Human GUI / native settings] --> ROUTES[TypeScript route and workflow controllers]
  AGENT[MCP client / agent] --> SIDECAR[Local Rust MCP sidecar: rmcp stdio or authenticated loopback HTTP]
  SIDECAR --> IPC[Same UID local IPC / versioned requests]
  IPC --> HOST[Tauri Rust host, snapshot store and request bridge]
  HOST --> BRIDGE[TS authoring bridge / permission / dispatcher]
  BRIDGE --> ROUTES
  ROUTES --> ENGINE[Mesh2MotionEngine / Three scene and rig]
  ENGINE --> SNAP[Sanitized bounded real live snapshot publisher]
  SNAP --> HOST
  ENGINE --> DOC[TS animation document, history and committed library]
  DOC --> LEGACY[WebKit localStorage: current authority]
  ENGINE --> POSE[TS pose matrices, camera, grid and skeleton state]
  POSE --> NATIVE[Native wgpu renderer for qualified canonical asset]
  NATIVE --> GLB[Shared m2m-glb decoder]
  NATIVE --> DELTA[Lossless frame/tile transport or qualified surface]
  DELTA --> GUI[WebView composition]
  POSE --> WEBGL[Explicit WebGL route for unqualified/custom content]
  WEBGL --> GUI
  ENGINE --> TSCODEC[Active Three-based GLB/glTF/FBX/DAE import and export]
  SIDECAR --> RUSTDOC[m2m-document pure DTO + validation/session mirror]
  GLB -. isolated strict scene adapter .-> SCENE[m2m-glb-scene / m2m-scene]
  FBX[Standalone Rust FBX codec] -. future checked adapter .-> SCENE
  DOC -. guarded synthetic migration only .-> PERSIST[m2m-persistence / authority journal / future sole storage owner]
```

Solid arrows are normal routes of the current staged application; dashed arrows are qualified or WIP replacement boundaries, not proof of default routing. See [source-bound native viewport and six-camera integration](B2-D1-NATIVE-OWNER.md) for the next private diagnostic owner boundary. Native scene abstraction and renderer's existing `SkinnedRig` projection are deliberately distinct until differential gates permit safe convergence.

## 2. Component and dependency index

| Component | Source / owning boundary | Status at snapshot |
|---|---|---|
| Desktop shell / features / entry points | [`src-tauri/Cargo.toml`](../../src-tauri/Cargo.toml), [`src-tauri/src/lib.rs`](../../src-tauri/src/lib.rs), [`tauri.conf.json`](../../src-tauri/tauri.conf.json) | normal host and native renderer feature wiring; migration feature Linux opt-in only |
| MCP tool service + local IPC | [`mcp-server`](../../src-tauri/mcp-server/), [`server.rs`](../../src-tauri/mcp-server/src/server.rs), [`server/args.rs`](../../src-tauri/mcp-server/src/server/args.rs), [`server/observation.rs`](../../src-tauri/mcp-server/src/server/observation.rs) | 72 actual advertised tools; canonical schema SHA pinned in [MCP map](DESKTOP-MCP.md) |
| Frontend control + live publication | [`integrations/mcp`](../../mesh2motion-app/src/integrations/mcp/), [`authoringBridge`](../../mesh2motion-app/src/authoringBridge/), [`authoringObservation`](../../mesh2motion-app/src/authoringObservation/) | live UI and one bridge; older `control/` files are compatibility reexports, not second engine |
| Main engine / pages / editor workflows | [`Mesh2MotionEngine.ts`](../../mesh2motion-app/src/Mesh2MotionEngine.ts), [`lib/processes/`](../../mesh2motion-app/src/lib/processes/), [`composer/`](../../mesh2motion-app/src/composer/), [`retarget/`](../../mesh2motion-app/src/retarget/), [`newAnimation/`](../../mesh2motion-app/src/newAnimation/) | live TypeScript; rig selection, import, editing, skinning, playback, export |
| Shared animation domain | [`m2m-document`](../../src-tauri/m2m-document/), [`animation-document`](../../mesh2motion-app/src/animation-document/) | Rust pure DTO/validator used by MCP; live document owner TypeScript, actual write still legacy; shared corpus34 cases; standalone pure pose evaluator and exact JS raw confirmation digests |
| Native persistence/authority journal | [`m2m-persistence`](../../src-tauri/m2m-persistence/), [`authored_library_migration*.rs`](../../src-tauri/src/) | standalone repository/crash/CAS and durable marker/lease verified; pure journal verified; actual private stale-preview refusal verified; legacy writer serialization committed; no real owner cutover |
| Shared GLB decoder | [`m2m-glb`](../../src-tauri/m2m-glb/), [`wgpu-renderer/src/gltf.rs`](../../src-tauri/wgpu-renderer/src/gltf.rs) | one byte/accessor/meshopt parser used by native renderer. Corrected signed quaternion filter; strict preflight not default |
| General scene projection | [`m2m-scene`](../../src-tauri/m2m-scene/), [`m2m-glb-scene`](../../src-tauri/m2m-glb-scene/) | validated typed domain + standalone adapter; all nine models and nine compressed detached clips accepted; 22/22 actual reference GLBs after static morph support; standalone dynamic morph channels independently qualified; B2 bounded scene→draw plan in development, no renderer activation |
| Native rendering/transport | [`wgpu-renderer`](../../src-tauri/wgpu-renderer/), [`native_frame_delta.rs`](../../src-tauri/src/native_frame_delta.rs), [`native_skeleton_overlay.rs`](../../src-tauri/src/native_skeleton_overlay.rs), [`rendering`](../../mesh2motion-app/src/rendering/) | live staged canonical wgpu/Three composition; 4× MSAA/full backing size, lossless frame delta, adaptive pause; custom model/prop etc remain explicit WebGL |
| FBX | [`fbx-loader`](../../src-tauri/fbx-loader/), active TS [`CustomFBXLoader.ts`](../../mesh2motion-app/src/lib/processes/load-model/CustomFBXLoader.ts), [`StepExportToFile.ts`](../../mesh2motion-app/src/lib/processes/export-to-file/StepExportToFile.ts) | Rust standalone not linked into normal Tauri GUI. Weighted bind and ordinary embedded materials qualified; multi-UV/layered/object graph and safe integration open |
| Packaging, host safety and QA | [`scripts`](../../scripts/), [`coordination/reports`](../../coordination/reports/), [`tools/mcp`](../../tools/mcp/) | isolated stage/installed environment separate, exact manifests, private GUI/MCP and mandatory tools |

## 3. Detailed architecture maps

Read one subsystem first, then trace its neighboring edges in this atlas rather than searching the whole repository:

- [Desktop host and MCP](DESKTOP-MCP.md) — request/response path, ownership, snapshot publication, tools, IPC authentication, managed import/export, observations, UI settings.
- [UI and core workflows](WORKFLOWS-UI.md) — Explore/Create/New Animation/Retarget/Remix, route attachment, live page ownership, rigging/weight/animation state, touched presentation regressions.
- [Scene, GLB and native rendering](SCENE-GLB-RENDERER.md) — data contracts, native vs WebGL, decode/scene/projection, quaternion oracle, renderer and transport.
- [Rig identity and variations](RIG-IDENTITY-AND-VARIANTS.md) — actual all-nine cross-route identity audit, Fox authored bind difference, shared GUI-free reference factory with nine historical fingerprint parity tests, strict historical compatibility and pending route migration gates.
- [FBX codec](FBX-CODEC.md) — active TS import/export, standalone Rust conversion pipeline, raw object-ID/texture/material/skin semantics, independent acceptance and gaps.
- [Authored document and storage](AUTHORED-DOCUMENT-STORAGE.md) — actual frontend ownership, DTO/rig compatibility, local data, candidate repository, preview race, journal and cutover.
- [Native Rust core migration map](RUST-CORE-MIGRATION.md) — qualified standalone modules, active solver fixes, current authority and explicit integration boundaries.
- [QA, deployment and migration gates](QA-AND-MIGRATION.md) — reproduce evidence, run safely without touching owner profile, version and stage distinction, test selection and subsystem diagnostic checklist.

## 4. Rules for changing the design

1. Do not equate transport/codec acceptance with GUI behavior, or a staged package with an installed binary. Record source commit, package manifest, feature set and actual test results.
2. Use real source identity (rig fingerprint + ordered bones/rest; node/Video IDs and connection edges; revision+hash; private explicit camera state), never normalize away an identity difference. Preserve original bytes and historical failing evidence.
3. All front-end and MCP edits must flow through the same mounted owner and notify both presentations. State tokens/revisions are checked against actual live state, not inferred from previous screenshots. Existing editor sessions/consent are not silently replaced.
4. A durable transaction or renderer capability must refuse known unsupported state or return an explicit bounded failure. No successful silent data loss, guesses, default identity matrix, uncontrolled external file access or fallback to another editable store. Old path remains only an explicit qualified reference until new path passes real gates.
5. Keep tests and agent work isolated: separate private Wayland compositor/runtime and D-Bus (never import/set global user-manager environment), low-priority sequential heavy builds, no unreviewed upstream updates. Follow [AGENTS.md](../../coordination/AGENTS.md).

**Keep this atlas current:** update this index and the affected detailed file whenever routes, dependency graph, ownership, wire contracts, capability/validation rules or accepted formats change. Record the exact change in STATE/TASKS and cite the source tests. Do not retroactively label standalone milestones as in production.
