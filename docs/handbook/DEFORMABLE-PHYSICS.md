# Volume 6 — Secondary motion, cloth and soft-body physics

[Handbook](README.md) · [Rigging](RIGGING-ANIMATION.md) · [Mathematics](MATHEMATICS.md)

**Development reference, updated 30 Dec 2026.** The optional
m2m-deform-physics crate has a qualified isolated native FP32 timestep:
typed cloth/tet reference trajectories, and private strict straight-rod
and intrinsic-curved-rest rod workflows. It is **not a normal GUI/runtime
feature**. The latest rod source checkpoint is
595204d8a8972fae85231f1308d6506f894a7b5d (Blood 7939, 7947). Earlier
cloth/tet source and report checkpoints a576ccd5ba7a97bdaa0f13fc42614b671d181685
and 445eb11a0a5f68b4da40ed79fa50948a10af5a33 retain their specific
evidence scope. The next checkpoint eec3975d67735f0c5c0fd346e41f3741d206a0f8
adds an actual private reviewed three-branch primary-animation FK,
rod simulation and skeletal GLB pose export (Blood 8011), then imports
and plays that baked clip in a frozen native owner preview (8016).
This is not automatic anatomy discovery, a normal physics editing route,
continuous scene collision, material calibration or GUI simulation performance.

## PHY-01 — Secondary skeletal chains: general design

Some bones should follow a driver and react to motion instead of being
matched to a source bone. Examples: flexible whisker chains attached to the head,
antennae, tails, cloth-attached chains, scarves and flexible tentacles.
A mutated claw can still be an ordinary mapped functional endpoint; its
extra appendage may be secondary. Do not use the target model's name to
select physics or force unrelated source fingers onto an appendage.

Proposed chain contract: ordered joint IDs and rest lengths, confirmed
driver/attachment, local rest direction, per-joint axis/limits, stiffness,
damping, mass or effective response, gravity/velocity/acceleration
coupling, optional collisions, blend strength, and manual keyed overrides.
If not enabled, preserve the original authored motion. No mapping is
automatically interpreted as an instruction to simulate a chain.

For a simple one-DoF damped angular response (example, not live code)
I θ̈ + c θ̇ + k(θ−θ_rest)=τ_driver(t).
I>0, k≥0, c≥0. Natural angular frequency sqrt(k/I) when k>0,
critical damping c=2sqrt(kI), damping ratio c/(2sqrt(kI)).
A swimming head accelerates, generating an inertial response in a
whisker rather than teleporting it to a new mapped orientation.
Drive this with the actual animated parent trajectory, limit bends,
and integrate on a fixed timeline. For a vector chain, impose segment
lengths and local joint limits after each feasible step; rotational
frames and collision contacts must remain consistent.

Blood ADAPTIVE-SECONDARY-CHAINS depends on the Retarget complex. The
private standalone rod particle timestep now passes explicit stationary
rest, moving prescribed anchor, independent held-chain and deterministic
replay checks (PHY-03/07). One actual accepted primary swim clip now
drives three reviewed branches with native FK pin targets at every
physical substep, and accepted positional states are reconstructed and
baked to skeletal local poses (PHY-08, Blood 8011). This distinct
explicitly reviewed bridge derives first particle targets from the actual
driver FK and attachment offset, preserves original primary tracks, and
refuses ambiguous local-frame reconstruction. A point pin fixes position,
not tangent or twist. Test
stop/settle, fast direction changes, multiple chain lengths, manual
override, joint-limit refusal and actual bake/export readback separately.
No physics should alter direct rig mapping or original input bytes.

## PHY-02 — Native physics architecture and proved execution

The optional tinyNeDO-derived path pins upstream
4add69b0a58375a8cace0a77036ca5d99e071dfa. Six actual WGSL modules and
the FP32 weights (53,536 bytes, SHA-256
72b518e2f42c788a4bb2090f354611052b607dc972e4bbea0f942b801737a9b1)
are vendored with Apache-2.0 LICENSE/NOTICE and modified-source
attribution. Existing renderer uses wgpu22.1/Naga22.1; all 41 original
core compute pipeline entry points compiled on the actual Intel Arc B580
Vulkan device with the ordinary FP32 feature baseline. This is native
host code with original shaders, not a JS runtime component.

