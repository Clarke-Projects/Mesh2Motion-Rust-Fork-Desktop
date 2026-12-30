Pinned tinyNeDO revision 4add69b0a58375a8cace0a77036ca5d99e071dfa:
https://github.com/wrong-nebula/tinyNeDO/tree/4add69b0a58375a8cace0a77036ca5d99e071dfa/conformance
The six input packs were generated with the pinned upstream pure reference
scene generator in a private audit checkout, not with the Rust implementation.
The six FP32 binary reference outputs, manifest and tolerances are copied
unmodified from the upstream conformance directory. This is QA data only, not
app runtime assets. Exact input-to-golden FNV identities are checked by Rust.
See ../../../third_party/tiny_nedo/LICENSE and NOTICE for attribution.
The dispatch traces were captured directly from the pinned upstream
`encodeSubsteps` using an inert mock pass, recording dispatch types, arguments
and hook points; the Rust planner independently reproduces those rows.
