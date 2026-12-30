# Volume 5 — Mathematical foundations and numerical contracts

[Handbook](README.md) · [Rigging](RIGGING-ANIMATION.md) · [Physics](DEFORMABLE-PHYSICS.md)

All formulas are in canonical coordinates unless stated otherwise. The
source anchors refer to 22b5b30c and the optional physics branch
c031c485, with geometry-aware refinement additions at ab098024. Sections
distinguish an implemented contract from a
mathematical reference or proposed diagnostic. Equations below are
provided in ordinary mathematical notation as well as examples.

## MATH-01 — Linear algebra and precision

The actual canonical scene affine type is m2m_scene::Affine64([f64;12]):
three contiguous columns of a 3×3 linear operator A, followed by
translation t, with meters and column vectors. For a point p, A p + t;
for a free direction d, A d. Written as homogeneous 4×4:

```text
    | A00 A01 A02 tx |
M = | A10 A11 A12 ty |
    | A20 A21 A22 tz |
    |  0   0   0   1 |
```

The rightmost transform applies first: M_parent M_local. Composition
(A1,t1) ∘ (A2,t2) = (A1 A2, A1 t2+t1). Its inverse is
(A^-1, −A^-1 t) when A is nonsingular; source rejects zero determinant,
nonfinite inputs and nonfinite inverse, rather than returning identity.
For hierarchy rotation/translation/scale with no shear use T R S; file
specific pivots/rotation orders are resolved at codec boundaries.
A reflection (det A < 0) reverses orientation; the consumer must account
for vertex winding and tangent sign rather than treating reflection as
a proper quaternion rotation.

Dot product u·v measures alignment; cross u×v gives oriented area and
perpendicular vector; ||v|| = sqrt(v·v). Normalize only nonzero finite
vectors. For nonuniform scale, the geometric normal is transformed by
A^-T and normalized (where nonsingular), not by the point operator.
For example A=diag(2,1,1), n=(1,1,0) gives a transformed normal proportional
to (0.5,1,0), whereas transforming it directly gives (2,1,0), a different
lighting direction. Under skinning, transforming by the blend inverse
transpose is not generally equivalent to recalculating the deformed
surface normal; document actual shader convention and validate artifacts
rather than declaring the more accurate option live.

Precision: f64 scene/domain transforms provide stable reference calculations;
GPU and some encoded accessors use f32. Cast once at a defined boundary;
a finite f64 may overflow f32. Evaluate tolerances in the units of the
contract. Example canonical source 180 centimeters converts to 1.8 m;
source scale must not be applied again at renderer/export. Source:
m2m-scene/src/math.rs, m2m-skeleton-edit/src/math.rs, m2m-numeric/src/lib.rs,
m2m-retarget-map/src/retarget_math.rs.

## MATH-02 — Quaternions, Euler rotations, swing and twist

The scene/render quaternion convention follows components (x,y,z,w),
where q=(v,w), a unit quaternion for rotation. For unit axis a and angle
theta, q=(a sin(theta/2), cos(theta/2)). Quaternion q and −q encode the
same rotation. Composition q_parent q_local applies local then parent.
The conjugate q* = (−v,w) is the inverse for unit rotations; for a point
p use q (p,0) q*. Multiplication:
(v1,w1)(v2,w2)=(w1 v2+w2 v1+v1×v2, w1 w2−v1·v2).
Normalize after finite arithmetic; a nearly zero quaternion is a
degenerate rotation, not identity by default.

Spherical linear interpolation after choosing the same hemisphere:
if q0·q1 < 0 negate q1, then theta=acos(clamp(q0·q1,−1,1)).
q(t)=sin((1−t)theta)/sin(theta) q0 + sin(t theta)/sin(theta) q1,
for t∈[0,1]; near zero angle normalized linear interpolation avoids a
singular denominator. Source Euler channels can encode intended branch
motion that must not be lost by a careless shortest-path conversion.
FBX must retain correct axis order, pre/post transforms and continuous
rotation across a wrap. Example +170° to +190° is a 20° arc, not −340°.
Compare evaluated rotations up to quaternion sign, not element sign alone.

For a unit twist axis a, project the imaginary part of q onto a and
normalize (a(v·a),w) to get the twist when valid; the residual swing
is q q_twist^-1. Degenerate cases and the exact composition convention
need source tests. This gives a way to reason about distributed limb
twist and joint limits. Not a guarantee every source rig uses this
decomposition. Source: m2m-retarget-map/src/retarget_quat.rs,
retarget_transform.rs, retarget_joint.rs, retarget_chaintwist.rs;
FBX animation/axis conversion.

