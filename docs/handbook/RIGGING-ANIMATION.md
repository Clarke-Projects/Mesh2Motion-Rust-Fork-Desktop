# Volume 4 — Rigging, animation and adaptive anatomy

[Handbook](README.md) · [User guide](USER-GUIDE.md) · [Mathematics](MATHEMATICS.md)

Source baseline 22b5b30c; geometry-informed anatomy and private correction
checkpoint ab098024 (2026-12-30). Mathematical equations use the column-vector
convention in Volume 5; these are domain-level explanations and source
anchors, not claims that all proposed correction methods are activated.

## RIG-01 — Rig identity and functional skeletons

The nine library families describe different hierarchies. A Human wrist,
Bird wing endpoint, Fish tail and Spider leg each have different roles.
A skeleton is a forest of named/identified nodes with parent indices,
local rest TRS and ordered skin joint references. A rig identity/fingerprint
must include actual compatibility information, not merely the family
name. Multi-root support requires resolving the actual kept skeleton,
remapping skin indices and renormalizing remaining weights according to
the admitted policy; dropping roots must not silently lose bound geometry.
m2m-retarget-map/src/retarget_multiroot.rs is a source-qualified plan;
host scene traversal/bind/disposal and live acceptance are separate.

A semantic role can be optional (claw endpoint with no fingers) or
additional (scarf, antenna). Mirror membership is a reviewed relation,
not arbitrary name substitution. Reject cycles, nonexistent parents,
duplicate/conflicting mapping partners and ambiguous source identity.
Source: m2m-rig-catalog, m2m-document/src/rig_identity.rs,
m2m-retarget-map/src/hierarchy.rs and graph_mapping.rs.

## RIG-02 — Model fitting, editing and binding

Create starts from geometry in a canonical frame. The user aligns it,
chooses a template, scales/moves and places joints at functional pivots.
A fit changes geometry-to-rig alignment, not the underlying meaning of an
already authored source. Preserve world positions and local-space conversions
through hierarchy edits. With child movement enabled transform descendants
through their parent's change; independent movement requires solving new
local transforms to maintain their previous world target. Singular parent
transforms must fail rather than reset children.

A bind evaluates the rest pose, associates a skin and computes inverse
bind relations; positions at the reference pose must reproduce initial
geometry. Rebinding after skeleton edits changes weights and/or bind
relationships. Keep edit history, undo atomically, don't mutate the original
input. Changes in a drag must refer to the current accepted frame. The
new geometry-only copy explicitly removes existing skin/animation tracks
from the working copy; it does not convert an authored rig in place.

Source: m2m-skeleton-edit/src/lib.rs, math.rs, history_plan.rs; native
rigging.rs, rigging_edit.rs, rigging_drag.rs. Physical editing, mirrored
movement and child-independent movement have case-specific evidence; full
direct gizmo fidelity remains separate.

### Deliberate automatic fitting and reviewed geometry proposals

The Create workflow distinguishes three tasks that must not be conflated:
(1) fit an existing reference template to the aligned source bounds,
(2) infer or propose individual functional joint positions from geometry,
and (3) compute automatic skin weights after accepting the skeleton.
The original native reference fit used a uniform maximum-span scale,
centered horizontally and floor-aligned; it did not infer anatomy.
The new explicit Auto-fit command recomputes from the current transformed
working mesh rather than the pre-alignment source and clears a previous
manual scale override. It preserves geometry, materials, UVs and tangents.

The first geometry-driven centerline assistant discovers all maximal
nonforking template chains, fixes endpoints, and examines multiple
transverse signed line/surface intersections through each interior seed.
It uses closed-edge topology and bounded coincident-seam review, requires
one unambiguous inside chord, estimates a centerline correction, and rejects
excess movement or segment direction/length changes. Ambiguous, outside,
open or multi-interval geometry is refused, not collapsed to a fabricated
solution; this is not whole-object landmark or skeleton inference. Its
private preview authenticates the aligned geometry and exact rig snapshot,
and accepting a complete chain writes one undo transaction without binding
or touching the source file. The native GUI and the additive
rigging_geometry_review MCP tool use the same worker, state token,
generation and complete ordered path identity.

