# Scene data, GLB codec and native viewport architecture

[Architecture atlas](README.md) · [QA, deployment and migration gates](QA-AND-MIGRATION.md)

**Snapshot:** 2026-12-26 00:58 CET, branch `m2m-034-native-wgpu`. Ordinary staged `460172f` passed all-nine native workflows, 31 MCP marker groups and actual 2× ~60 FPS. Strict scene/GLB and material/morph candidate accepts all 22 actual scene corpus files. Source-bound GPU and six-camera diagnostic is committed `c00ee8e` behind explicit non-default feature, 54/54 normal + 54/54 feature renderer tests and Clippy; actual canonical Vulkan 22/22 frame pairs and 44 PNGs byte-identical to earlier isolated runs. Isolated six-camera actual capture `090a8d0` proved 108/108 exact RGBA camera-matrix pairs (nine rigs×six×two projections) in checked source rest poses. This is not active editor camera/MCP capture owner, animated pose, broader material coverage or a user installation claim. See [native source-bound owner integration boundary](B2-D1-NATIVE-OWNER.md).

## 1. Ownership and paths

```mermaid
flowchart LR
    GLB["Bundled / owner-provided GLB"]
    FBX["FBX input"]
    JS["Three.js and TS interaction/editor<br/>Mesh2MotionEngine"]
    FBL["FBX codec lane<br/>fbx-loader independently qualified"]
    CODEC["m2m-glb<br/>one native GLB decoder"]
    LEGACY["wgpu-renderer::gltf::SkinnedRig<br/>renderer-specific projection"]
    NATIVE["NativeRenderer / offscreen WGPU<br/>color, depth, shadow, grid"]
    IPC["Tauri renderer_native_*<br/>exact binary / M2D1 / M2D2"]
    CANVAS["TauriNativeFrameAdapter<br/>Canvas2D + transparent WebGL helpers"]
    CAPTURE["MCP observations<br/>authorized TS offscreen camera capture"]
    STRICT["parse_glb_strict<br/>typed preflight"]
    ADAPT["m2m-glb-scene<br/>standalone candidate adapter"]
    SCENE["m2m-scene::ValidatedScene<br/>immutable pure domain"]
    DOC["m2m-document<br/>animation-document/v1 separately"]
    GLB --> JS
    GLB --> CODEC
    FBX --> JS
    FBX -. "native lane; see FBX architecture / acceptance" .-> FBL
    CODEC --> LEGACY --> NATIVE --> IPC --> CANVAS
    JS -->|"exact active pose and camera / visual state"| IPC
    JS -->|"authoritative offscreen rig"| CAPTURE
    JS -->|"compatible workflow fallback"| CANVAS
    CODEC -. "same parser, opt-in mode" .-> STRICT
    STRICT -. "not linked to production scene authority" .-> ADAPT
    ADAPT --> SCENE
    SCENE -. "future qualified projection; no current link" .-> LEGACY
    SCENE -. "future verified rig-catalog bridge" .-> DOC
```

Solid production paths are qualified in their documented modes, not a promise that every file format feature has native rendering parity. The dotted adapter path is only a standalone candidate. The existing GUI owns the actual live model, interactions, playback and editor state; a Rust preview cache does **not** make a second editable scene authority. The native MCP server is a client of the live app's state, not an independent viewport. `m2m-document` describes versioned editable animation documents/validation, not the general interchange scene or GPU vertex format.

## 2. Exact code map

All paths below are relative to the repository root.