```mermaid
flowchart TD
 A[Animation pose at t] --> B[Driver transforms / pin and collider trajectories]
 B --> C[Prepare prediction and predicted velocity]
 C --> D[Broadphase candidate VT and EE pairs]
 D --> E[DAT truncate prediction]
 E --> F[Inertia, external, elastic and contact gradients]
 F --> G[Neural V-cycle optimizer step]
 G --> H[DAT accept / scale update]
 H -->|more iterations| F
 H -->|finish| I[Accepted positions / velocities]
 I --> J[Render / cache / qualified bake]
```

The native coupled reference runner now executes this full timestep with
the actual pinned WGSL. The preparation, pair discovery, fixed-point
contact/elastic/tet gradients, V-cycle, DAT acceptance and velocity commit
share persistent GPU buffers and GPU-to-GPU copies. The original reference
and ordinary encoded cloth/tet frame path do not need CPU readback inside
the encoded frame. The private strict rod path deliberately inserts
per-iteration GPU readback barriers before forward, before DAT acceptance
and after acceptance to refuse invalid state and certify exact equilibrium.
It has not been performance-qualified. The standalone runtime accepts
typed geometry; the app must explicitly attach its renderer, driver pose
and actual user-selected material. No automatic fallback or hidden physics
activation. Source: prepare.rs, broadphase.rs, gradient.rs, forward.rs,
dat.rs, coupled.rs and simulation.rs.

A generic implicit variational time step for dynamic vertices (reference,
not claiming the neural solver minimizes this exact scalar in every
implementation) predicts y=x_n+Δt v_n+Δt² g and seeks x minimizing
inertial energy (1/(2Δt²))(x−y)^T M (x−y) + E_elastic(x) + E_contact(x).
M is mass matrix, time is seconds and positions meters; fixed pins
follow actual prescribed transforms. After accepted x, v_(n+1)=
(x_(n+1)−x_n)/Δt with the specified damping/velocity policy. Different
integrator or constraint details must come from the pinned source.
Use fixed substep times independent of GUI draw FPS. Simulation clock
reset and seek must be deterministic and not mutate source clips.

## PHY-03 — Elastic rods, pinned endpoints and flexible appendages

A rod can represent slender geometry or a backbone. Its rest graph has
positions, segments and material properties; constraints/energies measure
stretch, bending and (where supported) twist. A basic analytical stretch
reference for length l, rest l0: E=(k/2)(l−l0)^2, with gradient
∂E/∂p_i=k(l−l0)(p_i−p_j)/l for l>0 and equal opposite force on p_j.
This is a sanity check, not the entire Cosserat implementation. Bending
compares tangent/relative frames and limits curvature; material response
must use source-specific coefficients/units. Handle degenerate segments
and invalid/negative properties with explicit refusal. Pinned points
are prescribed, not unconstrained dynamic points.

### Original rod law and shared particle timestep

The native `rod.rs` hosts the pinned elastic gradient in persistent GPU
buffers. It validates graph, material and device limits; `encode_clear`
resets and `encode_add` accumulates into the gradient, with diagnostic
fixed-point decoding. Historical hardware receipt 5995 tests analytic
force balance, additivity/reset and invalid input (scratch analytic
comparison max error 3.81e-7). This older evidence covered only gradients.

The pinned bending energy for consecutive edges has zero natural
curvature, E = k_b/2 ||(x2−x1)/l1 − (x1−x0)/l0||², where l0/l1 are
rest lengths. It does not describe an initially curved stress-free
whisker. An explicitly reviewed initially stressed chain may use it;
the normal straight-rest rod constructor otherwise requires straight
geometry where bend stiffness is nonzero. The existing pinned axial
stretch and cross-flow drag expressions remain source-authoritative.

The typed graph (`mesh_build.rs::build_rods`) takes finite world-space
meter positions, explicit positive masses, pinned flags, stable caller
chain IDs, disjoint ordered particle rows, per-segment axial stiffness
and per-triple original bend stiffness, layer and cluster size. Each
particle belongs to exactly one chain. No names, attachments, adjacency
between chains or inferred material. `rod.rs::RodScatter` adds actual
stretch/bend/drag from the owner candidate/velocity to the shared signed
32.32 accumulator after vertex clear, before single resolve; no detached
position copy or hidden second clear. A per-row flag represents invalid
or unrepresentable scatter and resolves to NaN for strict refusal.

### Optional objective intrinsic turn-angle material