Exact source gates 7565/7586/7595 passed the geometry kernel, transformed
fixture and one-step history tests, strict GTK and MCP, and frozen prior
80 tool contracts. Actual isolated live gates 7622 (MCP) and 7633 (mouse
review operations after managed import/setup) qualified a 100-triangle
watertight fixture: 16 discovered chains, two interior spine candidates
moved by 22.739 and 23.172 mm, with 15 explicit refusals; cancel, accept,
undo and redo preserved the source, and the actual native viewport showed
the candidate. Physical alignment/import/auto-fit also passed a separate live fixture step.

A separate private regression encountered conservative refusals at competing surface intervals or missing/outside geometry. Full geometry-only anatomical inference and optional authored-skeleton seeding remain distinct; never interpret refusal as automatic completion.

### Explicit reviewed topology extension and atomic batch

The independently reviewed branch feature is a third skeleton decision:
it does not relax the existing-template centerline guard, and it does not
perform whole-object landmark inference. A user or trusted external review
producer supplies source instance/primitive ID, explicit source control-point
membership and seam-equivalence groups, a verified existing donor, and an
ordered absolute-world chain with an explicit projection/fade policy.
Source and geometry-generation evidence are checked against the exact
unbound draft before any native candidate is constructed.

The shared scene kernel stages append-only child transforms in the reviewed
donor frame; native coordinates and inverse binds are checked after
conversion to the actual Float32 rig. The ordinary family binder runs on
the unchanged reference topology once. In the 33f9d098 candidate, one
batch of disjoint independent intents then appends all new joint slots and
projects each branch's explicitly selected expanded rows from that same
original baseline, not from already modified weights. Point membership is
mapped through the actual primitive corner/position traversal. Duplicate
source/expanded rows, ambiguous coincident splits and coincident new
cross-branch joints refuse instead of silently assigning ownership. Each
branch retains the exact source-point-to-expanded-row mapping, donor and
append interval; native checks preserve existing rest transforms, original
palette slots, nonselected weights and geometry/material attributes.
Independent branches may use a shared original donor; branching off a new
branch in the same batch, arbitrary multi-instance/morph inputs or
inferred region ownership are outside this contract.

One private candidate, one review/proposal identity, one accepted history
unit: the native GUI and rigging_branch_review MCP tool present and act on
the same actual ready viewport revision. Preview and accept are distinct.
Undo hides the custom model, redo revalidates the exact retained proposal,
and export is gated on accepted state and intact source bytes. Never use
the stock-family identity for the custom palette. An independent GLB
reader must confirm all new joint slots, bind matrices, normalized weights,
actual source membership and preserved held-out geometry. An accepted
static skeleton alone does not establish animated deformation quality.

Private exact native review/export tests established append-only palette preservation and local authored motion for a manually reviewed branch batch. The private evidence and original assets are not distributed. This is not automatic discovery, general physical calibration, or normal batch-editing GUI qualification. Physical/effective DoF, constrained IK, contact and secondary dynamics require separately qualified regional weights and animation policy.


Source: m2m-scene/src/reviewed_branch.rs, m2m-skin-core/src/branch_weights.rs, native rigging_branch.rs, rigging_branch_review.rs, rigging_view.rs, m2m-document/src/rigging_branch_wire.rs. See GUI-04 and DEV-01.

## RIG-03 — Skin weight assignment and painting

For vertex v, the influences w_i determine how much the pose of joint i
moves it. Ordinary normalized skinning uses nonnegative weights summing
to one; the number of exported influences depends on format/domain. The
Rust weight pipeline includes bone classification, midpoint heuristics,
weight calculation and normalization, smoothing adjacency/grouping,
head/extremity correction and paint kernels. Geodesic/body-volume
weighting and twist-bone approaches were independently benchmarked, not
generally substituted for the current method.