## MATH-03 — Hierarchy, inverse bind, LBS, DQ and morphs

### Forward kinematics and bind space

For joint j with parent p, global pose G_j(t)=G_p(t)L_j(t).
A root uses its local transform relative to the chosen scene root.
Resolve actual hierarchy order first (source glTF nodes need not be
topologically sorted); cycles are invalid. For mesh global transform
M(t), mesh bind world M_b and joint world bind B_j, the geometry-space
skin operator is K_j(t)=M(t)^-1 G_j(t) B_j^-1 M_b.
If the format already supplies equivalent inverse bind palette I_j,
use the appropriate same-space relation M(t)^-1 G_j(t) I_j.
At rest when M(t)=M_b and G_j=B_j, K_j=identity. Do not mix a world-space
operator with a mesh-local point, or multiply mesh world twice.
m2m-scene represents explicit world bind evidence or an inverse-bind
palette; format adapters supply resolved transforms.

### Linear skin modes

For rest point x and weights w_i, S=Σ w_i. The actual
evaluate_linear_influences in m2m-scene/src/skin_deformation.rs implements:

| Mode | Geometry-space law |
|---|---|
| Normalize | x'=Σ w_i K_i x / S for S>0 |
| TotalOneResidual | x'=Σ w_i K_i x + (1−S)x, 0<S≤1 |
| AdditiveOrdered | x_0=x; x_k=x_(k−1)+w_k(K_k x_(k−1)−x_(k−1)) in supplied order |

Empty/all-zero linear rows remain at rest. Negative/nonfinite rows,
above-one TotalOne and nonfinite result are refused. Ordering is essential:
two rotations around different axes usually do not commute. An FBX
associate transform needs source-based resolution before this evaluator.

Example x=(1,0,0), K1 translates +2 along X, K2 translates +4,
weights (0.2,0.3): Normalize yields (0.2×3+0.3×5)/0.5=4.2.
TotalOne gives 0.6+1.5+0.5×1=2.6. Ordered additive translations
also give 2.6, but anisotropic/rotational transforms can differ.
Replacing all modes by normalized LBS changes source result.

A linear blend of opposing rotations can collapse volume. With 50/50
rotations +60° and −60° around Z, x=(1,0,0) maps to (0.5,0,0),
while the physically blended proper rotation can preserve x's length.

### Dual-quaternion skinning and Blend

Rigid translation t and rotation r are represented by real r and dual
d=0.5 (t,0)r. The implemented source evaluator requires finite rigid
geometry-space transforms and nonnegative normalized weights
(sum within 1e-6), corrects hemisphere relative to accumulated real
quaternion in source order, forms weighted R and D, divides by ||R||,
then orthogonalizes D←D−(R·D)R. Reject degenerate real norm. The output
position is vector(R(x,0)R* + 2 D R*). DQ's normalization avoids
linear matrix collapse in the opposing rotation example, but nonrigid
scale/shear, odd source semantics or conflicting motion can invalidate
its use. The blend evaluator computes
x'=(1−b)x_LBS+b x_DQ, where b∈[0,1] is the authored source
control-point factor.

The existing GPU mode-specific routes use source mode, not a global DQS
replacement. Real candidate qualification covered specific advanced FBX
cases. Global DQS deformation holdouts previously showed regressions,
including increased shoulder compression/stretch and displacement.

### Blend shapes

For base position x, offsets Δx_k and signed finite shape weights m_k:
x_m=x+Σ m_kΔx_k before skin evaluation. Do not normalize shape weights
like influence weights. Missing semantic deltas contribute zero; normalize
directions only as appropriate after accumulation. If base already
contains the weight's displacement and the same weight is then applied,
the output is wrong. Source: m2m-scene/src/math.rs,
m2m-scene/src/skin_deformation.rs; wgpu-renderer/src/morph_gpu.rs.

## MATH-04 — Kinematic degrees of freedom (DoF)

Degrees of freedom describe independently variable generalized coordinates.
A rigid body in 3D has six physical DoF (three translations, three
rotations). A hinge has one rotation, ball-and-socket up to three;
a fixed attachment has zero independent local DoF even though it moves
with its parent. Uniform/nonuniform scale channels are animation
parameters, not ordinary rigid-body mechanical DoF. A quaternion has
four components but one unit constraint and a sign equivalence, hence
three rotation dimensions, not four.