For an ordered triplet set a=x1−x0, b=x2−x1, u=a/||a||, v=b/||b||.
Its turn angle θ=atan2(||u×v||,u·v); θ0 is the actual reviewed rest turn.
The independent isotropic intrinsic energy is

E = (B/(2L*)) (θ−θ0)², with L*=(l0,rest+l1,rest)/2.

B is explicitly supplied flexural rigidity [N·m²], L* is a fixed dual
rest length [m], B/L* has units joule, and energy is joule. It depends
on the angle magnitude, so proper rigid motion preserves the energy;
it is not a world-space curvature-vector subtraction. With
n=(u×v)/||u×v|| and k=B/L*, the edge derivatives are
g_a=−k(θ−θ0)(n×u)/||a||, g_b=k(θ−θ0)(n×v)/||b||.
Node gradients in Newtons are −g_a, g_a−g_b, g_b (forces are their
negatives). At unchanged reviewed rest both energy and gradient are zero.
The angle-only energy does not fix a material director, signed bend plane,
torsion or roll; an equal turn in a different plane can have zero energy.
A straight-rest parallel limit uses θ/sinθ→1, while a nonstraight rest or
folded turn with ambiguous binormal is refused below the explicit
minimum turn sine. Minimum segment length, finite points, and positive
rigidity are validated; no silent zero stiffness or fabricated direction.

`intrinsic_rod_bend.rs` is the independent f64 analytical reference.
`shaders/intrinsic_rod_bend.wgsl` and `intrinsic_rod_scatter.rs`
implement an alternate GPU bend scatter into the same signed 32.32 ABI.
Per-contribution magnitude must be <2²⁴; at most 127 incident admitted
terms per particle in the rod-only profile bound partial signed sums.
An invalid/singular/overflowing bend flags all three rows before any
contribution from that bend; no partial gradient accepted. With identical
FP32 rest bits the same device angle expression gives zero bend load;
`intrinsic_rod_rest_length.wgsl` evaluates immutable axial rest lengths
using the pinned device length expression, avoiding CPU-to-GPU roundoff
load at curved rest. The pinned shader receives *no* bends in this
alternate mode, only its existing stretch/relative-flow drag. No vendor
shader or material fitted to the centerlines.

### Private strict runtime ABI and equilibrium guard

`simulation.rs::NativeRodSimulation::from_rods` retains the pinned
original mode; `from_intrinsic_rods` requires
`RodInitialShape::IntrinsicReviewedRest`, zero legacy bend coefficients
(different units), and `IntrinsicRodMaterial` with ordered positive
rigidities and numerical domain. A material supplied to the intrinsic
constructor is retained across reset. Both use the same qualified
PreparedDynamics, ReferenceGradient, NedoForward and Planar-DAT step.
The constructor refuses EE strand contact; the intrinsic gradient owner
also refuses simultaneous cloth/tet elasticity or EE accumulation.

At each fixed physical substep the caller supplies `ReviewedSubstep`:
a full particle-indexed `pin_targets` array [world x,y,z,1] on pinned rows,
w=0 on free rows, and explicit fixed-count capsules. Position-buffer readback
is [world x,y,z,mass]; candidate/velocity/gradient w carry the pin flag,
not mass. Config gravity, damping, relative flow and drag are explicit;
the graph flow must match Config. A failed post-preflight substep poisons
the private simulation; no accepted positions access until deterministic
reset re-creates the same immutable graph/material. Frame time and
physical substep count are explicit; replay uses the same complete target
stream, not interpolated GUI wall time.

An actual zero-load defect (Blood 7878/7890) showed nonzero learned
optimizer proposals despite an exact zero resolved gradient: iteration
one free-particle proposals around 4.4 µm in y induced physical forces and
ultimately 12.6–18.2 µm drift instead of the original 10 µm criterion.

The correction retains the actual vendor forward on active rods, without
changing weights. For each strictly independent reviewed chain, every
particle must have exactly zero resolved gradient and velocity, exact
current/candidate/inertia coordinate equality, and a certified no-contact
profile (sphere disabled, no capsules, outside floor contact range, EE
disabled). Only then zero that chain's proposed xyz displacement before
DAT accept, while preserving the original active-row proposal bits and
free mask. No epsilon/near-zero cutoff, and no global-only early exit
which would let another active chain disturb the held chain through the
neural pooling hierarchy. The strict rod path validates actual resolved
gradient/state/flags before sending forward, actual proposal and scales
before DAT acceptance, and accepted candidate before the next iteration.
DAT must not displace a certified stationary chain; failure is refused.
This is a private qualification path with synchronization/readback
cost, not a claim of real-time performance.