A brush finds a subset of actual vertex indices, computes falloff/strength
and applies add/subtract/smooth to the chosen bone. Normalize retained
influences according to the policy and mirror only eligible counterpart
rows. One stroke corresponds to one undo transaction, with current
revision and previous values. Seam duplicates need consistent influence
handling where their underlying topology/ownership agrees; don't blindly
weld distinct authored attributes. Painting on a wrong/unaccepted frame
must fail. In the GTK candidate changes apply on release; exact vertex
editing is also available. Heat overlay and playback test remain explicitly
unavailable in this candidate.

Typical ordinary row: weights 0.6/0.4 on upper/lower arm; adding 0.1 to the
second before normalization produces 0.54545/0.45455 if proportional
renormalization is selected. Actual brush modes may redistribute under
their own rules; compare with the exact implementation, not this illustration.
Source: m2m-skin-core/src/{weight_calculator,weight_normalizer,
skinning_pipeline,paint_brush,paint_influence,paint_mirror,smoother_kernel}.rs.

## RIG-04 — Retargeting transforms and rest calibration

Retargeting maps a source animation to a target rig with distinct rest
transforms and proportions. A source bone's local rotation is meaningful
relative to its parent and authored rest rotation. Copying quaternion
components directly to a target with different basis can turn a local
elbow bend into a twist. Conceptually, calculate the source rotation
relative to its rest frame, transport this delta through a calibrated
basis change and compose it with the target rest. A common local convention
is D_s = q_s,rest^-1 q_s(t); if C maps source delta axes into target axes,
D_t = C D_s C^-1 and q_t(t) = q_t,rest D_t. Exact offset/root/chain
conventions live in the source implementation, including normalized
quaternion and axis remapping.

Root translation may scale differently from limb rotations. Changing all
translations to the source absolute lengths destroys target anatomy;
maintain target bind lengths unless a deliberate editable scale is
intended. Twist distribution, chain configuration, root motion and
contact are separate responsibilities. Validate physical role, rest
orientation and direction of bend, then inspect actual skin deformation.
Source: m2m-retarget-map/src/{retarget_retargeter,retarget_frame,
retarget_transform,retarget_humanchain,retarget_chaintwist,retarget_joint,
retarget_pose,retarget_axis_additive}.rs.

## RIG-05 — General adaptive anatomy and mapping

A mapping is a one-to-one partial relation between functional joints,
not a forced bijection of skeleton size. The candidate adaptive_chain.rs
requires parent-first finite positions and at most 4096 joints per graph.
Starting from trusted anchors, it walks the unique child path to a leaf
or branch to propose an endpoint where unambiguous. Given confirmed
start/end pairs, it calculates cumulative bind-space chain lengths
normalized to [0,1] and looks for mutually nearest interior fractions.
Degenerate/coincident paths, conflicting branch anchors and ambiguous
partners produce no proposal. The implemented arc-error limit is 0.18
with nearest margin 0.035. This error is a geometry discrepancy, not
a calibrated probability of correct anatomical role.

Example: Source shoulder→elbow→wrist distances 0.30 and 0.25 m give
elbow fraction 0.545. Target shoulder→bend→claw lengths 0.18 and 0.17 m
give 0.514. Difference 0.031 is a plausible *candidate* after anchoring
shoulder and endpoint; it does not prove which hinge axis or role to use.
A branching endpoint or extra helper can be left unmatched. Review the
proposal, accept atomically using current mapping revision, or cancel
without changing anything. Conflict validation retains existing pairs.

Private real regression: a 41-joint adapted humanoid/bird originally
auto-mapped 3 joints; a manually considered 24 functional pairs allowed
playback and export but the exported Walk had 1,381 edges above 2.5
length ratio versus 353 in the target's authored Walk. Original takes,
skin/geometry and three textures survived; deformation is **not solved**.
Actual 5970 dialog review passed cancellation/acceptance; it did not
validate anatomy. A later calibration probe learned ranges from eight
non-Walk takes and held out Walk: clipping improved stretch but suppressed
angular motion, so not an accepted solution.