In a constrained rig with generalized coordinates q∈R^n and independent
equality constraints c(q)=0, local tangent freedom, at a regular point,
is n−rank(J_c), J_c=∂c/∂q. Active joint limits change the feasible
directions; inequalities form a feasible cone rather than simply
subtract every listed bound. IK target equations p(q)=p_target reduce
the remaining freedom where their Jacobian has rank. A straightened limb
may lose controllable directions at a singular configuration. Use
appropriate local units/scales and assess conditioning, not just
count bones. For example, a two-link planar arm with two hinge angles
can control x,y away from singularities, but at full extension the
2×2 position Jacobian has rank one. The second Cartesian direction
cannot be obtained to first order.

Current source uses local TRS, hierarchy, editing masks and qualified
contact/limb constraints. The geometry-aware proposal admits explicitly
selected stable joint axes and bounded rotational increments. This is a
local control space, not a complete per-joint arbitrary-anatomy mechanical
DoF analysis UI. A stationary authored joint does not prove a locked joint.

### Surface-dependent controllability

Mesh response depends on the skin, not merely the skeleton graph. Let x_v
be an actual bind-space source position, T_j(q) its skin operator and w_vj
its normalized skin weights. For LBS,

```text
 p_v(q) = Σ_j w_vj T_j(q) x_v
 J_v = ∂p_v/∂q
 J_e = J_a − J_b,    e = p_a − p_b
```

A joint with an allowed rotation but no affected descendant skin weights
has zero local geometric sensitivity for that selected region. A rigid
piece with all vertices attached to one joint can translate or rotate
without changing internal edge lengths; an edge-strain-only objective
cannot identify its rigid-body motion. Conversely a split seam with
conflicting weights can separate under a small allowed joint rotation.
The physical DoF of the rig is not replaced by the number of mesh edges;
these measurements determine the rank and conditioning of an observed
local estimator on the actual mesh. The useful motion meaning is derived
from reviewed geometry, attachment, hierarchy and authored episodes, not
from asset names or vertex counts.

Source: `m2m-retarget-map/src/{adaptive_strain,pose_refinement,contact_constraint}.rs`,
`m2m-ui-gtk4/src/retarget_pose_refinement.rs`; see RIG-05/06/08.

## MATH-05 — Effective degrees of freedom (EDF): local estimator diagnostic

**A bounded local Rust primitive and private geometry-aware proposal adapters exist; full live correction is not yet qualified.**
Unlike physical DoF, EDF measures sensitivity/complexity of a
regularized local estimator. Useful for adaptive corrective morphs,
weight fitting or constrained IK where several variables are redundant
or near singular. It is not the trace of an arbitrary skinning matrix.

Linearize residual around current q:
r(q+δ)≈r(q)+Jδ, J∈R^(m×n). With positive-semidefinite measurement
weight W and scalar ridge λ>0, minimize

```text
 ||sqrt(W)(Jδ - y)||² + λ||δ||²
 A = sqrt(W) J, b = sqrt(W)y
 δ* = (AᵀA + λI)^−1 Aᵀb
 predicted weighted outcome b_hat = H b
 H = A(AᵀA + λI)^−1 Aᵀ
 EDF = tr(H) = Σ σ_k²/(σ_k²+λ)
```

Here y is the desired correction residual (sign chosen consistently with
the linearization), σ_k singular values of A. For two σ=2,0.2 and λ=1,
EDF=4/5 + 0.04/1.04≈0.83846, despite two coordinate columns.
A small singular value receives strong attenuation; larger directions
remain effective. As λ→0 at regular rank EDF approaches rank(A); as
λ→∞ it approaches zero. At λ=0 rank deficiency requires a pseudoinverse.
For hard constraints, choose a feasible basis N of the linearized
nullspace and analyze JN with its actual metric. General penalty matrices
or nonlinear constraints require the adapted influence operator; formulas
don't transfer blindly. Measuring EDF alone cannot establish motion
fidelity or remove interpenetration.

The Rust primitive in `m2m-retarget-map/src/adaptive_strain.rs` solves a
bounded, explicitly weighted local least-squares step with scalar
damping using a Cholesky factor rather than a matrix inverse. It can
compute the local regularized EDF from the same factor. In addition,
the affine-rotation basis provides a derivative for the log edge-length
ratio with respect to a selected local joint rotation, using only
actual descendant skin-weight contributions. This is a linearization,
not a promise that a nonlinear pose step is physically acceptable.
Re-evaluate actual skinned vertices, constraints, and motion intent
before accepting an update.

