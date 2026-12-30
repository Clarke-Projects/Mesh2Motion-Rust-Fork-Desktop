# Volume 1 — User guide and Industrial Workshop GUI

[Handbook](README.md) · [Interchange](INTERCHANGE.md) · [Rigging](RIGGING-ANIMATION.md)

This guide describes the native GTK candidate 22b5b30c, with qualifications
from the older ab0bdd11 inspection build where stated. Exact button text was
checked against the candidate's GTK source. Available menus depend on the
current model, step, and revision. Do not treat legacy web screenshots as
native parity evidence.

## GUI-01 — Getting started and keeping models safe

Mesh2Motion takes a model and a skeleton, evaluates a pose or animation,
and produces a file suitable for a separate engine or editor. A *mesh* is the
surface, a *rig* is the joint hierarchy plus rest transforms and a *skin* is
the assignment from vertices to joints. A clip changes the local transforms
of those joints over time. Textures, inverse bind matrices and clip data
are not interchangeable.

Launch the installed application using its desktop entry. Check About for
the product and build revision. Private GTK builds are separate previews:
do not replace the installed package by copying a preview executable. Keep
original assets and existing saved clips; export to a new filename. The
normal installer and rollback procedure are described in [Volume 7](DEVELOPMENT.md#dev-04--build-installation-and-rollback).

Choose a workflow:

| Goal | Tab | Output |
|---|---|---|
| Browse known assets and motions | Explore | Selected library animations |
| Fit and bind a reference skeleton to geometry | Use Your Model | Newly bound model |
| Keep an existing skeleton and apply motion | Use Your Rigged Model | Original takes or retargeted clips |
| Combine two source motions | Remix | Composed animation |
| Create or modify keyframes | New Animation | Draft, saved clip, GLB |

The private preview and installed application use different isolated data
during testing. They may not show the same saved clips or preferences.

## GUI-02 — Industrial Workshop design and navigation

The top navigation selects the five workspaces; the gear opens settings.
The viewport is the interactive center, the left rail contains rig/model
choices where applicable, the right rail contains animation/workflow
controls, and a lower timeline handles actual playback. Active selections
are indicated by amber outline/fill, not solely by text. The status bar
reports readiness and native revision/rendering context.

| Token | GTK CSS | Purpose |
|---|---|---|
| App | #151722 | Background |
| Paper | #11141F | Header/status |
| Viewport | #191D29 | Scene background |
| Panel | #232838 | Dock surfaces |
| Control | #2D3342 | Interactive widgets |
| Border | #353C4B | Separation |
| Indigo | #444D76 | Secondary brand accent |
| Amber | #F6A34C | Selection/action |
| Text | #E3E9F3 | Primary copy |
| Secondary | #929BAB | Secondary copy |
| Success | #76BC95 | Ready status |

Source: m2m-ui-gtk4/src/theme.css, workshop.rs, explore.rs, poster.rs, settings.rs.
The owner design package under docs/branding remains the visual authority.
Use keyboard focus and textual states as well as color, preserve panel
scroll position when selecting a model, and allow compact viewport sizing.
The footer/version never substitutes a mock status. Full design approval,
accessibility and DPI testing are release work, not implied by CSS.

## GUI-03 — Explore the animation library

1. Open **Explore**, then pick Human, Fox, Bird, Dragon, Kaiju, Spider, Snake,
   Fish or Horse. The model list filters to compatible source variants.
2. Pick a model tile. The selection border and viewport must refer to the
   same object; changing a model must not reset the left scroll unnecessarily.
3. In **Animations**, select Library or Selected; filter by text, tag or
   Favorites. The star changes a favorite. A checkbox selects a clip for
   download; clicking a preview plays the clip. Selection and playback are
   different states.
4. Use play/pause, previous/next frame, the scrubber, Loop and playback speed.
   The 30-fps display ruler is a presentation convention; the source clip
   can have a different sample rate. Frame count alone is not duration.
5. On compatible Human rigs, **Props** attaches actual bundled props to either
   hand; choose Remove to clear. A prop is not merged into a skin by merely
   drawing it.
6. Select the required clips and open Download options. Choose the supported
   output and contents, then save to a new file.

Source: explore.rs, catalog.rs, props.rs, display_export.rs. Actual full
native regression earlier verified 326 bundled clips across nine rig
families, 978 frames; a new revision still needs its own live sweep. The
split-face variant and original gold mannequin are separate source assets;
color comes from the actual mesh material, not the thumbnail.

## GUI-04 — Use Your Model: create a rig

Use this for geometry you want to bind anew. The original source is never
the editable output path. Candidate control flow:

```mermaid
flowchart TD
 A[Choose / drop model] --> B[Align model and choose skeleton]
 B --> C[Position joints]
 C --> D[Bind model with Rust]
 D --> E{Optional weight editing?}
 E -->|yes| F[Paint weights, continue]
 E -->|no| G[Bound export]
 F --> G
 G -->|Edit skeleton / rebind| C
 C -->|Back| B
 B -->|Unload| A
```

1. **Drop 3D model here or browse…** accepts the registered GLB, FBX and glTF
   routes. When formats have companion textures/buffers, select the requested
   local files. Cancel should retain the previously loaded model.
2. For an already skinned GLB/glTF, **Remove existing rig (re-rig private
   GLB/glTF copy)** strips the old skin and clips from the *working copy*,
   not the input. Leave it unchecked for ordinary unskinned geometry.
   This option does not infer a new skeleton or its topology. To preserve
   and retarget the original rig, use the next tab. This option is absent
   in ab0bdd11.
3. Check orientation and floor contact; use X/Y/Z rotation, Reset position,
   Auto-align to floor, model position, reference skeleton, hand skeleton
   and Scale skeleton. **Fit reference template to mesh bounds** adjusts
   the selected template's scale and offset to the aligned mesh bounds;
   it clears manual scale and does not discover joints or branches.
   Apply model position then **Edit Skeleton ›**. The **Active reference
   skeleton** label identifies the current fitted family; a bundled
   example-model chooser is a separate model-selection control and is not
   the active-reference selector. For an explicitly reviewed custom preview
   or accepted result, the label becomes **Active custom skeleton** and
   retains the reference family's name as provenance, not as the active rig
   identity.
4. In **Position Joints**, select a bone by its actual list entry or candidate
   viewport picking. Move joints to anatomical pivots (shoulder, elbow,
   wrist, hip, knee). Use **Mirror skeleton** only for symmetric geometry.
   **Move Bone Children** controls whether descendants follow the edit;
   turning it off protects independent child positions, where the qualified
   operation permits it. Apply local transform and use Undo/Redo to review.
   **Review existing joint positions from geometry…** proposes bounded
   interior joint positions along existing reference chains, not a new
   skeleton. Endpoints remain fixed; choose an eligible complete chain,
   preview it, then accept it as one undoable edit or cancel. The review
   refuses open or ambiguous mesh topology; manual reference-joint editing
   remains available. It cannot discover extra fins, whiskers, tentacles,
   or other branches. For a supplied, explicitly reviewed additional
   branch, use the separate workflow below instead. For an existing
   authored ordinary GLB/glTF skeleton, **Use authored skeleton as editable
   seed…** is a distinct source-copy and rebinding path; it does not infer a
   new topology.
5. Click **Bind with automatic Rust weights** (ordinary reference workflow). For optional weights, check Open optional
   weight inspection / editing first. Inspect influence values, choose a
   bone, Exact vertex index, Strength, Brush radius (px), mode and Mirror L/R.
   The native brush applies a stroke on release; undo/redo/reset operate on
   the actual weights. The exact numerical vertex stroke is available.
   The stock weight-painting inspection/test controls are distinct from
   custom branch review. Inspect actual capability and admitted rig before
   using them; the older candidate's heat/playback restrictions are not a
   qualification of custom-branch playback. Continue to bound export.
6. Use **Export textured rigged model**, save a new file, and inspect its
   actual skeleton and geometry in an independent editor. To adjust the
   joints return via **Back to Edit Skeleton (rebind weights)**; re-binding
   recalculates weights, so export a version first if preserving custom
   painting matters. Start over/unload deliberately clears the working model.

Evidence: physical private test 5962 imported an already-rigged model as a
new copy via actual URI drop, edited, bound 66 joints and saved. All 38,162
triangles and three original image blobs were retained; input hash unchanged.
That proves copy/bind/export mechanics, not anatomical accuracy. Ordinary
source tests: 6040, including native rigging. Source: rigging_view.rs,
rigging_edit.rs, rigging_drag.rs, rigging_weights.rs, import_scene.rs.

### Review supplied new branches (native development candidate)

This is the separate explicit topology-extension workflow introduced at
12ade399 and extended in source at 33f9d098. It is not the button for automatic
geometry-to-skeleton inference. In particular, if you have only an unrigged
mesh, a model name or an illustration and no reviewed source-point/chain
evidence, this control cannot discover the missing branches for you.

1. Import an ordinary geometry-only GLB/glTF into **Use Your Model**. The
   reviewed-branch route currently admits one actual mesh instance and one
   primitive, no authored skin, clips or morph targets, with bounded expanded
   geometry. Align it, choose the actual reference skeleton, fit its bounds
   and enter **Edit Skeleton**. Complete or cancel any existing joint review
   and do not bind stock weights first. Enable **Bones** in the viewport.
2. Click **Review supplied new branch…**. The read-only context gives the
   admitted source SHA-256, source instance/primitive and point count,
   expanded row count, original donor bone IDs/slots, review token and
   current geometry generation. Copy this exact local context to the
   trusted reviewer of the geometry. The source hash identifies the
   admitted immutable private import snapshot; it need not equal an
   unrelated input or a formerly reviewed version.
3. Produce an explicitly reviewed intent for the current aligned source:
   complete source control-point membership (not screen pixels or expanded
   renderer row numbers), confirmed equivalent source-point groups, an
   existing donor bone ID and its slot, uniquely named ordered new-chain
   world positions, and explicit mapping/projection and attachment-fade
   policy. Review attachment, local topology, and intended membership
   before submission. Do not invent these values or re-use old point IDs
   on a changed mesh. The context itself does not calculate this evidence.
4. Paste the supplied JSON with **expected_review_token** and **intent**
   (legacy single branch), or **expected_review_token** and **intents**
   (ordered batch of independently reviewed disjoint branches, 33f9d098
   source candidate). Supply one form, never both. **Preview supplied chain
   and weights** runs the native transaction against the same immutable
   reference draft. A candidate has its own identity, exact appended-bone
   count, and selected expanded-row count. Batch receipts also expose
   each reviewed branch's donor, source/expanded membership counts and
   digests, and exact new joint-slot interval. Overlap, ambiguous seam
   membership, stale inputs or invalid chain/projection evidence are
   explicit refusals; no partial candidate may be accepted.
5. Inspect the actual viewport and displayed candidate identity with Bones
   enabled, then click **Accept exact viewport candidate**. Accept is
   separate from preview; it commits the exact visible candidate, not an
   inferred or subsequently edited request. All admitted branches in one
   batch accept together. The underlying stock-reference family and
   original source remain separate and unchanged. Stock-skeleton changes
   are locked until the review is resolved.
6. Only the accepted candidate offers **Export reviewed branch GLB**.
   Choose a new destination and independently inspect the rig, inverse
   binds, normalized weights, affected regions and source attributes in
   another reader. This exports geometry and the reviewed weighted
   skeleton, not an automatically generated swimming or physics animation.
   **Undo accepted branch** returns the visible stock reference;
   **Redo reviewed branch** revalidates the exact retained proposal. The
   batch is one history unit. Undo first, then **Discard review / return to
   template** to release the review. If the private source changed or
   disappeared, the review reports a source lock/discard requirement:
   explicitly unload/discard and import again rather than relying on an
   invalid source or a stale review.

**Evidence boundary (30 December 2026 source checkpoint):** the 9496084f
native reviewed-branch animation round-trip (Blood 7823) qualified a manually supplied
single branch on a 42-joint custom palette (33 original + 9 appended).
The later 12ade399 source/host and actual private single-branch viewport
preview are distinct gates; do not treat them as independent live export
qualification. The 33f9d098 multi-branch implementation and test plan include
one manual three-branch fixture with a target 60-joint palette
(33 + 27). Its strict GTK and MCP passes are recorded in the partial
7858 receipt; actual test compilation was interrupted twice by the
resource-pressure guard. The subsequent private manual three-branch
physical swim/GLB export and baked-take native playback were qualified
separately at eec3975d (Blood 8011/8016); Mathias approved the manual
movement and the exact animated rig was saved separately (8038),
without overwriting original geometry. This is not a normal dynamic
physics editing or automatic weighting gate; PHY-08 records independent
material/strain and collision limitations.

Later source gates 8097/8117 verify read-only automatic geometry
inventory, a spherical-pivot candidate and multiple actual detached
root/geodesic review paths. Gate 8123 also passed explicit bounded
5→9→17-station candidate refinement on the actual source (front fins
qualified at five, two curved branches at nine, a fragmented root
correctly refused). The current normal selection/intent host is
still under construction. No automatic "accept all anatomy" button is
qualified here: support region, donor and fade/weight policy need
explicit review and the existing transactional preview/accept. Connected
mouth/eyelid/caudal ownership and finished whole-object anatomy remain
unproven; do not replace the separately saved owner-approved animation
with a generated candidate. See RIG-02, RIG-05 and DEV-01 for candidate,
transaction and tool boundaries.

## GUI-05 — Use Your Rigged Model: retarget animations

1. Choose the **Source skeleton** family first. It defines the library and
   source rig that drives the target. Click **Choose rigged model…** or drop
   the target into the viewport. If replacing a target or switching source
   families, use **Unload rigged model**. The browser/drop must share the
   same import semantics. A complex file may require explicit dependencies.
2. A loaded GLB can offer **Preview original take** and **Export original
   take…**. This is the preserved original skeleton/animation path, not a
   newly retargeted clip. Original animation export can preserve the entire
   source GLB exactly when the eligible route says so.
3. Click **Auto-Map** for initial matches. Red/unmapped bones mean no
   accepted correspondence, not necessarily a broken skeleton. Map functional
   roles: pelvis to pelvis-equivalent, shoulder to shoulder, bend joint to
   corresponding bend joint. Do not assign accessories to unrelated limbs.
4. Use filtering, drag source bone onto target bone, or select both and
   **Assign selected pair**. Remove individual mappings with the row's
   cross; Clear Mappings resets all. A name match can be wrong if axes or
   anatomy differ.
5. In candidate 22b5b30c, **Suggest chain mappings…** uses confirmed anchors
   to offer topology endpoint/interior arc suggestions. Review the dialog:
   Cancel leaves mappings intact; accept only plausible matches. A single
   claw or flipper need not imitate fingers. The dialog explicitly warns that
   geometry proposals are not guaranteed anatomy.
6. Press **Continue** to reach the animation library. Choose clips, play,
   pause, seek and inspect front/side views. Human-compatible rigs can offer
   Expand / Contract Arms. Back to mapping preserves assignments.
7. Select original/mirrored/both according to the actual library controls,
   choose export contents and bone naming, then save the selected animations.
   Re-open the result to inspect rest pose, material, duration and motion.

Later candidate 78bb2efd adds a mapping review count and detailed
tooltip for differing mapped parents and reused source roles. MCP
retarget_get_state exposes the same read-only diagnostics in mapping_review.
Source and strict compilation passed; physical acceptance in the new
preview is still pending. A warning does not invalidate a different
anatomical hierarchy; keep the pair if deliberately appropriate.

For unusual rigs, functional correspondence is not sufficient. Compare
surface deformation against the target's authored motion where possible;
look for extreme stretching, floor penetration and joint twist. If it is
bad, keep the target's original animation and revise mappings rather than
assuming the export is usable. Physics chains are not yet a GUI feature.

Actual ab0bdd11 physical test 5835 verified nine original takes, 1,107
independent local transform comparisons, another 123 at an actual seek,
and a precisely identical original GLB export. 5839 verified general
file drop, cancel, Continue/library controls and unload. Candidate 5970
verified actual mapping suggestion cancellation and acceptance. General
adaptive deformation is still failing a private regression (see RIG-05).
Source: retarget_view.rs, retarget.rs, source_animation.rs, gltf_ingress.rs.

## GUI-06 — Remix clips

Open **Remix**, select the source rig and the two upper/lower body clip
slots. Use library filtering and select or drag compatible animations to
the slots. The viewport shows the composed result, not a separate saved
clip. Play/pause, scrub and step the result. Check continuity at the transition
between the contributing body portions, and compare the actual duration.
Use Download options and **Download (1)** to save the resultant animation.
Imported library clips must satisfy the current rig identity and input
rules. To discard a trial, restore both original slot IDs together or use
the actual reset workflow. Do not change only one slot through MCP while
claiming a two-slot transaction.

The native core and private physical Remix workflow have previous
independent evaluation/export evidence. A valid composition is not proof
of seamless contact under every source combination. Source: remix_ui.rs,
remix_core.rs, m2m-remix.

## GUI-07 — New Animation and saved library

1. Choose the Loaded rig, Clip name and Duration (seconds). Select From
   scratch or From existing animation and choose the source clip when
   applicable. Click **Create new animation**.
2. In Bone editing choose a joint from the list/filter; inspect exact
   local transform values. Choose the applicable transform/property and
   interpolation. Clear bone selection when switching. The native numerical
   editor is available; complete original direct transform-gizmo
   interaction is not certified. Do not expect every legacy manipulation
   gesture to work in this preview.
3. Seek on the timeline. Add **+ Keyframe**, or use double-click on a
   populated timeline lane, edit the local value and apply the change.
   Select/drag key diamonds, use Left/Right for selecting keys, − Keyframe
   for deletion and Undo/Redo for history. The ruler scrubs the actual pose.
   Quaternion channels need normalized valid rotations; avoid treating
   four quaternion components as Euler angles.
4. **Preview draft** evaluates the current document without pretending that
   it is committed. Check timing, pose and transitions. Stop preview before
   destructive replacement.
5. **Save clip to library** commits the allowed revision; saved clips appear
   under Saved clips and Explore. Open a retained item for further edits;
   Delete is restricted to user/MCP clips, not bundled assets. Commit/undo
   has separate revision and persistence semantics.
6. **Export JSON** saves the edit document; **Import document** validates a
   compatible document. **Export full model GLB** saves the supported
   animation with its mesh; Cancel draft discards only the active draft,
   following the confirmation/ownership rules.

Agent editing is explicitly shared: Allow one MCP session to edit hands
off the draft, Take control of agent draft returns it. Do not accept changes
from a stale session. Previous physical timeline/Remix gate exercised 53
actions and 55 checks. Mixed interpolation preview and export differ:
not every combination can be represented exactly in a GLB sampler.
Source: author_view.rs, author.rs, author_library.rs, m2m-document.

## GUI-08 — Camera and actual viewport

Use left-drag orbit, the displayed pan gesture and wheel zoom; the lower
hint shows Rotate/Pan/Zoom. Axis indicator ±X/±Y/±Z aligns the view. Frame
fits the actual content; Perspective/Orthographic changes projection.
Grid toggles the floor, Bones toggles the skeleton overlay, Wire toggles mesh
wireframe. These are inspection settings, not edits to model geometry.
The same camera governs both mesh and overlay. When picking a bone, wait
for the changed frame to appear: the current view must match its accepted
render receipt. A stale frame must not authorize a new edit.

Check animations from multiple angles and with bones both on and off.
A colored skeleton overlay alone is not proof of correct deformation.
Camera movement should remain responsive; a displayed timing figure
measures the current renderer, not a universal FPS guarantee.
Source: viewport.rs, workshop.rs, m2m-observation-geometry.

## GUI-09 — Settings, About and MCP

Open the gear. Adjust light intensity, turntable speed and bone opacity
and the floor grid/solid background using the actual settings controls.
The toolbar and settings panel represent the same state. Turntable changes
should be stopped before conflicting camera operations. View changes
must not change stored animation revisions. About Mesh2Motion reports
product information; Contributors / Model licenses identifies attribution.

Under **Integrations / MCP** enable the host only if you intend local client
access. Copy the generated configuration, connect the client and inspect
application status. Turn off the host when finished; the local socket is
not an internet service. Save or hand over editing explicitly. See
[Volume 7](DEVELOPMENT.md#dev-01--mcp-client-and-tool-contract).

## GUI-10 — Troubleshooting table

| Symptom | First check | Safe response |
|---|---|---|
| File rejected | Format, size, selected companions and active workflow | Read precise error; choose proper tab or dependencies; don't force another engine |
| Blank/white texture | Source material/image/UV and actual file imports | Preserve source; select companion files, inspect same asset in an independent viewer |
| Red bones | Mapping state not weight validity | Review source roles and target topology; do not force extras |
| Twisted shoulder/collapsed wing | Skin deformation and animation vs target rest | Compare original pose, turn bones off/on, use another view; file a reproducible case |
| File save canceled | Status and current document revision | Keep editing or save again; no source overwrite |
| Cannot pick or drag | Model/edit step, current frame, active gesture/agent | Wait for matching frame, stop turntable, choose correct step or reclaim |
| Slow 8K texture | Interactive decode/mip vs source export | Wait for first frame; candidate scales only display texture, source stays intact |
| Missing cloth controls | Physics is research/candidate-only | See physics volume; no shipped simulation switch |

For a bug report record build revision, tab, actual model identity (share
only with permission), clip/time, camera and overlay flags, steps and expected
versus observed state. For export include actual file hash and independent
readback. Avoid deleting original or saved assets while investigating.