Updated source checkpoint 78bb2efd08c215f871fe1c1aefd2fe90c82b0ab8:
the new generic review computes nearest **mapped** ancestors on both
parent-first graphs, skipping unassigned helpers, and reports differences,
reused source IDs, unmatched targets and unused sources without editing a
pair. Four differing ancestor relationships occurred in the adapted
private regression rig; such a difference can be intentional, not an
automatic error. Source tests 6121 and strict GTK Clippy 6124 passed;
physical updated GUI/MCP acceptance remains pending after a memory-guard
interruption. Independent probe 6112 using proper global registration and
one-/two-axis rest calibration still failed deformation (1,083+ stretched
edges); angular clamp lowered stretch in some trials but retained only
21–35% of source angular magnitude. Neither approach activated.

Candidate checkpoint 07b790cc separates three independent concepts:
accepted correspondence, motion scheduled by the selected retarget route,
and deformation quality. A green endpoint overlay now comes from the
actual target palette slots rather than display-name inference. It is
not proof that the legacy chain solver drives that joint. For example,
the Human custom-chain table may omit a mapped clavicle. Direct routes
report eligibility, not a guarantee of animated tracks. The reflected
frame kernel transports a relative rotation through explicitly observed
orthogonal anatomical axes; it does not infer a body-forward axis from
a name or a bilateral axis alone.

The target's authored takes provide an independent local-rotation
reference. Measure geodesic angular excursion from bind and peak angular
speed, preserve STEP holds/jumps separately from continuously interpolated
tracks, and distinguish missing evidence from actual observed stillness.
A stationary authored joint is not automatically a locked joint. The
motion envelope adapter applies explicit user-selected angle and/or speed
limits only to selected retargeted rotation tracks. It rebuilds and
validates both the preview sampler and exported private clip from the same
Float32 values, and leaves original clips and unselected tracks unchanged.
The policy is disabled by default and invalidated by a new mapping. This
is a bounded motion control, not a collision or anatomical validity proof.

Chain coverage is estimated in the selected mesh's actual bind geometry:
area-weighted skin membership and terminal-axis support can show that a
tip stops short of an appendage. A weight-only support observation is
unverified; disconnected accessories must not imply a semantic limb
extension. Explicit connected source surface evidence and spacing are
required for distal proposals. The separate chain-refinement planner
preserves stable original IDs/skin slots and existing animation
kinematics through constant bind-offset insertion/append and equivalent
donor skin matrices. Any live topology change still requires a private,
transactional graph/skin/clip rewrite, actual serialized validation and
undo; a proposal does not add joints by itself.

### Mesh geometry contributes motion semantics

A skeleton describes available transforms, but the mesh describes what
those transforms actually move. Two rigs with the same joint count can
have different useful freedoms if one has a rigid shell, one has a soft
shoulder, or one has an attached scarf. The surface, skin weights,
connectivity, bind pivots and actual original animation supply complementary
evidence. Neither the skeleton's names nor a mesh silhouette alone proves
which degree of freedom is physically intended or how much it may move.

The native chain-coverage adapter admits one exact skinned mesh instance
and an ordered parent-to-child path of stable joint IDs. The reviewer
explicitly selects which path joints provide support (an attaching torso
joint may be excluded). For each source position, accumulate one third
of the area of its incident selected triangles and multiply that area
by its authored weights on the selected support joints. This prevents a
densely tessellated but tiny patch or a rigid accessory from silently
becoming a large limb. The planner measures occupied support along the
actual bind-space path and considers gaps and distal extensions. See
MATH-06 for the weighting expression.

A weights-only observation is unverified. A confirmed region consists
of **canonical primitive/triangle IDs**, connected through actual shared
position-index edges. Coincident but separate render vertices or primitive
borders are not silently welded for connectivity. The native mouse
selection is accepted only from a matching rendered-frame identity;
stale selection, invalid face/path, or disconnected region must refuse.
A source bind-to-default-world transform is used for preview overlay
only if every source joint's world transform times inverse bind agrees
with the declared geometry transform. Otherwise geometry is still
reviewable in bind space, but the overlay must not guess a transform.

After an independently confirmed anatomical frame and reviewed source/
target chains, the adaptive bake has two explicit scopes:

- **Selected chains only:** drive the reviewed chain paths; other joints
  remain at their appropriate rest values. This is not whole-body motion.
- **Selected chain override:** preserve the existing mapped legacy motion
  outside reviewed chains; replace only explicitly driven chain tracks.

