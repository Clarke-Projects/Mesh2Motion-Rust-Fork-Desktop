# Historical bundled Rust WebAssembly dependency notices

This inventory covers the distributed historical embedded WASM from m2m-wasm-core, not all unbundled native, Tauri or other Cargo dependencies.

The exact generation milestone dcb4dc91 has archived Cargo.lock SHA-256 897648cb066964b3f71b0f921d4237cf9b54ebe6c1d849596283412b2055a0b0. Current lock adds a local MIT scene crate; its 32 external package versions/checksums are identical. Offline locked Cargo metadata for wasm32-unknown-unknown resolves 21 normal non-proc external runtime-package candidates. LTO may eliminate constructs, so this is a conservative notice set rather than a claim every crate contributes instructions.

MIT alternatives retained as declared by each package (including MIT option to Unlicense). Each original notice was read from the exact cached crate archive verified against the historic Cargo.lock registry SHA-256. [Combined original crate notices](WASM-LINKED-CRATES-NOTICES.txt) and [archive/license receipt](WASM-DEPENDENCIES.json) preserve exact texts and hashes.

| Crate | Version | Declared package license |
| --- | --- | --- |
| aho-corasick | 1.1.5 | Unlicense OR MIT |
| block-buffer | 0.12.3 | MIT OR Apache-2.0 |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| const-oid | 0.10.3 | Apache-2.0 OR MIT |
| crypto-common | 0.2.2 | MIT OR Apache-2.0 |
| digest | 0.11.3 | MIT OR Apache-2.0 |
| dyn-clone | 1.0.20 | MIT OR Apache-2.0 |
| hybrid-array | 0.4.16 | MIT OR Apache-2.0 |
| itoa | 1.0.19 | MIT OR Apache-2.0 |
| memchr | 2.8.4 | Unlicense OR MIT |
| ref-cast | 1.0.27 | MIT OR Apache-2.0 |
| regex | 1.13.2 | MIT OR Apache-2.0 |
| regex-automata | 0.4.19 | MIT OR Apache-2.0 |
| regex-syntax | 0.8.12 | MIT OR Apache-2.0 |
| schemars | 1.2.3 | MIT |
| serde | 1.0.228 | MIT OR Apache-2.0 |
| serde_core | 1.0.228 | MIT OR Apache-2.0 |
| serde_json | 1.0.150 | MIT OR Apache-2.0 |
| sha2 | 0.11.1 | MIT OR Apache-2.0 |
| typenum | 1.20.1 | MIT OR Apache-2.0 |
| zmij | 1.0.23 | MIT |


Embedded compiler source locations identify commit 58cf8f9c35b355199727627d07ae34a4e2846d67, matching Rust 1.99.1. Its [official standard-library copyright notices](RUST-STD-COPYRIGHT-library.html) and [MIT](RUST-STD-MIT.txt) and [Apache-2.0](RUST-STD-APACHE-2.0.txt) texts are retained conservatively. The standard library copyright file covers different targets and dependencies; not all are necessarily linked here. Build-only procedural macros and host/platform-only dependencies are not claimed bundled; their source packages retain their own licenses. Root MIT does not replace third-party notices. The [privacy-safe historical artifact](WASM-PRIVACY.md) preserves executable code.
