# Volume 2 — System architecture, ownership and native rendering

[Handbook](README.md) · [Interchange](INTERCHANGE.md) · [Mathematics](MATHEMATICS.md)

Source baseline 22b5b30c; separate historical topology and candidate state
are indexed in the handbook README. Paths refer to crates unless stated.

## SYS-01 — Runtime topology and migration boundary

The normal installed reference uses Tauri/TypeScript/Three.js, with native
Rust domains and renderer. The native GTK candidate moves GUI ownership to
Rust. Its source dependencies include gtk4 0.9, m2m-document, m2m-scene,
m2m-glb-scene, m2m-skin-core, m2m-skeleton-edit, m2m-retarget-map, m2m-remix,
m2m-fbx-transfer, m2m-glb-animation-export, wgpu-renderer and the Rust MCP host.
The application should have one authoritative editable state, not two
synchronized-but-independent editors.

```mermaid
flowchart LR
 U[Human GTK widgets] --> A[Mounted workflow authority]
 M[MCP stdio / local HTTP] --> I[Same-user IPC]
 I --> A
 F[Selected source bytes] --> C[Strict Rust decoders]
 C --> S[Canonical scene / source identity]
 S --> A
 A --> D[Joint, clip, document and library domains]
 D --> P[Render plan / pose]
 P --> G[wgpu GPU]
 G --> O[Accepted GTK frame and observation]
 O --> U
 O --> I
 D --> X[Validated export snapshot]
 X --> E[GLB/glTF or FBX writer]
 D --> L[Persistence / retained revision]
```

The diagram is the native architecture, not proof all format features or
all GTK interactions are available. The optional deformable-physics crate
currently has **no arrow** into the application. Legacy reference code
remains until actual route retirement. See the [older atlas](../architecture/README.md).

## SYS-02 — Canonical scene versus host objects

m2m-scene/src/lib.rs defines scene-local typed IDs, SourceIdentity and
SourceSpace, Node/RootSet/MeshInstance/Mesh/Primitive, Skin and JointBind,
Material/Texture/Image/Sampler, MorphSlot/MorphTarget and AnimationClip
with typed channels. A primitive owns indexed vertex attributes; a node
references instances rather than conflating mesh identity and joint names.
A skin binds ordered joints and inverse binds; per-primitive influences
are separate from mesh topology. A material references image/texture/sampler
objects, retaining distinct identities even when display names coincide.

The canonical affine type is f64, meters, column vectors, parent × local.
Format metadata belongs at boundaries; do not write source unit conversion
into every animation joint. Nodes can have several roots; validate
parentage and avoid cycles. Validate finite values, referenced IDs and
array dimensions, resource and attribute limits. Treat an absent bind or
ambiguous identity as a capability issue, not license to fabricate identity.

A source decoder can preserve format-specific data that the generic render
plan cannot express yet. Maintain original bytes/provenance and issue
a precise refusal on an incompatible requested export. Render expansion
(e.g. one vertex per triangle corner) is not authoritative source topology.