The selection is tied to actual mapping and rig identity. A mapping
change invalidates stale policy. Unmapped accessories may follow parents
naturally, but their independent behavior is not inferred automatically.
For additional chains (for example whiskers, scarf tails, antennae, or
mono-claw forelimbs), use the same parent-path and selected-surface
contracts; never handle a specific character name as a production rule.

Sources: `m2m-retarget-map/src/{adaptive_chain,chain_coverage,chain_refinement}.rs`,
`m2m-ui-gtk4/src/{chain_coverage_native,chain_coverage_ui,retarget_adaptive,retarget_motion}.rs`.
The chain review and the placement planner are not automatic topology
editing, and no proposed additional chain constitutes authorized joint
insertion. Full rig/skin/clip rewrite and rollback are separate gates.

### Verified detached geometry inventory and automatic candidate review

The read-only native scene review is now more than template centerline
fitting. It inventories exact source connectivity, measures detached
surface geometry, automatically proposes qualified interior paths or
spherical pivots, and emits explicit refusals. It does **not** determine
anatomical meaning, authorize a donor or skin assignment, mutate an
accepted rig, or automatically generate a finished character skeleton.

Source inventory retains exact positional classes and face/corner identity without welding. Closed detached surfaces and ambiguous/open components are reported separately; a spherical pivot hypothesis does not prove a joint axis, anatomical meaning, or a motion range. The independent detached candidate verifier checks complete source membership, consistent manifold links, surface nonintersection, interior centers, and whole straight segments. Valid externally supplied paths are distinct from automatic discovery or skin weights. Exact private source QA is retained separately, not packaged.

### Geometry-derived root/lamina and slender chain proposals

`auto_rig_lamina.rs` independently generates ordered review points
without bone names, templates or frozen supplier path coordinates.
For one exact detached region and explicitly supplied actual support
faces, measure opposing-surface thickness from inward face-normal rays
with a positive nearest triangle crossing and an opposing normal.
Open/boundary/missing crossing is unknown, never guessed thickness.
Calculate true closest-point triangle distance to the chosen support;
the normalized root proximity cut uses explicit scales of the region's
median thickness. Each root band must be one connected set, nonempty
and not the whole region. Run multi-source Dijkstra over exact
coordinate-class edge connectivity with world-metre edge lengths.
At explicit normalized geodesic levels compute source-area-weighted
centroids (one third of each source face area per incident point) and
RMS breadth; breadth is a geometric control-width observation, not an
anatomical or material parameter. Require root/tip stability across
scales; every scale's centers and **whole segments** must pass the
independent complete-source verifier before `qualified_paths()`
returns a review candidate. A measurement can succeed while its strict
verification refuses. Preserve that diagnostic distinction.

The triangle BVH conservatively intersects finite-ray AABB slabs and uses true nearest point/triangle branch-and-bound; it does not approximate using nearest vertices. Aggregate pair, node, source-face, and verifier-call work is bounded even on refusals. An explicit resolution plan can refine 5→9→17 normalized stations, preserving prior levels and root proximity policy. Only eligible geometric center/segment refusal (e.g. outside seed) may progress to the next level. Ambiguous root, topology/seam, absent support, malformed policy and resource exhaustion are terminal. Stop at the first resolution with independently qualified paths at all approved scales. Open or connected regions need a separate segmentation/attachment review and any broad membrane needs separate multi-ray qualification. Privately validated exact paths do not imply anatomical counts or GUI performance.

### Review authority, weighting and next anatomy work

Geometry-proven candidates are offered separately from their future
use. Native scene inventory, provisional paths and spherical pivots
can be reviewed; the current integrated UI/host for automated candidate
selection and exact intent creation is under construction (source
checkpoint 969175c61800929d41c5b5f8837abaf433df917b). Do not advertise
a normal working Auto Rig command for complete arbitrary models yet.
A real workflow must retain source/revision, show exact membership and
refused alternatives, ask the reviewer to approve explicit proximity
support, then donor, ordered path, projection and attachment fade.
Any confirmed new region must enter the existing transactional
reviewed-branch intent with source row/seam mapping; no mutation from
a candidate result alone.