Actual Arc B580 Vulkan proof, W595204d8 receipt 7939: two ignored native
tests passed. The ordinary straight-rest test retained bit-exact initial
rest and independent held chain, actual moved-pin free displacement
0.0427892201 m, bit-identical reset replay, and pre-forward overflow
poison/refusal. The optional intrinsic-curved-rest test used all 27
independently reviewed held-out centerline rows from three actual
nine-point components, 21 bends, zero rest/held chain drift, moved one
explicit anchor with active free displacement 0.0659851548 m, and
bit-identical reset/replay. Separate intrinsic derivative hardware
receipt 7913 validated independent scalar-energy finite differences,
rigid covariance, singular/overflow/nonfinite refusal and all 21 held-out
triplets. These displacements demonstrate actual dynamic response,
not agreement with a measured biological trajectory. The explicit test
fixture mass 1 kg, axial stiffness 100 N/m, B=1 N·m² and zero gravity/flow
are numerical controls only, not whisker tissue or water calibration.

The private native rod timestep is qualified at this scope. Continuous
strand-strand/body/surface collision, full aquatic physics (pressure,
buoyancy, fluid dynamics), measured stiffness/damping, axial/director
twist, automatic whisker rigging, generalized swim FK/bake and GUI/MCP
simulation authoring, and performance remain separate gates. The private
three-reviewed-branch swim FK/GLB export witness for one source is now
qualified separately in PHY-08; no universal rig or physical validity
claim.

## PHY-04 — Cloth: membrane and bending

Cloth is a surface with mass and a deformable triangle mesh. Stretch and
shear are in-plane strain, bending is change of neighboring triangle
dihedral angles. Treat borders, seams and pins explicitly. For triangle
rest basis D_m (2×2 tangent-plane edges) and current D_s (3×2), F=D_s D_m^-1,
C=FᵀF. The strain (C−I)/2 vanishes for an isometric deformation.
A typical membrane energy penalizes stretch/shear with material
parameters × rest area. A hinge reference energy k_b/2(θ−θ0)^2 with
appropriate rest geometric factor penalizes angle changes. These are
mathematical descriptions, not replacements for the pinned WGSL's exact
constitutive law. Degenerate rest triangles must be rejected or handled
by a qualified preprocessing policy; missing normal/adjacency data cannot
be guessed. Pins/colliders move according to skeletal pose.

The pinned source cloth gradient participates in reference gradient tests
for inertia, gravity, analytic colliders, membrane and hinge; reference
pack host gradient.rs checks arrays, dimensions, topology, numeric input
and device allocations before running. A hanging cloth should settle
under gravity; moving pin should drive motion rather than stretch
infinitely; stiff and soft presets require bounded positive parameters.
A two-layer cloth scene requires self/contact, not only elasticity.
Full dynamic self-contact hasn't been qualified; do not describe
this as a shipped cloth simulator.

## PHY-05 — Soft bodies and tetrahedral deformation

A soft body with volume is different from a skinned or triangulated
surface. Tetrahedral rest matrix D_m has three rest edges; current D_s
gives deformation gradient F=D_s D_m^-1 and volume ratio J=det F.
Positive J avoids inversion; a singular rest tetrahedron cannot
define F. An illustrative compressible Neo-Hookean density for J>0 is
μ/2(tr(FᵀF)−3)−μ ln J+λ/2(ln J)^2, with Lamé parameters μ,λ
from the chosen material. Multiply by rest volume for total energy;
gradient is derived with the actual constitutive form and boundary
conditions. The actual pinned WGSL may use a different stable
Neo-Hookean variant, so consult its source rather than substituting
this expression. Extreme stiffness, inversion and scale require
measured stability. Surface and volume need a declared coupling map
to render motion, not independent unconstrained deformations.

