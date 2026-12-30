# Static rig catalog candidate

Pure Rust candidate for the shipped rig configuration, not the live skeleton,
geometry, fingerprint, renderer qualification or transport owner. This crate
is not linked by desktop, MCP, renderer or any active frontend path yet.
The original TypeScript remains the current authority until separately tested
adoption. Candidate reads the existing asset manifest directly. The only copied
settings source is generated from the original TypeScript ordered object literal
by a restricted AST projection. The full actual TS oracle is test evidence,
not a second runtime catalog.

## Source verification

The frontend oracle is src/lib/RigCatalogOracle.test.ts. Run from frontend
against pinned source and local dependencies. Normal test replay compares the
actual module output/source hashes, and an explicitly chosen new external output
file can be generated with M2M_RIG_CATALOG_ORACLE_OUTPUT. It does not execute
an independently translated TS catalog. It calls actual RigConfig,
reference_model_catalog, preview_src, poster_src, animated_preview_src and actual
enum declarations. Extract settings from oracle.settings into data/settings.json
without editing or choosing values; Rust tests check exact equality. Do not
regenerate the fixture merely to make unintended source drift pass.

Run cargo test --locked --offline and cargo clippy --locked --offline --all-targets
-- -D warnings from this standalone crate, using the guarded low-priority QA
budget. The root Cargo manifest and lock remain untouched.

## Boundary

Fish logical family is fish; installed asset/preview folder is shark.
Reference model dropdown additionally includes the actual Human (A-Pose)
test-file asset; it isn't a tenth rig family. Error/None are sentinels.
Human hand type enum is preserved without implementing the live hand skeleton
solver or UI default. Preview URLs are generated only for known shipped
animations with light/dark theme, not custom imports or historical extra media.
Manifest animation sequence is retained; actual UI sort/search/filter, runtime
library load/mutation state and fingerprints remain separate.

Missing configured rig/variation, invalid/unsafe source identities or duplicate
family/variation/animation identities refuse in the candidate rather than
silently return a partial catalog; current complete TS source has no such
warnings. This is a fixed shipped-source candidate, not an arbitrary untrusted
external JSON importer. The current TS warnings/skip behavior for missing
catalog records is deliberately not claimed as runtime parity outside the
pinned complete source. Unknown asset key never falls back to another rig.

Integrated exact source `b436ced`; root/shared lockfiles and normal live catalog unchanged.