`m2m-skin-core/src/attachment_donor.rs` measures actual closest support
triangle and barycentric interpolated stock palette weights, with
minimum dominance/margin, bounded gap and conflict abstention. This
is a prospective donor suggestion, not an attachment hinge, semantic
joint, or weighting policy.

Donor uncertainty or competing evidence requires abstention, not automatic attachment. Review explicit fade and regional weights, preserving held-out geometry and primary transforms. Sphere candidate joint-axis/face weights, independent eye/eyelid/jaw segmentation, connected fin ownership, multi-ray membrane control and automatic binding remain unqualified. Public source: m2m-scene/src/{component_inventory,spherical_rotor_review,auto_rig_centerline,auto_rig_candidate,auto_rig_lamina,triangle_bvh,auto_rig_review}.rs.

Keep automatic review, user-confirmed rig/weight transaction, and motion/physical verification separate.

### Verification and deformation boundaries

Private adapted-rig tests exercised bilateral anchors, local rotation limits, and unchanged nonselected transforms; exact source and results are held separately. A locomotion bake does not establish full upper-body deformation. Preserve approved lower-body channels and foot contact while addressing independent upper-limb penetration, collar seam weights and pinned free-tail dynamics. Use surface collision constraints as well as angular limits. For integrated accessory shells, use reviewed quasi-rigid rest-distance and separate compliant strap constraints, with held-out neighbors; never force prop extraction or blanket torso weights. Coincident seams still need multi-pose influence reconciliation. A separately weighted mouth requires a reviewed hinge axis, signed range, region support/leakage and measured gap landmarks. Do not invent a mouth-opening trajectory from a clip that lacks that motion. Unsupported key layouts and disturbed held-out geometry must refuse.

These contact, quasi-rigid and articulation candidates are source work, not validated visual corrections or public export features.

Do not treat source compilation, installed-package status, a green
mapping overlay, or a successful animation bake as final anatomy,
interaction or surface-quality qualification.

General future direction: derive functional limb/branch signatures from
topology, bind orientation, geometry support and validated user anchors;
calibrate source/target axes and motion envelope; explicitly label
unmapped, ignored and secondary roles; store reusable maps with rig
fingerprints and review ambiguous matches. Validate mutated mono-claw
characters, flippers, aliens, extra arms, multiple roots and ordinary
humanoids without production asset name special-cases. Preserve motion
intent and test holdout clips. Secondary movement (whiskers/tails/cloth)
is a different optional system; see Volume 6.

## RIG-06 — Contact preservation and inverse kinematics

The Bow greeting requires the fist to meet the opposing palm. Bone names
and source angles may be correct yet proportions differ. contact_constraint.rs
constructs palm frames from landmarks, normalizes a landmark in the palm
frame, transports it to a target palm and solves feasible arm rotations.
The constrained target respects lengths and limits, uses a bend direction
and can refuse infeasible/degenerate geometry. Bow contact profiles are
specific qualified motion correction data, not a general IK promise.

For two links lengths a,b and desired distance d from shoulder, reachable
d lies in [|a−b|, a+b]. With feasible target direction u and pole direction
v perpendicular to u, the elbow position is shoulder + x u + h v,
x=(a²−b²+d²)/(2d), h=sqrt(a²−x²). This yields two possible bend sides;
choose stable anatomical bend, not an arbitrary crossed branch.
A solved wrist target does not necessarily mean palm surface contact:
use actual palm landmarks, skin surface and normal opposition.

The OneClickRetarget benchmark reduced Jay wrist gap with IK but increased
mesh compression and altered duration; use as a comparison, not a
dependency or automatic replacement. General foot locking, poles, contact
transition blending and arbitrary limbs need independent live validation.
Source: m2m-retarget-map/src/contact_constraint.rs, bow_contact_profiles.rs.

## RIG-07 — Animation documents and evaluation

