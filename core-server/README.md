# unvs

| Path | Crate | Use it as |
|---|---|---|
| `src` | `unvs` | the one dependency applications add |
| `web` | `unvs_web` | `unvs::web` — controllers, routing, request context, security, uploads, downloads ([docs](web/readme.md)) |
| `di` | `unvs_di` | `unvs::di` — the dependency-injection graph used by `unvs::web` |
| `macros` | `unvs_macros` | the attribute macros (`#[controller]`, `#[routes]`, `#[dto]`, ...) re-exported by `unvs::web` |
| `crates/example-app` | | a sample application built on `unvs::web` |
| `crates/benchmarks` | | routing and security dispatch benchmarks |

```text
cargo test --workspace
cargo run -p example-app -- serve
```