The exact pinned tet kernel now accepts typed, explicitly provided
tetrahedral geometry through mesh_build.rs and simulation.rs. The builder
corrects negative cell orientation, builds boundary faces and contact
edges, masses, rest Dm inverses, material parameters, CSR and hierarchy.
It refuses degenerate, duplicate, nonmanifold and disconnected inputs.
The typed jelly reference achieved bit-identical reset/replay. This is
not automatic tetrahedralization of arbitrary surface meshes; ABD and
general surface/volume coupling, mesh-to-tet UI and live soft-body GUI
remain separate. Verify rest energy/gradient, rigid transforms, valid analytic
stretch, finite differences, volume preservation vs material, and
trajectory under load with independent reference.

## PHY-06 — Collision broadphase, contact and planar DAT

Analytic contact examples include floor, sphere and capsule. Signed
distance for plane with unit normal n is n·x−h; sphere centered c with
radius R: ||x−c||−R; a capsule uses distance from x to the closest point
on its axis segment minus R. Positive values are outside. Contact may
supply penalties or barrier gradients according to the actual solver.
Sign, units and moving collider sampling matter.

For deformable mesh self-contact, narrowphase needs vertex–triangle (VT)
and edge–edge (EE) candidate pairs. Broadphase hash/grid groups possible
neighbors, excludes topologically adjacent primitives according to the
source policy and prepares packed pair and adjacency buffers using counts,
exclusive prefix sums and bounds checks. A pair is a *candidate*;
actual tests must reject false overlaps and enforce contact distance.
Overflow must follow the deterministic rebuild/limit policy, not write
past a buffer or silently pretend all pairs were found.

Planar-DAT in the upstream solver bounds motion to prevent new crossings of
initially separated surfaces. Prediction, pair detection, truncation,
pair gradients and accepted step are ordered parts of complete contact
integration. It is not an algorithm for repairing every pre-existing
wing/mesh self-intersection. Existing render shadow acne is another
problem entirely. Initial intersection must be diagnosed and explicitly
handled, not hidden.

Candidate broadphase_support.rs implements pinned scan/overflow/indirect
support, validates ranges/scratch budgets and exact dispatch sizes. Receipt
6046 real GPU verified exclusive prefix scan of 2,049 entries / three
blocks against independent CPU values, input unchanged; simulated
kept counts and actual rebuild/indirect argument output also passed.
That initial support test did not generate actual VT/EE pairs. Subsequent
broadphase.rs actual gate 6078 verified 63,671 pairs against brute-force
CPU AABB search across all six pinned scenes. A repeated overflow fixture
retained 2/3 VT/EE pairs and marked all six omitted-pair vertices blocked.
dat.rs gate 6092 verified actual predicted crossing truncation, accepted
displacement/history, velocity and static collider projection. The full
shared solver trajectories now pass; see PHY-07. The conservative source
capacity policy may hold blocked vertices and must report overflow, not
pretend collision-free motion.

## PHY-07 — Neural optimizer, buffers and numerical evidence

m2m-deform-physics/src/forward.rs implements the pinned FP32 forward
update (fine, coarse and super hierarchy, V-cycle) with persistent GPU
buffers and 13 source-ordered dispatch stages. Each hierarchy uses
CSR offsets (count+1, starts zero, monotonic, final equals neighbor
count) and bounded valid neighbor IDs. Cluster membership uses exact
populations/inverse sizes; current source caps vertex count at 262,144
and each adjacency list at 4,194,304. This is the forward optimizer,
not an end-to-end integrator. It consumes validated graph, variables,
gradient/scales and fixed pinned weights, produces the tested update.
FP32 path does not require the device's optional FP16/subgroups.
Do not infer speed from kernel count or published upstream marketing;
measure actual dispatch and synchronization.

ReferenceGradient uses packed authenticated conformance scenes. It
runs exact inertia/gravity/analytic collider, membrane/hinge and
tet gradient entries plus fixed-point resolve, excluding VT/EE
pair gradients by reference design. Atomic fixed-point accumulation
has specific scale/bounds and decode; compare results as the
original contract, not arbitrary relaxed CPU tolerance.
conformance.rs parses typed bounded TNPK records, verifies fixture
provenance and links input packs/goldens. Inputs are QA fixtures,
not an arbitrary public model-loading format. step.rs validates
a bounded sequence of named direct/indirect passes and optional
hook ordering; 3,291 actual upstream mock dispatch rows were replayed
against the native plan (not full shader execution).

