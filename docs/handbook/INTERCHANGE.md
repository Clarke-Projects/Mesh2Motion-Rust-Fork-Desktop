# Volume 3 — File formats and interoperability

[Handbook](README.md) · [User guide](USER-GUIDE.md) · [Math](MATHEMATICS.md)

This volume documents the native Rust candidate, not an unrestricted promise
to support every feature of the FBX or Khronos specifications. Four tests are
distinct: admission, native presentation, animation evaluation and export.
A passed fixture qualifies only its exercised features, format direction and
exact revision. FBX-SKIN-NONORDINARY-NATIVE is blocked on the specialist lane,
GLB-COMPLEX remains open; earlier real native receipts substantiate the
listed case-specific features. No silent legacy fallback is the required
normal-FBX contract.

## IO-01 — Input dispatch, dependency containment, limits

```mermaid
flowchart TD
 A[File chooser / URI drop / managed MCP file] --> B[Explicit admission, limits and identity]
 B --> C{Format}
 C -->|GLB| D[Strict bounded decode]
 C -->|glTF JSON| E[Contain explicit buffers and images into GLB]
 E --> D
 C -->|FBX| F[Native Rust raw/scene/transfer]
 D --> G[Validated source snapshot]
 F --> G
 G --> H{Workflow}
 H -->|Geometry| I[Create, fit and bind]
 H -->|Skin| J[Retarget, original takes or mapping]
 B -->|invalid| R[Specific refusal; keep prior model]
 D -->|unsupported| R
 F -->|unsupported| R
```

GTK import_scene.rs checks the selected input set, reads bounded bytes and
uses a private contained snapshot for rendering/export rather than reopening
a changed source. Plain GLB input rejects extra resources; its external
companions are not automatically loaded. For JSON glTF, gltf_ingress.rs
admits explicitly selected relative resources or bounded base64 data, not
implicit network or filesystem traversal. For FBX use the actual supported
raw/transfer route and select required companions, not name guesses.

GTK top-level GLB input has a 64 MiB limit in import_scene.rs; glTF containment
also has a 64 MiB aggregate budget and maximum 256 selected dependencies.
Additional decode/texture/array limits exist. FBX uses the transfer crate's
own 16 MiB MAX_INPUT limit at this source checkpoint. The managed MCP import cap in the historical/current bounded
contract is 16 MiB, distinct from physical file selection. Do not circumvent
it using an arbitrary file path; use the local GUI if it accepts a larger
owner-selected input. Select original model or intentionally use the new
geometry-copy re-rig option; a skinned model is not silently stripped.
Never overwrite source bytes. Recover by correcting the input set and
retrying with a fresh current state.

## IO-02 — FBX container, object graph and parser

FBX binary files use typed records and object/connection tables; ASCII
files express the equivalent structure as text. Source object IDs, not
human names, link Model, Geometry, Deformer, Material, Texture, Video and
animation nodes/curves. Graph validation must resolve identities and
reject ambiguous/missing connections before projection. A duplicate display
name is not proof two objects are identical. Decompress and parse with
resource limits, reject malformed offsets, array lengths and unsupported
versions/features.

Native code: fbx-loader/src/{lib,ascii_editor,editor_raw,raw_settings}.rs;
m2m-fbx-scene/src/{node_graph,geometry_graph,material_graph}.rs.
The qualified ASCII/binary fixture lane demonstrated equivalent geometry,
bind matrices, weights and materials; real GTK import succeeded for
ordinary ASCII. This is not a specification-wide ASCII claim. Pathological
collisions, malformed structures and unsupported dialects need typed
failure. Source metadata and raw object IDs are retained for downstream
writer decisions. An external importer reading your file does not establish
that this parser supports its entire content.

## IO-03 — FBX geometry, spaces and attribute identity

FBX mesh control points can be shared by polygon corners. Layer elements
may be mapped by polygon vertex, control point, polygon or all-same and
use Direct or IndexToDirect reference semantics. Resolve each corner's
material, UV, normal and color data before triangulating. A seam may
legitimately duplicate a geometric position; do not merge vertices with
different UV/color/normal data. Preserve source control-point identity for
skin and morph transfer. Reflected axes or geometry transforms can require
reversed winding and tangent handedness.

FBX transform evaluation includes local translation/rotation/scale,
rotation order, pivots, pre/post rotations and geometric transform,
depending on the admitted route. Mesh geometric transforms and skeleton
node transforms are distinct; applying a geometry offset to both can
double it. Convert source axes and unit scale into canonical meters at
the format boundary. For example, 180 source centimeters = 1.8 meters;
writing meter values but declaring centimeter units gives a 100× error.
Tests must compare independent world geometry and bind orientation, not
just bone count or shape of normalized thumbnails.