| Boundary | Files and symbols |
|---|---|
| Shared binary/metadata decoder | `src-tauri/m2m-glb/src/lib.rs`: `Glb`, `Accessor`, `parse_glb`, `parse_glb_impl`, `read_accessor`, `read_buffer_view_bytes`, `decode_meshopt_attributes`, `decode_signed_quaternion_filter`. CPU-only, contained GLB bytes, no filesystem/network/Tauri/WGPU dependencies. Uses serde_json and meshopt-rs attribute decompressor. |
| Strict codec preflight | `src-tauri/m2m-glb/src/strict.rs`: `StrictLimits`, `StrictGlbError`, `StrictErrorKind`, `validate_metadata`; `parse_glb_strict` invokes the **same** decode path with its opt-in validation branch. No alternate binary parser. |
| Renderer projection | `src-tauri/wgpu-renderer/src/gltf.rs`: `SkinnedRig::load`, `parse_primitive`, `parse_animation`, `validate_triangle_mode`, `validate_mesh_transform_path`, `validate_shared_skin_material`, `skin_matrices`. Uses m2m-glb and produces packed GPU vertices, indices, one material/selected skin palette, and a bounded animation representation. |
| GPU rendering | `src-tauri/wgpu-renderer/src/{lib,device,skinned,scene,floor_grid,skeleton,math,config}.rs`: `NativeRenderer`, device initialization/readback, skinned model + shadow pipeline, floor/grid and skeleton visuals, `RendererConfig`. GPU-private. |
| Tauri host | `src-tauri/src/lib.rs`: `NativeRendererState`, `RendererNativeStatus`, `renderer_native_configure`, `renderer_native_load_rig`, camera/pose/light/grid/wireframe/skeleton setters, `renderer_native_frame*`, `renderer_native_pose_frame_*`, `capture_native_delta_frame`, disposal. Retained visual state survives resize; lock order owns renderer before pose/overlay/delta state. |
| Lossless frame protocol | `src-tauri/src/native_frame_delta.rs`: `NativeFrameDelta::encode`, `encode_tiles`, `invalidate`, `decode_pose_matrices`. Separate `src-tauri/src/native_skeleton_overlay.rs` (`NativeSkeletonOverlayState`) retains only valid overlay state. |
| GUI adapter & input authority | `mesh2motion-app/src/Mesh2MotionEngine.ts`: WebGL interaction scene, `active_skinned_meshes`, `get_native_joint_matrices`, `sync_webgl_rig_for_native`, `attach_tauri_native_frame_adapter` callbacks. `rendering/NativePoseBridge.ts::capture_native_joint_matrices` extracts current Three skeleton matrices in original joint order; `rendering/NativeRigSelection.ts::selected_native_rig_id` and prop guard; `rendering/NativeCanvasComposition.ts` controls canvas stacking, duplicate draws, capture scope. |
| GUI frame lifecycle | `mesh2motion-app/src/rendering/TauriNativeFrameAdapter.ts`: `TauriNativeFrameAdapter`, `calculate_native_frame_size`, `negotiate_native_frame_limits`, M2D1/M2D2 decoders, capability selection, one capture in flight, exact painted-input snapshot and fallback. `RendererLifecycle.ts` owns interaction-renderer lifecycle. |
| Explicit surface mode | `src-tauri/wgpu-renderer/src/{surface,window}.rs`, `src-tauri/src/bin/mesh2motion-rust-fork-desktop-viewport.rs`, `renderer_surface_*`/`renderer_viewport_*` commands: separate optional native-window/surface mode. Do not equate this mode with normal embedded Canvas2D playback or claim the normal app has zero readback. |
| Preview library assets | `src-tauri/src/preview_assets.rs::animation_preview_asset_path` resolves only bundled rig + light/dark animation filename keys, canonical resource directory containment and actual file. Invalid/traversal/symlink outside bundle refused. Does not read arbitrary owner resources. |
| Scene domain candidate | `src-tauri/m2m-scene/src/{lib,math,validate}.rs`: typed dense IDs, `Scene::validate` → `ValidatedScene`, parent-relative `Affine64`, world and geometry transforms, exact normalized sparse LBS via `deform_point`, static and typed dynamic morph sampling before skin via `morph_point_at` / `deform_point_at`, material/texture/image/animation graph. No native scene store or serialization of authority. |
| GLB scene adapter candidate | `src-tauri/m2m-glb-scene/src/{lib,geometry,material,motion}.rs`: `decode(bytes,&ImportLimits)`, strict parser + bounded graph/geometry/material/skin/clip mapping and final scene validation. Local standalone crate depends only on m2m-glb, m2m-scene and pinned serde_json. No production renderer/desktop/sidecar dependency on it yet. |
| FBX boundary | `src-tauri/fbx-loader/src/{lib,export,raw_settings}.rs`: native independent loader/exporter, format-specific scene and original source identities. Its output is **not yet** the m2m-scene authority or the GLB renderer projection. See companion FBX lane architecture and independent oracle reports for exact native/legacy workflow support and outstanding material/video identity checks. |

