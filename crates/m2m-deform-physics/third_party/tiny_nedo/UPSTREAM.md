# tinyNeDO pinned upstream
Source: https://github.com/wrong-nebula/tinyNeDO/tree/4add69b0a58375a8cace0a77036ca5d99e071dfa
Revision: 4add69b0a58375a8cace0a77036ca5d99e071dfa
The vendored WGSL and FP32 weights are byte-identical to the named upstream
revision. Upstream Apache-2.0 LICENSE and NOTICE accompany all copies;
NeDO and Newton attribution is retained in NOTICE. SHA256SUMS identifies the
exact files. The Rust host is independent Mesh2Motion code, not a JS runtime.
The vendored shaders and weights are not by themselves a complete simulation:
the full broadphase, mesh preparation, ordered dispatch, verification,
material and collision configuration still need qualified Rust adapters.
The derived broadphase_support.wgsl is the SUPPORT_WGSL template in upstream
broadphase.js, rendered with its pinned integer constant definitions and a
prominent extraction/modification notice. It contains no host JS or other
runtime dependency. All other vendored WGSL files are unchanged upstream bytes.

Native typed cloth/tet preprocessing in src/mesh_build.rs is derived from
pinned mesh.js (Apache-2.0, Copyright 2026 wrong-nebula), preserving ordered
edge and cluster construction and f32 accumulation, with explicit stricter
invalid-domain refusals. The independent QA oracle mesh_builder_oracle.tnpk
contains actual pinned buildClothFromIndexedMesh/buildTetMesh outputs,
generated from independently authored small curved cloth and two-tet cells.
No upstream JS is executed by the application runtime.