Source: m2m-scene/src/lib.rs, validate.rs, math.rs; m2m-glb-scene; m2m-fbx-scene.
See the [math conventions](MATHEMATICS.md#math-01--linear-algebra-and-precision).

## SYS-03 — Mounted state, revisions and frame acceptance

GUI and MCP share workflow operations through the mounted native editor.
MCP should read the active state and submit an intent against the current
state token, never create a second invisible scene. The controller checks
page, ownership and revision. A job that finishes after source, pose, view
or page changed must not apply its obsolete result. A pending operation
cannot be treated as an accepted frame.

Actual m2m-ui-gtk4/src/app_state.rs models page observations, library
observation, active gestures and editor_pending serials.
editor_frame() requires the exact accepted serial, source, expected view
(camera/time/generation), actual dimensions and compatible bone counts.
Expected state comes from the current owner, not from the old receipt.
This is the distinction between displaying a frame and permitting it to
authorize a pick.

```mermaid
stateDiagram-v2
 [*] --> Accepted
 Accepted --> Pending: new pose/camera/geometry
 Pending --> Pending: newer serial
 Pending --> Accepted: matching frame receipt
 Pending --> Pending: stale frame ignored for picking
 Accepted --> Editing: valid gesture / revision
 Editing --> Pending: transaction committed
 Editing --> Accepted: cancel/no change
```

An explicit refused operation should leave prior valid state intact.
Examples: stale mapping token, active pointer stroke, changed source
fingerprint, refused format or inaccessible model. Use the actual GUI
readback or snapshot, not an inferred status. Source: app_state.rs,
mcp_controller.rs, mcp.rs, viewport.rs; m2m-document/src/snapshot_sequence.rs
and observation_contract.rs.

## SYS-04 — Documents, history and durable storage

The m2m-document library is the shared validated DTO/evaluation boundary.
An animation document ties tracks and timing to rigorous rig identity.
An editor draft, an accepted preview, a persistent saved clip and retained
undo history are distinct. A draft can be canceled without deleting a
saved clip. Revisioned writes must compare the expected current state;
a stale keyframe change is rejected. A commit should stop preview, write
validated next revision and publish only the result actually accepted
by the owner.

m2m-persistence contains authority markers, repository, transaction/journal,
preflight, crash and compare-and-swap mechanisms. The installed reference
used revision-aware library handling and compensation; the candidate author
library reuses the relevant contracts. On failure, roll back only the
write belonging to that transaction, never a successful newer revision.
Undo commit restores a retained target under a new revision, not old
historical state in place. Bundled clips are immutable. Explicit owner
confirmation and deletion rules apply. See AUTHORED-DOCUMENT-STORAGE.md
in the architecture directory for historical details; current native
host code is author.rs, author_library.rs, persistence.rs.

Good crash test: write A, stage B, terminate after each durable transition,
restart, verify exactly A or a committed B and no duplicate writer.
A successful save is evidenced by repository and readback, not a toast.

## SYS-05 — Render pipeline and GPU resources

Source bytes are parsed into a scene or qualified renderer projection.
The renderer consumes vertex/index attributes, skin weights, a joint
palette and materials. Pose matrices change per sample; immutable
geometry and textures should be reused. GPU deformation and morph passes
produce current surface geometry, followed by material and depth/shadow
passes, grid and skeleton overlay, then frame delivery to the native GTK
presentation. Device capability and buffer limits are validated.

The displayed frame receipt couples source, pose, camera and dimensions
with the actual image. Readback/surface composition may dominate performance
even if geometry evaluation is cheap. Do not report GPU throughput as GUI
FPS. A paused unchanged scene should not issue redundant draws. Source:
wgpu-renderer/src/device.rs, skinned.rs, morph_gpu.rs, scene.rs, surface.rs,
floor_grid.rs; m2m-scene-render-plan; m2m-ui-gtk4/src/viewport.rs.

## SYS-06 — Materials, normal frames, shadows and transparency

Material evaluation must use authored material, not thumbnail color or a
variant-specific hardcoded palette. GLB metallic/roughness material,
Phong and Lambert FBX materials are different lighting models. Read
base-color/emissive textures in color space (sRGB converted for linear
lighting), data maps (normal/metallic/roughness/AO) as linear data; sample
the correct texture coordinate set and transform. An encoded image may be
referenced by several independent material bindings/samplers. Preserve
texture identity/pixels even if preview reduces resolution.

A normal map uses tangent space, requiring the correct tangent, normal
and handedness. Reflection/mirrored UVs can flip handedness; use correct
winding and normal transformation. Mask/Blend/Opaque control depth and
color presentation. An alpha mask is not opaque; double-sided rendering
must respect the face orientation and applicable model.

Here are three distinct artifacts:
- **True z-fighting**: nearly coincident depth values of surfaces.
- **Shadow acne**: self-shadow comparison errors from bias/resolution.
- **Skin collapse/intersection**: evaluated geometry is folded, compressed
  or crossing. Disabling shadow does not repair it.

The earlier native shadow audit found a world-space bias mismatch even
when normalized bias matched Three. For an orthographic shadow depth span
D, a normalized bias b corresponds to a physical scale |b|D. Copying b
while changing D can make the bias over 50× smaller. Test cast shadows,
grazing surfaces and actual self-shadow separately. Candidate material
qualification includes texture roles/UVs, Phong/Lambert and layered FBX
cases; broader PBR layers and residual artifact parity remain open.

Source: m2m-glb-scene/src/material.rs, m2m-fbx-scene/src/material_graph.rs,
m2m-ui-gtk4/src/native_materials.rs, wgpu-renderer/src/skinned.rs.
See [interchange material coverage](INTERCHANGE.md#io-05--fbx-materials-and-layered-textures).

## SYS-07 — Camera and observation conventions

The camera maintains position, orbit target, projection and aspect.
Framing derives from actual model bounds and viewport dimensions; do
not use a fixed human size for a large Dragon or a low fish. Six direction
helpers and projection code live in m2m-observation-geometry. Camera change
is an interaction with one owner; a turntable, axis transition and pointer
drag should not fight each other. Observed screen joints use the same
camera/frame as rendered geometry. DPI distinguishes logical widget
coordinates from physical backing pixels.

A screen hit requires correct NDC convention and depth policy, including
the original installed behavior when ported. For ray-plane drag see
MATH-06. Capture has separate metadata and can choose capture-only lighting
without changing user presentation. Source: m2m-observation-geometry/src/
camera_shake.rs, control_camera.rs, rig_frame.rs, view_helper.rs,
scene_camera_fit.rs; pose_capture.rs, observation_ipc.rs.

## SYS-08 — Performance and resource boundaries

Separate first-load cost (decode, upload, create resources) from steady
playback (pose, dispatch, draw, present). Profile both with exact revision,
GPU/driver, physical resolution, motion and active overlays. Avoid cloning
an entire texture atlas for every take or reloading a mesh for a status
query. A large JPEG may decode to hundreds of MB even when the file is
small. Candidate ordinary GLB preview can use a scaled native JPEG or
mip reduction to a 2048-pixel edge while retaining original encoded bytes
for export; this is display-only, not an arbitrary source texture rewrite.
Use sRGB-aware filtering for color and linear filtering for data maps.

The private large-texture evidence improved first render from 17.5 s to
approximately 3.5 s, and later accepted its actual original takes. This
is a first-frame result, not steady FPS. WGPU compute tests and a 60 FPS
older viewport transport measurement describe different systems. Measure
frame latency percentiles, CPU/GPU memory, open handles, update cadence,
readback bytes, resize and paused frames. Use the guarded test scheduling
in Volume 7; never bypass the owner's machine safety criteria.

## SYS-09 — Catalog, assets and identity

Rig families and variant metadata come from m2m-rig-catalog and source
manifest identity. Use exact rest-transforms/ordered-joint fingerprints
to identify compatibility, rather than family names alone. A differently
proportioned variant may have the same bone names yet different bind
matrices. Library records need exact clip IDs, timing and source provenance.
Model variant selection changes the model attached to the appropriate rig;
do not infer source pixels from a thumbnail. License/attribution for each
variant is retained in the catalog/UI and release notes.

The Linux external-static package separates verified data assets from
embedded code; metadata and SHA256SUMS identify the payload. Integrity
and path safety matter; the installer must not accept private candidate
packages merely because they contain an executable. See
[rig identity and variants](../architecture/RIG-IDENTITY-AND-VARIANTS.md),
scripts/stage-external-static-assets.py, m2m-document/src/rig_identity.rs.

For every new route update the ownership diagram, actual data identity
and capability table. Source qualification alone does not retire the
legacy route.
