# Source provenance

The first Rust implementation is a handwritten, bounded compiler and runtime. It was designed against the behavior documented from Go GX/DX `sqlparser`, `sqlparser2` and `syntax`; it is not a mechanical port of their entire generated grammar.

The consulted Go SQL parser files carry Copyright 2017 Google Inc. and Apache License 2.0 headers. Keep those origins and licensing obligations when porting/deriving further source. The exact consulted source hashes are recorded in `docmentation/AST-Go-Source-Manifest.json`. No claim is made that every Go parser behavior is implemented.

Third-party Rust crates remain governed by their own licenses; Cargo.lock records the resolved dependencies. unicode-casefold and unicode-normalization versions are pinned there. The compiler and runtime use Rust-side Unicode normalization rather than assuming equivalent database lower/collation behavior.