## 3. GLB decoder and scene data contracts

### Live renderer route (existing behavior, corrected quaternion data)

`SkinnedRig::load(model_path, optional_clip_path)` reads bytes at the renderer's authorized resource boundary and delegates GLB parsing, meshopt and accessor reading to `m2m-glb::parse_glb`. This API retains historical permissive envelope/accessor behavior except the deliberate signed quaternion correction. It is not the strict validator. The projection deliberately bounds what it can faithfully render: TRIANGLES indexed, required positions/normals, four skin weights, one compatible joint palette and material, at most 1,000,000 vertices / 3,000,000 indices / 256 joints. Shared/multi-primitive/mesh rendering is allowed only with equivalent skin/material and qualified transforms (Fish/Shark has two meshes). Unsupported mode/transform/material conditions can refuse; no general multi-material renderer is claimed. PNG decoding, mipmaps, GPU data and shaders remain renderer-private. Legacy animation evaluator supports STEP/LINEAR; CUBIC is not silently projected as linear. `skin_matrices(t)` evaluates joint world × source inverse bind. When GUI supplies current Three skin matrices, it overrides native animation evaluation with the actual current interaction pose rather than inventing matching playback timing.

### Strict scene route (not activated)

`parse_glb_strict` adds exact envelope/chunk order/length, typed extension declarations/location, declared buffer/view/accessor local ranges, alignment, sparse refusal, external URI refusal, bounded decoded/aggregate allocation, and supported meshopt filter/virtual fallback checks before decode. `StrictGlbError` distinguishes malformed, unsupported, resource limit, missing resource and codec errors; absolute paths and unknown fields do not become guessed assets. Strict codec preflight is **not** full general scene or renderer capability validation.

`m2m-glb-scene::decode` maps this decoded data into typed node/mesh/primitive/root IDs. Dense source order and original numeric source node IDs preserved, duplicate names legal, parent-relative column-vector transforms, RH Y-up/meters convention, no implicit retarget/flattening. `geometry.rs` maps exact triangle topology, positions/corners, normals/tangents, all UV and color sets, material assignment, authored sparse nonzero skin slots without pruning or renormalizing. `material.rs` retains encoded contained image bytes and header-proved dimensions, source texture/sampler identity and typed color-space roles; does not claim decoded image CRC/JPEG pixel validation or a pixel-matching PBR implementation. `motion.rs` maps exact explicit inverse-bind palettes (including no mesh in clip files), per-NodeId STEP/LINEAR/CUBIC translation/scale/quaternion and ordered per-target scalar morph-weight tracks, times and separate tangent arrays. `Scene::validate` checks whole graph, aggregate limits, reference and attribute cardinality, ordered unique key times, feasible finite normalized rotations and skin weights, material/texture consistency, then returns immutable scene.

```mermaid
flowchart TB
    S["ValidatedScene (immutable)"]
    N["RootSet -> NodeId (graph and local affine)"]
    M["MeshInstance -> MeshId -> PrimitiveId<br/>position pool / corner mapping / triangles"]
    SK["SkinId ordered joint NodeIds<br/>optional actual source IBM palette"]
    B["SkinBinding per instance<br/>skin + primitive sparse rows"]
    E["BindEvidence<br/>ExplicitWorld OR SkinInverseBindPalette"]
    MAT["MaterialId -> typed texture roles<br/>TextureId -> ImageId + SamplerId"]
    CL["ClipId -> NodeId/property<br/>STEP / LINEAR / CUBICSPLINE"]
    S --> N --> M
    S --> SK
    N --> B --> SK
    B --> E
    M --> MAT
    S --> CL
```

