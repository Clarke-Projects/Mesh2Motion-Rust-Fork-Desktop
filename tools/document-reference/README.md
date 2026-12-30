# Independent Rust document reference tools

Current source contains only independent Rust reference arithmetic and immutable fixture/source-provenance checks, not the historical frontend runtime. Ordinary tests:

```sh
CARGO_BUILD_JOBS=1 cargo test --locked --offline --manifest-path tools/document-reference/Cargo.toml -- --test-threads=1
```

Retained: frame-schedule-reference, rig-identity-reference, document-create-reference, document-conversion-reference, document-clip-import-reference, weight-adjacency-reference and wolf3d-morph-reference. Source-byte checks read immutable archived files under `reference/legacy/oracle-source` or existing native test fixture snapshots, never executing TypeScript. Existing expected JSON/TSV and original source SHA-256 values are unchanged. Historical procedures and original ignored external Node/Three/WASM/browser tests are preserved at the immutable public source revision `41bdbc67f8b5ba8e6acfb58e97de569d60959f57`; run them from a separate disposable checkout only, with their original dependency locks. They are not native production tests or part of the installed app.