| Actual evidence | Outcome | Limit |
|---|---|---|
| 41 pipeline creations | Passed on real Vulkan GPU | Compile/binding only |
| 5995 rod | Analytic/additive/reset/refusal passed | Gradient only |
| 6011 optimizer | 12/12: six scenes × saturated/small; max relative errors 5.514e-6 / 4.275e-5 vs 3e-5 / 1.5e-4, log scale 1.3352e-5 vs 1e-4 | Forward update only |
| 6018 gradient | Six reference scenes, max relative 1.5197e-6 vs 1e-5 | No pair contact/timestep |
| 6025 planning | 3,291 ordered direct/indirect/hook records match | CPU dispatch schedule |
| 6028 integrated crate tests | All then-existing rod + 18 goldens passed | Standalone, not coupled step |
| 6036 strict Clippy | Passed before latest support addition | Specific revision |
| 6043/6046 broadphase support | Source + actual scan/overflow argument checks | Simulated counts, not pair search |

Subsequent actual evidence:
- 6078 actual pair discovery: 15,409 VT + 48,262 EE = 63,671.
- 6092 exact Planar-DAT prediction/accept/velocity: positive separation,
  omitted-pair hold and floor/sphere/capsule projections.
- 6116 actual preparation: ballistic gravity/damping, source mass
  retained separately from pin flag, kinematic targets and committed
  second substep.
- 6131 full coupled GPU first frames: all six within source hardware
  limits (maximum 0.125258 mm; jelly 0.010381 mm).
- 6136 full 225 frames/19 checkpoints: maximum later centroid 13.384 mm
  (<40), extent 38.047 mm (<100), cloth strain error 0.001946 (<0.004),
  jelly 0.013176 (<0.05). Zero measured pin drift, floor/sphere/capsule
  penetration or layer crossings at checkpoints, all strain limits pass.
- 6147 typed arbitrary mesh preprocessing: curved cloth 85/85 and
  oriented two-tet 113/113 floats bit exact against actual pinned
  mesh.js, ordered topology/CSR/cluster IDs exact, typed invalid refusal.
- 6155 typed runtime: actual 30 cloth pin drag and 40 jelly frames, six
  checkpoints bit-identical after reset/replay, preserves source mass,
  invalid pin target rejected before frame submission; strict 6159 PASS.
- 7874 graph/strict source gate. The multi-stage hardware command
  7878 passed pinned gradient, external scatter and shared hook
  controls but failed stationary timestep; subsequent 7890 measured
  zero-gradient learned bias. Neither failing timestep is counted as a pass.
- 7907 actual corrected straight-rod runtime, strict Clippy and five
  library tests passed; exact rest and held chain zero drift, active
  independent anchor response, pre-forward overflow refusal/poison and
  deterministic reset.
- 7913 actual intrinsic derivative singular/overflow and finite-
  difference/covariance controls, all 21 held-out triplets; no-rod
  typed cloth/tet replay passed.
- 7939 exact 595204d8: strict Clippy, six library tests and both actual
  native rod timestep tests passed (27 reviewed curved particles,
  21 bends, no rest/held-chain displacement, exact replay). Latest no-rod
  cloth/tet regression repeated at 7947. See PHY-03 for scope and limits.
- 8011 exact eec3975d actual reviewed three-branch swim/rod/pose/GLB
  pipeline (native GPU frame readbacks, exact held-out primary transforms), then 8015 binary
  source gate and 8016 frozen native preview playback handoff. This
  is a baked-clip integration demonstration, not dynamic GUI simulation.
  See PHY-08 for the exact archived receipt/provenance and strain limits.

This qualifies an isolated native solver, not a 60 FPS application. The
conformance loop timings include readbacks and independent CPU metrics;
profile actual renderer and interaction separately. See the candidate
report under coordination/reports/M2M-035-TINY-NEDO-FEASIBILITY,
third_party/tiny_nedo/LICENSE, NOTICE, SHA256 provenance and frozen tests.
## PHY-08 — Proposed authoring, deterministic replay and export

No simulator settings panel, physics-baked export or general cloth
attachment editor is currently qualified in the normal app. The typed
NativeSimulation API now supports from_cloth and from_tets, explicit
world-space pin targets on admitted vertex indices, fixed-count capsule
updates, advance (exactly one submitted frame), and reset. The caller
must replay the same driver/collider sequence for seeking. It returns
the current GPU position buffer; immutable source mesh is separately
retained. Radius, counts, material and input shape are checked; current
runtime caps are 65,536 vertices and 131,072 cells/edges subject to
additional device and pair limits. No implicit decimation or fallback.
The separately strict rod wrapper (PHY-03) admits at most 16,384
particles, explicit independent chains, `advance_reviewed` physical
substeps, and poisoned-state refusal/reset. Its optional intrinsic
rest-angle law is verified in isolated particle trajectories. It also
has one explicit private reviewed branch-to-animation bake witness below;
no normal automatically attached or interactive physics workflow.