Bind evidence is crucial: `BindEvidence::ExplicitWorld` uses independently authored mesh/joint bind worlds and checks B_j(bind) * G_j = M_bind. `SkinInverseBindPalette` uses actual authored skin palette for exact world-space LBS Σw_j B_j(t) G_j p. Default node world is **not** presumed bind pose, and mesh-node transform is not applied twice. Detached clips retain true IBM palettes without fabricated mesh/binding. Incompatible, missing or conflicting evidence is refused. Format A to B conversion, general renderer batches, immutable native scene authority and real rig/document mapping are future separately qualified consumers, not current app behavior.

### Qualified material and morph scene capabilities (standalone)

`ae7babd` added typed ordered color sets and actual source inverse binds, GLTF PBR IOR/specular/clearcoat fields and individual texture roles. `159d0f2` independently qualified strict-only admission of exactly KHR_materials_ior, KHR_materials_specular and KHR_materials_clearcoat at direct material locations; illegal/undeclared/wrong-location/nested extensions remain explicit refusal. Official Khronos schemas allow IOR zero or >=1 and finite nonnegative HDR specular color (not clamped at 1). The actual Wolf3D reference uses 2.3713576793670654 in all three specular channels. Horse/Snake have genuine IOR/specular/clearcoat fields and two color streams; Spider has specular factor; Mixamo reference has two material specular colors. Real strict codec **22/22** byte-identical to corrected legacy; the first material-complete standalone Scene gate accepted 21/22, correctly refusing actual Wolf3D morph data. Its independent material/resource graph passed eight materials, fifteen embedded JPEGs, three samplers, HDR IOR/specular and exact source image bytes.

`d42698e` represents the actual eight Wolf3D POSITION morph targets (EyeLeft/EyeRight/Head/Teeth, mouthOpen/mouthSmile, three nonzero and five zero). All **22/22** real scene corpus now accepted, preserving true source slots/labels, optional authored mesh default weights and distinct instance overrides, position deltas indexed by points, direction XYZ delta streams indexed by corners, not silently dropping zero default weights/zero target data. `ValidatedScene::morph_point` resolves static weights and sums local morph deltas before skin LBS. Independent real Wolf3D Three.js source-byte and matrix oracle verified all eight target samples at signed blend weights and default/changed skeletal pose to geometry 1e-10 / world 1e-8 tolerance. Direction streams are retained; consumer normal/tangent evaluation and rendering remain separate.

`dce24e4` adds `ChannelValue::MorphWeights(MorphTrack)`, with authored ordered scalar vectors at per-node actual mesh slot width, distinct key values and CUBIC in/out tangent rows. `sample_morph_weights` handles STEP/LINEAR/CUBIC Hermite with exact time interval factors, endpoint holding within clip and no implicit loop. Missing per-node track retains actual instance override/mesh default or implicit zero. `morph_point_at` and `deform_point_at` sample weights before LBS; the caller explicitly supplies skeletal pose matrices (no hidden pose/time inference or mutation). Independent actual Three.js GLTFLoader + AnimationMixer oracle verifies 42 samples (all three modes, two instances, real changed child-joint pose): max scalar/geometry/world absolute error 4.440892098501e-16. Source shape/cardinality, malformed track, sparse/unknown features and resource limits fail closed. Latest Scene20/20, adapter11/11, strict Clippy both. `coordination/plans/M2M-035-B1-morph-targets.md` tracks remaining direction consumer evaluation, GPU projection, explicit export/FBX feature parity, document/editor workflow and scene authority integration; no native renderer/desktop activation.

## 4. Native WebView transport, visual composition and performance