An animation has a duration in seconds and channels targeting a joint
and local TRS property (or supported morph weights). A key consists of
time, value and interpolation semantics. Pose evaluation begins at the
valid rest/default pose; at time t each relevant channel is evaluated
and hierarchical FK yields current joint transforms. Interpolated
translation/scale usually use linear interpolation; quaternions use
normalized slerp or qualified semantics. STEP returns the left value up
to the next key. Don't infer clip duration from nonzero changes; a
constant hold can still last a positive interval.

A frame number is a UI sample; seek by seconds to evaluate the actual
source clock, especially for 29.97/59.94 FPS. Preview may support a
mixed interpolation document that output formats cannot encode in a
single sampler; reject loss rather than quietly smoothing. Signed morph
weights are not inherently normalized like skin influence rows.
Source: m2m-document/src/{evaluation,keyframe_editor,frame_schedule,
animation_validation}.rs; source_animation.rs. Original nine native
takes were compared independently in receipt 5835.

## RIG-08 — Deformation quality and decisive metrics

LBS blends different rotation matrices. Two equal opposite twists can
collapse a cross-section to zero, the candy-wrapper artifact. DQ can
preserve rigid rotation volume in such cases but can worsen other
poses/skins and is not suitable for arbitrary scales/additive links.
Explicit source mode and qualified selective corrections are required.
Surface normals require correct handling, not merely joint positions.
Candidate corrective_morph.rs solves a pre-skin displacement given a
proven desired posed displacement in four-influence LBS; it refuses
singular/large solutions rather than invents a correction.

For each edge e, compare r_e=||p_i(t)−p_j(t)||/||p_i(0)−p_j(0)||,
excluding degenerate source edges deliberately. Low ratios show
compression, high ratios stretching. Also compare triangle area ratio,
normal orientation, seam separation, floor penetration, intersection
counts, contact gaps, bone motion and verified clip timing. Record
distributions and worst regions over held-out frames, not just average.
Measure against authored target/original baseline as well as intended
motion, so that suppressing all movement cannot pass as a fix.
Source: m2m-scene/src/skin_deformation.rs, m2m-skin-core/src/corrective_morph.rs,
renderer nonordinary_skin_gpu.rs and nonordinary_dq_gpu.rs.
Previous global DQS and automatic weight optimization failed some
holdouts; only measured local improvements are acceptable.


### Topology, skin continuity and real holes

A visible hole in an animated mesh is not necessarily a missing triangle.
A source can be geometrically closed while its indexed render vertices
are split along UV/normal/material seams. If coincident split vertices
have different skin influence rows, they separate when the bones move.
First compare original authored and retargeted pose deformation with
identical geometry, independently of the renderer.

The Rust topology review adapts read-only FAR Mesh Quad boundary edges,
loops and classification concepts (Clarke-Projects, MIT; pinned
`bb52e3e17daf882067c49f18dcf29da0c8c0e7d8`). A spatial neighborhood
search confirms actual Euclidean distance within 1 µm and requires
all-pairs agreement inside a group; an ambiguous transitive-only group
is left unresolved. It diagnoses genuine boundaries, nonmanifold edges,
degenerate faces, winding disagreement, and ambiguous boundary branches.
Closed edge-manifold evidence is not proof of no self-intersections or
of an author's intent to close an opening. An open mouth or garment may
be correct. This is a read-only diagnostic, not FAR's raw geometry merge.
A raw weld that rebuilds geometry without corner attributes cannot be
used on a rigged, textured, animated source: UV splits, normals, material
assignments, skin and original takes must remain authoritative.

Private paired-seam diagnostics confirmed that a closed geometric edge manifold can have inconsistent indexed skin rows. The original source remains unchanged: do not remove intentional split render vertices or indiscriminately equalize all coincident rows.

### Explicit private seam proposals and comparative qualification

Two separate proposal modes exist in the native source:

1. Select the exact reviewed mismatch group and an explicit existing
   source authority row. Only selected group rows are copied, using the
   exact original storage. The rest of the mesh remains unchanged.
2. Select reviewed seam groups and an explicit local editable
   neighborhood. The normalized-linear solver shares one simplex row
   between the coincident group vertices, preserves outside anchors, and
   optimizes actual multi-pose displacement and incident edge strain.
   No new unrelated bone support; at most four nonnegative normalized
   lanes are admitted. Unsupported lane unions, ambiguous topology,
   nonordinary skinning, or failed held-out quality checks must refuse.