Proposed GUI workflow: select surface/volume/chain; define attachment and collider
groups with actual rig IDs, verify rest mesh and topology; set material
and response parameters with units/presets; enable simulation explicitly;
simulate from known rest at deterministic fixed steps; inspect collision,
stretch, pins and status; reset/seek from checkpoint; bake only after
review. Manual keyframes and author clip data remain intact when disabled.

### Reviewed branch-to-physical animation witness — qualification boundary

The native BranchSecondaryBridge uses explicitly reviewed BranchExtendedDraft,
authoritative source geometry and source-family primary animation. It does
not infer ownership or anatomy. At each substep, evaluate primary FK and
reviewed donor-local attachment offsets, then send actual world-space root
targets and pin flags to NativeRodSimulation::from_intrinsic_rods. Intrinsic
rest is fixed from the accepted t=0 world positions; driver motion changes
root targets, not the physical material. GPU rows are read back rather than
manufactured from a desired animation.

To reconstruct local skeletal frames, transform accepted edges through the
full inverse parent affine, choose shortest parent-local swing from approved
rest direction, record exact local translation and terminal identity
rotation. Refuse ambiguous antiparallel or singular reconstruction. This is
not torsional inference or a second global scale. Retain primary skin
matrices and append only selected local channels. Export independently
reloadable locked and physical GLBs and compare each accepted sample with
actual solver rows, preserving mesh/index/skin ownership and held-out
transforms. Private exact reviewed playback proved the transport/export
workflow; its assets and detailed evidence are not distributed.

Physical correctness remains separately unqualified. A traced displacement
proves motion, not strain, convergence, calibrated tissue or collision
freedom. For a solid circular homogeneous section, axial stiffness
k=EA/L and flexural rigidity B=EI with I/A=r²/4, so
r=√(4B/(kL)). Derive cross-sectional area and dual volume from reviewed
geometry and justify density/modulus, mass ρV, EA/L and B=EI. Validate
rest, stretch limits, material sensitivity, numerical convergence and
accepted energy/strain before supplying a preset.

Compare body/branch transverse intersections at identical times between
locked and physical samples, distinguishing pre-existing seam/contact from
new crossings. Strict positive interior edge–triangle crossings establish
a lower bound only; they exclude grazing, coplanar, degenerate, containment
and between-sample contact. Generic bone capsules cannot replace real
surface and reviewed attachment constraints. The private experimental
result failed physical strain and collision quality despite successful
skeletal transport and playback. It is not a production-ready physical
animation or a normal GUI physics authoring route.

Next gates: generalized candidate discovery and stable source ownership;
reviewed attachment mitigation, material calibration, bounded strain,
substep collision, material/time convergence, deterministic replay,
interpolated glTF/FBX pose and track parity, and responsive GUI/MCP
integration. No private result is shipped or implied as general proof.

Skeleton-driven secondary chains can now bake local TRS channels in
this private reviewed case. Deformable cloth/soft bodies require a representation a target format
can actually encode (e.g. supported mesh animation/morph samples or
explicitly qualified simulation/cache exchange), not merely bone keys
and a claim of preserved cloth. glTF/FBX skinning alone does not encode
an arbitrary continuously simulated surface. Until an actual semantic
export is verified, refuse unsupported bake rather than flatten incorrectly.
For caching, key by asset ID, rig revision, settings, driver clip/time,
solver revision and simulation initial state; invalidate when changed.

Acceptance before GUI enable: standalone full scene trajectories are now
qualified for the pinned inputs; typed reset/replay also passed. Still
require actual imported garment/soft geometry, variable frame/substep
configuration within validated limits, appropriate explicit seam/proxy
mapping, moving skeletal anchors, visible simulation/render coupling,
reliable seek with actual driver sequence, independent export/bake
readback, material sensitivity, performance and no source mutation. Keeping one agent's
solver green while the GUI is incomplete is not release acceptance.
