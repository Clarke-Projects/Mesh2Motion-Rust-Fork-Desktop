# Independent Rust skin reference tools

Current source contains only independent Rust reference arithmetic and immutable fixture/source-provenance checks, not the historical frontend runtime. Ordinary tests:

```sh
CARGO_BUILD_JOBS=1 cargo test --locked --offline --manifest-path tools/skin-reference/Cargo.toml -- --test-threads=1
```

Retained: classifier, extremity, head weight, smoother adjacency/grouping/kernel, weight calculator and normalizer reference tests. Source-byte checks read immutable archived files under `reference/legacy/oracle-source` or existing native test fixture snapshots, never executing TypeScript. Existing expected JSON/TSV and original source SHA-256 values are unchanged. Historical procedures and original ignored external Node/Three/WASM/browser tests are preserved at the immutable public source revision `41bdbc67f8b5ba8e6acfb58e97de569d60959f57`; run them from a separate disposable checkout only, with their original dependency locks. They are not native production tests or part of the installed app.
