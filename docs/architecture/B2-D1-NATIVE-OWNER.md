# Source-bound native viewport and six-camera capture integration boundary

[Atlas](README.md) · [Scene/renderer](SCENE-GLB-RENDERER.md) · [Migration map](RUST-CORE-MIGRATION.md)

This is the next integration design, not an activated renderer. Source-qualified `a69959a`, isolated renderer `a88ebe6`/`c066015` passed 22 pixel-exact live Vulkan frame pairs (nine rigs × two poses plus four Human controls); six explicit-camera geometry `9513c1e` passed 132 matrices/metadata and 6,120 joint projections against actual Three source. Legacy-compatible shader/sampler/mip only, not full source material support. Actual private variant selector accepts 57 identities and therefore **cannot** be coupled to a simple family-name lookup. Do not select either by family alone or by assumed bone order.

```mermaid
flowchart TD
  SRC[Verified current mounted source receipt + bytes SHA] --> DECODE[One strict GLB decode / validated scene]
  DECODE --> PREP[PreparedSceneDiagnostic + source node IDs / source root]
  OWNER[Current mounted editor owner + generation + actual world transforms] --> CHECK[Exact source identity, ordered nodes, finite affine matrices]
  PREP --> CHECK
  CHECK --> BOUND[PreparedPose bound to Arc identity]
  BOUND --> G[One existing GPU upload + skin/shadow shader]
  CAMERA[Typed current frame / six-camera geometry] --> G
  G --> FRAME[Real RGBA receipt with preparation/camera/input sequence]
  FRAME --> TILE[Existing checked tile/delta encoding and GUI]
  FRAME --> CAP[Qualified MCP camera capture]
  CHECK -. stale / unsupported .-> FAIL[Typed refusal, no replacement of prior committed view]
```

## Current host boundaries and required changes

- `src-tauri/src/lib.rs::NativeRendererState` currently stores `inner`, camera, raw f32 palette, skeleton overlay, wireframe, frame counter and delta baseline. `renderer_native_load_rig` constructs `SkinnedRig::load(path, None)`; default `ensure_native_rig` has a legacy lazy rig path. `renderer_native_configure` can replace renderer and invalidate delta; `apply_state` replays raw palette; `capture_native_delta_frame` currently calls `ensure_native_rig`, then applies raw pose and captures under renderer mutex. **Do not place candidate pose into those raw paths**: `GpuSceneState` explicitly refuses unbound palettes. Existing default route unchanged until qualified.
- `TauriNativeFrameAdapter.ts` currently sends legacy matrices, does resize/configure/load/pose/tile capture; normal public status advertises existing `72` MCP tools. Future explicit private scene diagnostic route must use independent verified asset receipt and complete source node-world mapping (not mesh name/slot), return exact owner/generation and invalidate image/tile baseline on source change or resize. The same renderer/preview owner is required, not a second editable scene.
- `PreparedSceneDiagnostic::prepare_pose` requires every typed source node world, exact count, narrow finite affine entries and identity expected mesh paths; composes actual world × raw inverse-bind. `prepare_reference_palette` is **comparison-only**; no production arbitrary raw matrix bypass even if joint counts match. `PreparedPose` has local Arc identity; do not serialize raw Arc/pointer or use externally supplied name as trust. Private host must keep its source-bound preparation token, validate monotonic owner revision and current exact source receipt, then map world matrices in source order. Reject missing/ambiguous, stale, unsupported material/instance/morph or bad transforms before publication.
- Transactional configure/change: build candidate scene and GPU resources off-owner, validate exact generation/current source immediately before swap under the same owner mutex; previous committed render and last valid frame survive typed refusal. Retain typed preparation + current pose for resize/reinitialization, not raw palette. Invalidate delta baseline only after accepted source/presentation change. Preserve camera/grid/shadow/wireframe/skeleton separately; stale prepare/capture cannot overwrite latest owner. Existing type-safe GPU diagnostic already demonstrated stale pose and wrong initial pose preserve previous frame, but actual Tauri resize/source switching has not yet been accepted.
- Six-camera capture should use `m2m-observation-geometry` explicit trusted current frame and source world joint mapping; convert Three WebGL [-1,1] clip depth to WGPU [0,1] using the explicitly checked homogeneous transform only. Capture actual pixels in the same source-bound scene owner; do not alter active camera/playhead or claim occlusion, picking or full material semantics from a matrix comparison. Separate known rest-only and actual animated pose/multi-variant acceptance. Preserve screen/backing/frame metrics and source receipt, capture camera metadata for reproducibility.

## Next acceptance sequence

1. Isolated renderer dependency/lock review (standalone old renderer lock currently fails offline on its unavailable/yanked font package; exact isolated tested lock has cache-driven transitive changes, do not wholesale overwrite canonical parent lock). Integrate optional diagnostic code after the currently claimed C4 Tauri feature lane is stable. Normal feature-disabled tests and source fingerprint unchanged.
2. Standalone actual Vulkan six-view comparisons from independent pinned Three camera fixtures: all nine×six×two projection types, exact matrix/metadata, distinguishable nonblank captures from same prepared source pose and independent camera control. Test invalid/stale identity and no silent source fallback. This work is underway separately.
3. Add a private default-off native host feature/armed disposable session, with typed scene and pose receipt and existing checked transport, no ordinary MCP schema change. Use known exact source-bound canonical assets only initially. Test normal route with private feature absent and source-revision races, resize, camera changes, same frame/delta baseline, source variant refusal. Host, frontend and sidecar all staged fresh and private. Test actual native capture/pose changes and original/export unchanged, including live MCP and GUI. No default activation from diagnostic alone.
4. Extend source coverage to actual variants/imported rigs, arbitrary source scene features/materials/props/overlay and editing; independent GPU/Three/Blender differential and visual acceptance. Only then replace qualified old Three logic. Physical 120Hz, full PBR, MSAA/backing quality and GPU/memory performance are distinct gates.
