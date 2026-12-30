# Independently authored public animation document fixtures

These are synthetic test motions, not exported historic creative animations,
saved player records, or evidence of live preview qualification.

All three use the real 66-bone Human identity and authoritative bind transforms
from the already tracked public `../rig-identity-oracle.json` case
`native-human`, SHA-256 `53d1cef900c9e6d7dc8b17bade5b89096923c5ad3e9cbea6718919c09551395a`.
The original signature independently hashes to
`e02f544092433209e1360d242ed35e969bb50688d12cdc7136c5a51b61e4280a`.
The generator copies only the public catalog and bind transform metadata. No
historical animation channels, keyframe samples, clip names, or user data are
used. Every channel is newly authored by a deterministic triangle pulse over
17 timestamps, position/scale offsets and rational local Z quaternion rotations.

| Document | Revision | Channels / keys | Bind rest |
|---|---:|---:|---:|
| current | 19 | 16 / 272 | 66 |
| legacy | 1 | 11 / 187 | omitted |
| legacy-compatible | 13 | 13 / 221 | 66 |

The current/no-rest pair preserves the wire, persistence, duplicate/error,
authority and compare-and-swap regression contracts. The rest-compatible
revision 13 fixture retains the stale-preview test's eligibility on the exact
historical Human rig. No claim is made that the optional native UI gate has
already rendered these new fixture files.

## Reproduce

From the repository root, create a fresh output directory and run this
test-fixture authoring tool (Python standard library only):

```sh
python3 crates/m2m-document/tests/fixtures/owned-animation-documents/generate-owned-documents.py \
  crates/m2m-document/tests/fixtures/rig-identity-oracle.json FRESH_EMPTY_DIR
```

Files are created exclusively, never overwritten. `VALIDATION.json` records
actual independent Node JSON parsing and exact signature reproduction;
each rest coordinate was checked bit-for-bit against the existing public
rig oracle. Node JSON.stringify / crypto, OpenSSL and direct execution of
the existing production Rust WASM digest ABI agreed on each document.
The existing independent Rust document-reference tool recomputes the public
wire oracle against the newly authored current and legacy JSON files and
the original unchanged numeric Unicode row. The original private motion
wire rows are not shipped.