Mesh geometry adds evidence to mechanical constraints. A topology
analysis distinguishes true open boundaries, intentionally separated
vertex fans, and coincident split render vertices. Skin weights
describe which actual surfaces move together; disjoint support may
indicate an accessory rather than a limb. Authored motion samples
indicate observed excursion and velocity without defining absolute
joint limits. A geometrically plausible candidate should minimize
weighted local stretch/compression, seam separation, contact/floor
violations and deviation from intended motion. Stable vertex and bone
identities, actual bind transforms and selected constraints are
necessary. A closed coincident seam does not authorize destructive
index welding; correct its weight relationship only on an explicit
private candidate and validate surrounding strain over held-out frames.

For a selected edge `e=(i,j)` with nonzero rest length, a useful
scale-invariant residual is `r_e=log(||p_i(q)-p_j(q)||/||p_i(0)-p_j(0)||)`.
Its local derivative is the projected differential of the actual
deformed endpoint positions divided by the squared current edge length.
A collapsed edge is not differentiable under this residual and must
refuse or use an explicitly different validated objective. Active joint
constraints determine the allowed tangent variables, not the number
of bones or a generic trace of a skinning matrix. A trust region,
nonlinear trial evaluation, and separate held-out motion comparison
are required to avoid mistaking movement suppression for a repair.

Prefer computing small Jacobians/SVD or a stable least-squares solve
over forming an explicit matrix inverse in production. For very large
linear operators a Rademacher trace estimate E[zᵀHz]=tr H can reduce
cost; report sampling error and reproducible seeds. It may add noise
and is not beneficial for a 2×2 or 3×3 solver. Use finite differences
or analytic derivatives checked against each other. Validate on simulated
rank-deficient and near-singular inputs and independently held-out
character/clip pairs; quantify physical distortion and retained motion.
The implemented local EDF kernel has source-level numerical tests;
it is not merely a design direction. `pose_refinement.rs` consumes the
actual weighted Jacobian with at most 192 local coordinates/4,096 rows,
reports local estimator sensitivity, and checks hard ranges and held-out
measurements through actual nonlinear trial poses. The native adapters
use canonical source geometry and independently witness the Float32
native palette (10 µm absolute plus 2 ppm relative parity tolerance).
This parity tolerance is not the deformation acceptance tolerance.
No global solve, automatic anatomy inference, general physical DoF
identification, or completed live V7 qualification is implied.

## MATH-06 — Mesh geometry, graph paths and viewport rays

Triangle barycentrics: a point x=a+u(b−a)+v(c−a) with u,v≥0,
u+v≤1 belongs to the triangle. Interpolate an attribute using
(1−u−v)a_attr+u b_attr+v c_attr; a normal may need renormalization.
An oriented area vector is cross(b−a,c−a)/2. Zero area gives no reliable
normal. Adjacency derives from actual topology, not simply neighboring
positions; meshes with duplicated seam positions may be distinct.

Chain arc parameter s_i=Σ_{j≤i}||p_j−p_(j−1)|| /
Σ_all||p_j−p_(j−1)||. It is invariant to common positive scale but
not a semantics estimator. Candidate RIG-05 applies mutual-nearest
ordering and margin checks; zero-length or ambiguous anchors refuse.


### Area-weighted geometric support

For selected positive-area triangles F and explicitly selected source
skin slots S on one actual mesh instance, the native coverage adapter
assigns each position v a lumped area and chain membership:

```text
 A_v = Σ_{f∈F, v∈f} area(f) / 3
 m_v = Σ_{j∈S} w_vj
 support_v = A_v m_v
```

Project selected positions along the actual bind-space chain and its
terminal direction, and inspect this weighted support distribution.
The mass-like area weight accounts for uneven tessellation; m_v is a
skin membership, not physical mass. A weights-only result is unverified.
A confirmed selection needs exact source face IDs forming a connected
component through shared position-index edges. A distance-grouped
FAR-derived topology diagnostic may explain split boundaries but never
creates that connectivity by welding. This distinction prevents a
nearby disconnected accessory from becoming an inferred limb extension.
The optional overlay additionally requires agreement of all joint-bind
and declared mesh geometry transforms. Source:
`m2m-ui-gtk4/src/chain_coverage_native.rs`,
`m2m-retarget-map/src/chain_coverage.rs`,
`m2m-scene/src/mesh_topology_review.rs`.