```mermaid
sequenceDiagram
    participant TS as Mesh2MotionEngine / Three
    participant AD as TauriNativeFrameAdapter
    participant HOST as NativeRendererState
    participant GPU as offscreen WGPU
    participant CAN as Canvas2D
    TS->>AD: native rig ID, backing px, camera, exact joint matrices, visual settings
    AD->>HOST: status / configure / load (on change)
    AD->>HOST: pose + frame tiles, base sequence
    HOST->>GPU: retained camera/pose/overlay + capture at backing resolution
    GPU-->>HOST: exact packed straight RGBA8
    HOST-->>AD: M2D2 keyframe / disjoint patches / no change
    AD->>CAN: validate dimensions, base, sequence, descriptor bounds; putImageData
    Note over TS,CAN: WebGL retains interaction and helpers; duplicate rig/grid/shadows hidden
    Note over AD,HOST: paused + unchanged exact visual signature => no native capture IPC
```

- **Resolution and alpha.** Original blur was 1 MiB/CSS-pixel cap even with native multisampling. Interaction renderer reports actual drawing buffer via `getDrawingBufferSize` (includes DPR); `calculate_native_frame_size` uses negotiated backend maximum edge 4096 and total 32 MiB RGBA8, maintaining aspect with explicit bounds. No silent blur-inducing cap within negotiated capability. Native `device.rs::unpremultiply_rgba8` exact lookup converts alpha at readback (0→transparent color, 255 unchanged, per-channel formula rounded/clamped). Test exhausts alpha/channel combinations. Native floor/grid, light/shadow and WebGL canvas transparent composition avoid double shading/duplicate passes.
- **Capabilities.** Status independently exposes binary frames, delta v1, tile v2, combined pose+delta, exact limits, supported rigs and hidden skeleton visibility support. Legacy base64/raw binary and M2D1 remain available when negotiated; not alternate quality settings. M2D1 = magic, width/height/sequence/base/rectangle bounds (36-byte header) + exact packed RGBA8. M2D2 = magic, width/height/sequence/base/patch count (24-byte header) + bounded 16-byte descriptors and exact patches. Tiles 64 px, at most 32 patches, merge disjoint runs; choose tile subset/bounding box/full keyframe by exact byte cost plus conservative per-patch penalty. Base=0 full keyframe; no-change empty payload. No lossy compression or reduced DPR.
- **Ordering.** `decode_pose_matrices` bounds finite column matrices (256 joints × 16 elements max); combined atomic pose/capture under renderer→pose/overlay/delta locks, one frontend capture in flight, resize/load/dispose invalidates retained baseline (sequence stays monotonic), stale epoch/sequence/base/dimension/malformed length or overlapping patch refused before canvas mutation. Recovery full keyframe. Canvas puts exact replacement RGBA, not alpha blends or guessed pixels.
- **Composition and fallback.** `NativeCanvasComposition` hides duplicate WebGL skinned body, floor-grid and shadow pass during native active mode, preserves original visibility, restores on fallback, and synchronously restores active bodies only while MCP offscreen observation cameras capture actual rig; then restores composition in a finally block. Props requiring shared depth, weight-painted views, unsupported selected native rig/pose and unsupported capability select WebGL deliberately instead of silently drawing an incompatible model; transient invalidation clears previous native pixels and hides stale WebGL rig, preserving helpers until a valid new frame. No stale old pose may flash. The independent physical/wide-hardware native surface path is not a claim that WebView readback is eliminated.
- **Adaptive idle.** Keep 60 Hz polling for input responsiveness, skip native frame/pose IPC only with explicit paused motion hint AND identical last successful painted visual inputs canonicalized to f32: rig/epoch/dimensions/camera/pose/light/floor grid/wireframe/skeleton visibility+segments. `marketing/MarketingBootstrap.ts` supplies actual playback state/authoring/selecting-rig activity in Explore; turntable, camera shake, view helper animation or unknown routes active. Hidden overlay requires no geometry; visible empty rejected, hidden stale state not poisoned; native overlay module applies atomically across renderer replacement. Any failure, fallback, resize, rig reset or visual change invalidates; paused camera/grid changes wake next poll. Pause CPU is not zero because interaction/render loop still exists; do not generalize to all workflows.

## 5. Evidence and release gates

