# Public embedded WebAssembly source-path privacy

The historical WebView reference payload is distributed as a generated
TypeScript base64 constant. Its original binary was built at the archived
catalog-layout source milestone `dcb4dc91ad0378fac693f770902b39f3038f064e`;
its exact lockfile dependency versions are preserved. The generator embedded
compiler panic-source locations containing private build directory names.
Those original paths and the unredacted artifact are not distributed.

This publication-only derivative changes equal-length location prefixes
inside the first WebAssembly data segment, not executable opcodes, imports,
exports, section sizes, or any other bytes. The verification tool rejects
every input except the exact archived original, discovers the two precise
Rust source-location patterns, verifies that each is followed by a Rust
source filename, checks every change is within a data payload, and reverses
all replacements to reconstruct the exact original bytes. It refuses to run
without assertions. The tool does not contain any private path strings.

| Artifact | Original SHA-256 | Public SHA-256 |
| --- | --- | --- |
| generated TypeScript | `20268129a3a16fe22ab153018d26e815cae6de9f659c3cae60216b3135a3677f` | `bb71291ea60bedf99478198bb439fb0a512bb6090ac0ed0637c6d86a8296753f` |
| decoded WASM | `8d772807ab6a571be0f9fda1bc9805a8c8cd9e69e28a1a99d8126f0bd8503b8d` | `4e905aac0e6676ed3990c632994bbb51e61db3cd648232b2833dbe8baa04965c` |

The decoded binary is exactly 2,764,237 bytes in both cases;
125 Rust source-location prefixes (86 registry,
39 private workspace) were neutralized, changing 9,312
bytes solely inside data segment 0. No home-directory prefix remains.
The executable code section and all other non-data sections remain
byte-identical. Full structure and test proof is recorded in
[`WASM-PRIVACY-VALIDATION.json`](WASM-PRIVACY-VALIDATION.json).

Independent Node validation instantiated both original and public binaries
with no imports and identical 220 exports, ABI version 1 and 4 MiB input
limit. All seven original/public digest cases matched independent Node crypto,
including the current/legacy/Unicode wire fixtures, empty input, ASCII,
Unicode with NUL, and a multi-chunk >4 MiB input.

The existing unchanged frontend host tests were run using the locked offline
frontend dependencies against the public payload:
`CatalogLayoutRustOracle.test.ts` (all 363 original virtual catalog DOM
receipts) and `jsWireDigestParity.test.ts` (exact document wire and independent
digest). Two files / five tests passed, process exit 0. This verifies the
covered host behavior, not a new whole-product release gate or an assertion
that every runtime error text is identical (panic source paths are changed).

The original is retained privately. From a separately preserved exact
original generated TypeScript file, the deterministic verification utility is
`python3 tools/document-reference/sanitize-historical-wasm.py ORIGINAL.ts PUBLIC.ts RECEIPT.json`.
Future builds should use compiler path remapping before publication instead
of relying on this narrowly pinned historical transformation.