The solver samples real native source/target skin matrices; the original
nine authored takes and explicitly selected retarget bakes are independent
motion evidence. A proposed row that closes a seam but worsens edge strain is not a repair.

A private evaluated region demonstrated that neighboring seams or gaps are not necessarily repaired through one weight adjustment. Review pair-specific metrics and preserve all unrelated source rows.

For eligible proposals only, the native adapter appends private
JOINTS/WEIGHTS accessors, keeps the original binary prefix and every
unselected raw row, preserves source storage (including normalized
integer lanes), reopens the private GLB and compares exact serialized
rows. The original source, material/UV/corner data, rig graph, bind
matrices and original clips stay unchanged. Actual pose metrics are
then compared again *after* serialization using the same authentic rig
and matching original/retarget clip samples. A failed gate returns a
refusal; eligibility permits separate owner review, not automatic apply.
The source workflow, shared by the GTK seam dialog and MCP `evaluate`
mode, is private and bounded. The MCP submission now returns a pending
job ID; poll or cancel with the originating session, exact original state
token and job ID. No request waits past the existing 30-second deadline.
Cancellation is not completion: the original owner must be restored
before a terminal status. Candidates are discarded after evaluation or
cancellation. Terminal results are advisory, not Apply or export.
Private comparative review exposed remaining deformation quality failures; exact private measurements and source data are retained separately. Do not advertise automatic repair or the ability to infer an authority region.


### Pose refinement is separate from changing skin weights

A different private source path selects actual surface edges, stable
joint rotation axes and frame/take identities. It derives authored strain
intervals from the requested original takes, then proposes a damped local
rotation correction. Explicit fit edges contribute to the linearized
objective; held-out edges are excluded from that fit and independently
guard nonlinear trial acceptance. Existing motion limits and untouched
tracks remain constraints. Candidate output is quantized to the actual
Float32 sampler; canonical surface deformation and the independently
computed native skin palette must agree. Degenerate edges, stale source,
unsupported deformation, resource limits or worsened measurements refuse.
The private clip adapter combines explicit selected frames and validates
source keys, actual sampled interpolated poses and hard/held-out ranges;
it does not certify the entire continuous timeline or collision safety.
See MATH-04, MATH-05 and MATH-07. There is no automatic production pose
repair or global optimization claim at this checkpoint.

Movement-angle bounds are not surface repair. A lower maximum paired gap may coexist with worsened edge stretch or neighboring seam separation. Compare independent held-out poses; a cap is not a solved deformation.

Sources: `m2m-scene/src/{mesh_topology_review,skin_seam_review,skin_seam_metrics}.rs`,
`m2m-skin-core/src/seam_reconcile.rs`,
`m2m-retarget-map/src/{adaptive_strain,pose_refinement}.rs`,
`m2m-ui-gtk4/src/{retarget_seam_review,retarget_seam_metrics,retarget_pose_refinement,seam_review_ui}.rs`
and the `retarget_seam_review/reconciled.rs` adapter. Public implementation references identify source kernels and adapters, not bundled private QA assets.

## RIG-09 — Composition and blending

Remix selects upper/lower contributing clips on a common rig, evaluates
compatible channels through the composition rules and publishes the
computed clip. Required invariants: same compatible skeleton identity;
valid source channel and times; coherent output duration; actual play/seek
and same output when exported. Mirroring requires the actual rig pairing
and consistent frame reflection, not a name prefix alone. Additive motion
requires a defined reference pose, otherwise composing two transforms
doubles the wrong offsets. Quaternion blend is not component-wise Euler
addition.

Source: m2m-remix/src/{lib,boundary,source_manifest,source_digest}.rs,
m2m-retarget-map/src/retarget_axis_additive.rs, native remix_core.rs.
Prior native Remix QA independently compared three compositions across
14,949 sample times and 59,499 animated values; rejection preserved the
previous animation and byte-identical re-export. That is a reproducible
reference, not blanket compatibility for arbitrary future input sources.