| Qualification / date | Evidence (scope, not blanket claim) |
|---|---|
| Original full-res native transport | `coordination/reports/M2M-MCP/native-quality/DELTA_QUALIFICATION.md`: 2× backing 1340×1226, 60.003 native FPS initial / 59.806 repeat, 86.78% wire savings (879,168 median bytes) from same motion; CPU 139.56% of one core vs lower-resolution 160.71% baseline. |
| Adaptive paused idle | `native-quality/ADAPTIVE_IDLE_QUALIFICATION.md`: same physical backing, previous 932 native frames/15.45s and 71.41% one-core CPU → zero native frames and 42.17%; actual camera/grid edit produces exactly one frame with screenshot change, resumed 59.687 native FPS. Native app test: hidden overlay state defect caught and fixed. |
| Shared codec/refactor integrated old checkpoint | `native-quality/SHARED_GLB_INTEGRATED_QUALIFICATION.md`: staged f50fcbb 31 workflow markers, 273 real MCP calls, 72-tool schema unchanged, 2× 59.577 stock / 59.771 resume / 59.401 preview, zero paused frames; manager fingerprint unchanged. This predates signed quaternion correction; not the newest benchmark. |
| Critical shared decoder correction | `coordination/plans/M2M-035-B1-shared-quaternion-decoder-defect.md`, `src-tauri/m2m-glb/tests/fixtures/{legacy-decoder.tsv,corrected-decoder.tsv,meshopt-quaternion-oracle.tsv}`, `tools/meshopt-reference` (independent Rust generator). Pinned meshopt-rs 0.1.2 quaternion filter treated signed i16 as u16. Old root/local orientation errors almost 180°. Fixed shared signed filter only. Independent production Three.js meshoptimizer WASM: 8,117 source rows/32,468 components, 32,450 exact, 18 ±1 LSB, max orientation difference 0.003455°. Old 22/22 hashes provably recover by replacing only corrupted quaternion bytes, all 13 nonclip hashes unchanged. New/old renderer fingerprints separately pinned. 12 decoder, 3 standalone scene adapter (17/22), 53 renderer tests + strict Clippy. |
| Actual corrected GPU proof | `native-quality/CORRECTED_QUATERNION_GPU_QUALIFICATION.md` and framed 18-frame contact sheet: all nine actual Vulkan model/clip pairs at two actual timestamps, nonzero moving/textured pixels, Fish two meshes, Human shadow/light toggles; fresh manager fingerprint unchanged. 9/9 twice. Direct GPU diagnostic not blanket native desktop or physical monitor acceptance. |
| Normal staged corrected runtime | Task board 83e2ca9: normal e89a49f package verified, 31/31 native live workflow markers, actual 273 MCP calls (209+53 stdio +11 HTTP), exact 72-tool schema fingerprint `54390dc3e35a1447b2d3205a08b73975bfbc0765154c03e92a604fdd0badb45e`. Full-res newer performance and repaired all-nine live matrix in root lane; consult current board/report rather than treating historical screenshot counting as complete. No owner install/activation changed by these qualification-only tasks. |

Before adopting the new scene adapter in the renderer/app, require exact feature capability assessment and independent fixtures (matrix/deformation, geometry/UV/material/texture identity, all skin/clip tracks including detached palettes), legacy projection parity for each eligible input, explicit refusal otherwise, actual nine-rig native interactive + MCP + new supported variant workflows, full-resolution 60 Hz active and paused responsiveness/recovery checks, and owner-safe installation/rollback. The user-manager environment must remain isolated (never export temporary XDG_RUNTIME_DIR/DISPLAY/WAYLAND_DISPLAY into persistent manager); QA uses scoped disposable runtime/bus. Physical 120 Hz scanout, broader general materials/GPU scene support and persistent scene authority migration remain separate gates.

### Further reading

- `coordination/plans/M2M-035-B1-scene-contract.md`
- `coordination/plans/M2M-035-B1-general-glb-adapter.md`
- `coordination/plans/M2M-035-B1-khr-material-extensions.md`
- `coordination/plans/M2M-035-live-module-migration-audit.md`
- `coordination/TASKS.md`, `coordination/STATE.md`, and the other architecture subsections for MCP, document/persistence, UI workflow and FBX.