Camera projection maps world homogeneous p to clip=P V p, then
NDC=(clip.x/w,clip.y/w,clip.z/w) for valid w. Viewport mappings use
the actual convention, including Y axis and physical extent; for top-left
pixels x,y with width W,height H, x_ndc=2x/W−1,
y_ndc=1−2y/H under typical conventions. Inverse projection plus view
gives a world ray. A plane through p0 with unit n and ray o+td gives
t=n·(p0−o)/(n·d); near-parallel denominator must reject or use an
explicitly defined handling. A world-space drag delta must be converted
back into correct joint-local coordinates. The installed New Animation
reference uses nearest NDC distance ≤0.02 and strict first tie;
root exclusion occurs after hit selection. Do not replace source picking
with arbitrary pixel thresholds and claim exact parity. The completed
direct-manipulation lane remains under qualification.

Broadphase spatial hashing selects candidate pairs, not actual collision;
see physics. Source: m2m-glb-scene/src/topology.rs, m2m-skin-core/src/
smoother_adjacency.rs, m2m-observation-geometry, adaptive_chain.rs.
## MATH-07 — Optimization, corrective position deltas and stability

A correction minimization may balance an error to intended pose, edge
length/stretch, penetration/contact residual, deviation of joint angles
and regularization. The objective must explicitly state units and
weights; minimizing only mesh error can suppress all motion. For a
linearized method, use δ to reduce residual, update with trust region/
line search or bounded correction, reject nonfinite/singular directions,
and verify the actual accepted pose, not just estimated objective.

One actual narrow implemented kernel:
m2m-skin-core/src/corrective_morph.rs solves a requested posed-space
position correction Δp in four-influence normalized LBS using
A_blend=Σ w_i A_i. Translation cancels in the difference, so a pre-skin
position morph Δx=A_blend^-1 Δp reproduces the desired shift.
The kernel requires normalized finite weights (sum within 1e-4);
finite nonnegative posed/rest limits; normalized determinant magnitude
at least 1e-8; reconstructs and checks residual ≤1e-10 max(||Δp||,1e-6).
It refuses excessive shift, bad weight, nonfinite/singular/residual cases.
It *does not infer* the desired correction, handle DQ/additive mode, or
make a complete pose-space deformation system.

Example A_blend=diag(0.5,1,1), Δp=(0.002,0,0)m ⇒ Δx=(0.004,0,0)m.
If the rest limit is 0.003 m, reject even though algebraic solution exists.
If A_blend has a zero X scale, no stable inverse exists. Use controlled
pose-space morphs only with independent scene/normal/seam/intersection
tests at holdout subframes; arbitrary extrapolation can alter rest
geometry or change export behavior.


### Multi-pose seam weight estimation (separate from pose correction)

With positions and skin palettes fixed, changing weights is a local
constrained estimation problem. For an explicit group of coincident
source positions, require a common weight vector w_g, with nonnegative
components summing to one and no more than four already supported slots.
All untouched vertices are exact anchors. A projected gradient method
can minimize a weighted quadratic objective across actual sampled poses:

```text
 minimize Σ_t Σ_v ||p_v(w,t) − p_v(w_old,t)||² * a_vt
        + Σ_t Σ_e ||(p_a − p_b) − e_target(t)||² * b_et
        + Σ_t Σ_s ||gap_s(w,t) − gap_target_s(t)||² * c_st
        + λ Σ_v ||w_v − w_old_v||²
 subject to w_v ≥ 0, Σ w_v = 1,
            w_a = w_b for reviewed coincident groups,
            w_v = w_old_v outside explicit editable region
```

The implemented bounded `m2m-skin-core/src/seam_reconcile.rs` uses
source-position incidence, original authored slots, actual native skin
matrices, a local three-ring connectivity bound, explicit selected rows,
monotonic backtracking and Euclidean simplex projection. Edge targets
retain the actual baseline edge direction with a soft length envelope
(0.85–1.15 of rest for ordinary nonzero edges). Unselected neighboring
seam gap targets preserve original gap vectors; selected groups target
zero. These are engineering objective weights, not universal material
properties or a proof of contact mechanics. Four-lane support and
original storage boundaries are explicit; source rows are not silently
truncated or globally averaged.