Previously verified actual cases: static geometric transforms and mirrored
attachments, left-handed sources and reflected transforms, per-corner
vertex colors and multiple material assignment, tangent/binormal frames
with mirrored UVs. Blender/Three independent references confirmed the
geometry and attribute evidence. Source: m2m-fbx-scene/src/source_space.rs,
primitive_split.rs, geometry_graph.rs; fbx-loader/src/tangent_frame.rs.
See [MATH-01](MATHEMATICS.md#math-01--linear-algebra-and-precision).

## IO-04 — FBX skins, motion and blend shapes

Skin Deformer clusters pair source control-point weights with joint and mesh
bind transforms. Preserve original ordered influence rows and source
binding mode. The shared scene distinguishes LinearNormalized, LinearTotalOne,
LinearAdditiveOrdered, DualQuaternionNormalized, and
BlendedLinearDualQuaternion with per-primitive authored weights.
Rigid or other admitted source types are interpreted by their exact codec
contract, not treated as an arbitrary DQ mix. The independent linear
evaluator accepts nonnegative finite rows, uses identity/rest for empty
rows, rejects TotalOne sums above one, and does not reorder ordered additive
influences. An associate-model constraint is not inferred if source data is
missing. Formulas appear in MATH-03.

Motion is a time-domain description, not a series of display frame labels.
FBX animation curves contain channel values at source clock times and
interpolation/rotation semantics. Convert using source time mode, including
fractional rates. Preserve rotation order and shortest/explicit authored
branches where qualified; wrap crossings around ±180° must not reverse
motion. STEP and LINEAR may coexist within an FBX curve. Export preserves
their authored timing/flags for supported cases. Blender has been observed
to smooth STEP on import even with correct FBX flags, so independently
inspect flags and actual native evaluation as well as Blender's readback.

Blend shapes are additive source-space position (and supported direction)
deltas, with default weights and optionally animated weights. Do not bake
the nonzero default into the base mesh while also exporting the original
weight, which would apply the deformation twice. Morph topology and source
weights must match the source primitive. Candidate tests included
zero/nonzero default shapes, animated shape weights with skeletal motion,
and native import/export of Unity/Unreal and GLB examples.

Earlier advanced-mode cases passed actual native GPU plus export/reimport
and independent Blender verification (weight rows, textures, bind
orientation). Source: m2m-fbx-scene/src/{skin_graph,skin_weights,animation_graph}.rs,
m2m-fbx-transfer/src/{animation,animated_skin_export,transfer_morphs}.rs.
Specialist lane remains open/blocked; do not imply every skin mode ×
material × animation expression is supported.

## IO-05 — FBX materials and layered textures

FBX Phong and Lambert material semantics must remain distinct. Material
binding identifies the intended faces, and texture connections identify
semantic channel, possibly several ordered layers. A Video object can
contain embedded image bytes or reference a specifically selected local
companion. Two textures with the same name can use different object IDs,
samplers or transforms and must not overwrite one another.

Resolve UV mapping/set, translation, scale, rotation, wrapping and
handedness before shading. Native candidate previously verified rotated
textures, ordered diffuse layers with eight supported blend modes,
several eight-layer and multi-material fixtures, Phong and Lambert,
normal/bump/AO/specular/alpha/displacement case fixtures, and external
textures retained after deletion of the private staged source companion.
Independent readback checked the original ordered layer graph and
embedded byte identity rather than only color appearance. It also checked
mirrored tangent frames. A layered texture exported as one flattened
bitmap may be visually similar but is not source graph preservation.
Unsupported layer or material inputs require precise refusal, not
fabricated color or silent flattening.

Source: material_graph.rs, uv_graph.rs, uv_effective.rs in m2m-fbx-scene;
layered_editor_transfer.rs, layered_sample_plan.rs, layered_texture_source.rs,
selected_dependencies.rs, texture_uv_affine.rs in m2m-fbx-transfer.
See SYS-06 for rendering versus serialized material semantics.

## IO-06 — FBX output paths and independent verification

Candidate native export snapshots the actual selected target and sampled
animation. The supported preset (Unity/Unreal) controls format conventions,
not animation intent. Full content embeds mesh, skin, materials/textures
and selected clips; skeleton-only intentionally omits the mesh. Respect the
bone naming choice, source joint order/identity and actual bind pose; do not
write a posed joint as the default rest transform. Distinguish source graph
preservation from an ordinary reconstructed FBX; if the conversion cannot
preserve authored data, refuse instead of silently switching engines.

Source: fbx-loader/src/export.rs; m2m-fbx-transfer/src/{skin_export,
animated_skin_export,flat_export,editor_snapshot,phong_export}.rs, native
GTK fbx_export.rs.

Verification procedure for every feature/preset combination:
1. Hash the input and keep a clean source snapshot. Record mesh world
   dimensions, triangle/material assignments, hierarchy, ordered influences,
   inverse binds, texture bytes/roles and authored clip durations.
2. Run actual native import, playback/seek where relevant and save under
   a different name. Record exact output bytes and app revision.
3. Reimport using the native parser, plus independent Blender readback.
   Compare geometry and bind transforms in the same world units; compare
   material IDs and ordered layers, not just approximate color.
4. Sample animated keys and in-between points, including loop end, rotations
   crossing ±180°, contact, shape defaults and animated morphs.
5. Check negative cases, independent input unchanged, and typed refusal for
   unsupported modes. Successful earlier cases do not qualify an amended
   writer until rerun against the exact new revision.

Earlier real native textured roundtrips caught 100× dimensional shrink,
90° bind orientation error and duplicate texture-name aliasing; fixed
case-specific results demonstrate why independent readback is necessary.

## IO-07 — GLB/glTF input and resource semantics

GLB is a container with JSON and binary chunks; glTF JSON references
buffers/images through URIs or buffer views. Buffer views select byte ranges
and strides; accessors decode typed element data (component/count/type,
normalization, sparse representation where supported). Strict preflight
checks JSON/offsets/ranges and resource declarations before accessing
memory. The shared GLB decoder handles meshopt where qualified; a
declared required extension must not be silently ignored if unsupported.
The selected-resource containment adapter validates glTF 2.0, aligns
binary resources to 4 bytes, rewrites bufferView offsets and meshopt
offsets, and copies encoded PNG/JPEG images. It rejects multiple definitions
for the same image, malformed/oversize data, missing resource, path
traversal, colon/URI schemes and unexpected dependencies. Sample error:
"Select the referenced local companion resource: filename".

A primitive defines topology and attributes. Triangle strip alternates
winding each successive triangle; triangle fan shares the first index.
The native input/rig/export cases verified strips/fans and unused vertices
with original attribute rows. Do not infer vertex count from indexed
triangles: unused vertex rows can be preserved intentionally. Mesh render
corners can be expanded, but source output should retain relevant authored
attributes and face assignment. Nodes define hierarchy/TRS; skin joint
indices are local to the skin's ordered joint table, not arbitrary scene
node numbers. Morph offsets and weights remain separated.

Source: m2m-glb/src/{lib,strict}.rs, m2m-glb-scene/src/{geometry,material,
motion,topology}.rs, native gltf_ingress.rs, import_scene.rs.

## IO-08 — GLB/glTF output, animation channels and roundtrip

The native export path uses a validated snapshot, not mutable current
pose in place of rest. Bind restoration applies only to the private
output copy. Inverse binds, skin joints and rest transforms must match.
Equivalent multiple skins can be accepted only when semantic ordered
joints and inverse-bind values agree; that is not permission to conflate
different skins. The fish rest-pose regression previously detected duplicate
equivalent skins and animated default transforms; restoration and acceptance
were corrected. Zero-motion tracks may still have a real positive duration.

glTF tracks have explicit sample times, interpolation and channels targeting
node TRS or supported morph weights. A uniform STEP sampler represents a
piecewise constant channel; a single glTF sampler cannot losslessly represent
arbitrarily mixed STEP and continuous segments. Mixed preview evaluation is
separate from export; refuse an unrepresentable result instead of merging
colliding Float32 timestamps or losing a discontinuity. Check supported
CUBICSPLINE cases explicitly rather than assuming generic support.

Source-preserving original retarget input export can return exact accepted
GLB bytes; a new retargeted clip is necessarily a changed output. The private
41-joint original model take test produced byte-identical input/output; the
newly retargeted Walk preserved mesh/weights/images but failed deformation
metrics. Neither result proves general GLB feature completeness.

Source: m2m-glb-animation-export; native full_glb_export.rs, display_export.rs,
m2m-document/src/glb_skin_cleanup.rs. Verify both full mesh and skeleton-only
when offered, duration and semantic channels, rest pose and material bytes,
multiple selected clip ordering, then native and independent reimport.

## IO-09 — Format capability and internal documents

| Format / operation | Native candidate status | Important boundary |
|---|---|---|
| GLB geometry and skin | Actual native workflow cases passed | Supported attributes/limits; source clip and re-rig semantics differ |
| GLB own original take export | Case-specific byte-identical original | Not a promise for edited output |
| JSON glTF plus selected resources | Actual native import/export cases passed | No implicit/network dependencies; bounded JSON containment |
| FBX binary ordinary | Actual native Rust route cases passed | Not all dialects or advanced expressions |
| FBX ASCII ordinary | Case-specific real GUI checked | Exact admitted parser/version/features only |
| FBX advanced skin, materials, animated shapes | Multiple actual GPU/roundtrip cases passed | Specialist overall task remains incomplete |
| JSON animation document | Native authoring document path | Schema, revision, rig fingerprint, validation and compatibility |
| ZIP/managed resource bundles | Internal bounded archive policy | Not a blanket arbitrary archive import |
| DAE/OBJ/VRM/BVH and others | Not advertised as verified native candidate ingress | Check actual registry; do not infer legacy support is native support |

The present GTK visible ingress prompt is GLB, FBX and glTF + selected
companion files. Future format additions must register actual supported
direction/workflow, bounded parser requirements, independent fixtures,
refusal behavior and feature coverage. m2m-archive and managed transport
modules enforce limits rather than operating on arbitrary filesystem paths.
The animation document is for editing; GLB/FBX are interchange outputs and
carry different information. Keep both when exact edit history matters.