Training and held-out poses are disjoint sampled observations. A decrease
in fit objective is insufficient: each actual selected or neighboring gap,
edge stretch/compression and very short edge deviation is compared using
explicit unit-aware thresholds. Held-out worsening or no measured local
improvement refuses. A private serialized candidate preserves source
anchor bits; deterministic normalized-integer rounding or Float32
quantization can change a proposed value, so actual native full-pose
comparison repeats after encoding. A failed pre-serialization proposal
has no post-serialization result. The sample-based test does not imply a
continuous-time certificate. In the actual adapted asset the independent
local proposal closed a gap but increased many incident strains; the
correct result was refusal, not activation. See RIG-08.

For pose rather than weight refinement, `pose_refinement.rs` has explicit
soft observed strain intervals (distance outside interval), Fit/HeldOut
roles, hard reviewed ranges, selected local rotation-vector increments and
bounded nonlinear trials. The private native frame/clip adapter validates
combined edits over actual sampled clips, retains untouched transforms and
checks explicit limits. That path does not alter weights and is not an
implicit physical simulation. Geometry evidence, physical DoF, local EDF,
pose refinement and seam-weight reconciliation are distinct contracts.

### Proper affine orientation with fixed local scale

For positive-det parent linear transform A, desired world proper rotation R
and fixed positive diagonal local scale S, the local proper rotation is
Q = polar(S⁻¹ Rᵀ A)ᵀ. With left polar stretch H, Rᵀ A Q S = S H S
is symmetric positive definite. Consequently polar(A Q S) = R without
removing the actual local scale or changing joint translations. This is
different from simply multiplying the inverse parent polar rotation by R,
which can fail under nonuniform affine parents. The bounded implementation
checks finite determinant, conditioning, proper orthogonality, positive
stretch, reconstruction and serialized orientation residual; improper or
singular transforms are not silently coerced. Independent SVD verification
of 2,321 actual-world/parent cases passed at <1.2e-14 component error.
The native complete retarget trajectory is still independently gated.
Source: `m2m-scene/src/affine_polar.rs`, `m2m-ui-gtk4/src/retarget_adaptive.rs`.

The paired-gap objective can use a reviewed coincident source endpoint
pair without changing UVs or topology. A separate bounded post-skin local
experiment reduced the actual Bow selected gap 110.831→86.764 mm at one
frame without worsening the other 5,909 reviewed gap pairs or 62,410
source edges at that frame. That is not an exportable skeletal clip.
Exact inverse ordinary LBS can represent the solved positions as pre-skin
Float32 morph deltas at the solved time, but a LINEAR weight pulse failed
adjacent-time holdout. Multi-time corrective basis and interpolation
must pass actual source/native metrics before a morph channel is exported.

Physics gradients are energy derivatives and a separate use of numerical
optimization, documented in Volume 6. Compute derivatives with appropriate
precision and compare finite-difference reference when possible.

## MATH-08 — Time, interpolation, tolerances and reproducibility

Time in seconds t, rate f samples/s, nominal frame f t. A 29.97 rate is
commonly rational 30000/1001; exact source frame k corresponds to
k×1001/30000 seconds. The 30 FPS display ruler may differ. Never drop
a final hold merely because two values are identical. Evaluate at exact
keys, epsilon before/after any STEP boundary, midpoints, first/end,
multiple loops and independently selected random holdout samples.

For u=(t−t0)/(t1−t0), linear sample (1−u)p0+u p1; STEP chooses p0
before next key. Cubic Hermite reference:
h00=2u³−3u²+1, h10=u³−2u²+u, h01=−2u³+3u², h11=u³−u²,
p=h00 p0 + h10 Δt m0 + h01 p1 + h11 Δt m1.
Tangent units are value per second. Quaternion cubic requires the
specified normalization semantics; only admit actual supported cases.
A Float64 sequence compressed into Float32 must stay strictly increasing
where required by the output format. Near-coincident times collapsing
to the same representable value are a refusal, not an excuse to drop
a key silently.

For floating-point comparison use absolute error |x−y| and relative
error |x−y|/max(|y|,epsilon), or scale-aware combined tolerance; record
both and the chosen epsilon. Compare orientation by 2acos(min(1,|q·r|))
with normalized inputs, spatial error in meters, timing in seconds, and
byte identity where serialization contract requires it. Use exact hashes
for source bytes/texture payloads and exact ordering for identity. Test
NaN/Inf, singular matrices, zero-length paths, limits, negative/canceled
edits and stale generations. A successful test is specific to its revision,
fixtures and tolerance. Source: m2m-document/src/frame_schedule.rs,
evaluation.rs; m2m-remix; physics conformance.
