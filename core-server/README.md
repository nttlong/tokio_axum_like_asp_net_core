# core-server: an ASP.NET Core-style backend framework for Rust

A reusable library on top of **Axum + Tokio + Serde**. Application code declares typed DTOs,
services and `async fn` handlers. The framework generates the Axum adapters, resolves
dependencies per request, and turns every error into an **RFC 9457 Problem Details** response.

```rust
#[route(path = "/search", methods = [GET, POST], inject = [UserService, RoleService])]
pub async fn search(
    input: SearchUserInput,
    user_service: Arc<UserService>,
    role_service: Arc<RoleService>,
) -> SearchUserOutput {
    let _ = role_service;
    user_service.search(input).await
}
```

## Workspace

| Path | What it is |
|---|---|
| `.` (root: `Cargo.toml`, `src/`, `tests/`) | `framework-core`, the library: server, routing, DI, extractors, Problem Details, auth hook. Re-exports the macro. |
| `crates/framework-macros` | The `#[route]` procedural macro (`syn`, `quote`, `proc-macro2`). |
| `crates/example-app` | Runnable sample API (`main.rs`) and the acceptance test suites (`tests/`). |
| `crates/benchmarks` | Raw Axum vs framework benchmark harness and `reports/`. |
| `prototype/` | The earlier `may_minihttp` experiment. Not part of the workspace: the spec forbids a separate HTTP engine. |

## Installation

Requirements: Rust **1.88 or newer** (edition 2024, let-chains). Tested with rustc 1.100 on
Windows 11 (MSVC toolchain).

Add the library to an application crate, pointing at this folder (the workspace root is the
`framework-core` package):

```sh
cargo add framework-core --path ../core-server
cargo add tokio --features full
cargo add serde --features derive
```

which results in:

```toml
[dependencies]
framework-core = { path = "../core-server" }        # or a git source
serde = { version = "1", features = ["derive"] }
tokio = { version = "1", features = ["full"] }
async-trait = "0.1"                                # only for async trait-object services
```

Run the example:

```sh
cargo run -p example-app            # HOST / PORT env vars override 0.0.0.0:8080
curl "http://localhost:8080/api/users/search?name=Long"
curl -X POST http://localhost:8080/api/users/search -H "Content-Type: application/json" -d "{\"name\":\"Long\"}"
# both: {"id":100,"name":"Long"}
```

Ctrl+C (or SIGTERM on Unix) shuts the server down gracefully: in-flight requests finish first.

## Declaring handlers

```rust
use framework_core::prelude::*;   // route, Server, Route, Injector, AppError, Created, NoContent, Arc, ...

#[route(path = "/{id}", methods = [GET], inject = [UserStore])]
pub async fn get_user(id: i64, store: Arc<UserStore>) -> Result<User, AppError> {
    store.get(id).ok_or_else(|| AppError::not_found(format!("User {id} does not exist.")))
}
```

`#[route(...)]` arguments:

| Argument | Required | Meaning |
|---|---|---|
| `path = "/..."` | yes | Starts with `/`. Parameters are whole segments, `{id}` or `{*rest}` (last segment only). |
| `methods = [...]` | yes | Any of `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, each at most once. `HEAD` is served automatically by `GET`. |
| `inject = [...]` | no | Types resolved from the request scope. Each needs exactly one `Arc<T>` parameter (`Arc<dyn T>` for trait objects), and every `Arc<T>` parameter must be listed. |
| `input = query \| json` | no | Overrides where the input DTO comes from. |

How parameters are bound:

- **Injected:** `Arc<T>` parameters whose `T` is listed in `inject`.
- **Path:** a parameter named like a `{segment}` gets that segment, parsed with `serde`. Argument order doesn't matter.
- **Input DTO:** at most one other parameter. `GET` and `DELETE` read it from the query string; `POST`, `PUT` and `PATCH` read it from a JSON body (`Content-Type: application/json` required).

Return types:

| Return | Response |
|---|---|
| `T: Serialize` | `200`, `application/json`, `T` as the body (no envelope) |
| `Created<T>` | `201`, JSON body |
| `NoContent` or `()` | `204`, no body, no `Content-Type` |
| `Result<one of the above, AppError>` | the success response or a Problem Details error |

What the macro generates: the original function **unchanged** (call it directly in tests) plus
`<name>_route() -> RouteHandler`. That function holds one Axum adapter per declared method;
every adapter calls the same original function. Handlers are ordinary `async fn`s: no
lifetimes, `Pin` or boxed futures. The generated futures must be `Send`, as Axum requires.

Invalid declarations are compile errors that point at the offending token. For example:
an unsupported method, a duplicate method, an `inject` entry without a parameter, an `Arc<T>`
parameter missing from `inject`, a path parameter without an argument, two input DTOs, a
non-`async` function, `:id` syntax, a path without a leading `/`, or an unknown argument.
See `tests/ui/*.stderr` for the exact messages.

## Server, route groups and router building

```rust
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut injector = Injector::new();
    injector.add_scoped::<UserService>(UserService::new);
    injector.add_singleton::<RoleService>(RoleService::new);

    let mut server = Server::new("0.0.0.0", 8080);
    server.use_injector(injector);
    let mut route = Route::new("/api/users");   // prefix; use "/" for none
    route.add_handler(search_route());
    server.add_route(route);
    server.run().await?;
    Ok(())
}
```

| API | Notes |
|---|---|
| `Server::new(host, port)` | Address used by `run()`. |
| `server.use_injector(injector)` | Dependency registrations. |
| `server.add_route(route)` / `route.add_handler(h)` | Explicit registration; no automatic discovery. Several handlers (or groups) may share a path with different methods. |
| `server.layer(l)` / `route.layer(l)` | Tower middleware for the whole app or one group. |
| `server.body_limit(bytes)` | Request body limit (default: Axum's 2 MiB). |
| `server.problem_docs(bool)` | Serve the problem-type docs under `/problems` (default on). |
| `server.shutdown_signal(fut)` | Custom graceful-shutdown trigger (default Ctrl+C / SIGTERM). |
| `server.build_router() -> Result<axum::Router, BuildError>` | Builds the complete pipeline **without binding a socket**. Use it with `tower::ServiceExt::oneshot` in tests. |
| `server.run().await` / `server.serve(listener).await` | Same pipeline, binds/uses a TCP listener, graceful shutdown. |

`build_router` reports configuration errors instead of panicking:

| `BuildError` | Cause |
|---|---|
| `DuplicateRoute` | Two handlers register the same method on the same full path (names both handlers). |
| `RouteConflict` | Conflicting patterns, e.g. `/users/{id}` vs `/users/{name}`, or a clash with `/problems`. |
| `InvalidPath` | A prefix not starting with `/`, or a prefix containing `{param}`. |
| `Dependency` | A singleton could not be created (missing registration, cycle, factory failure). Singletons are created at build time. |

## Dependency injection

One root `Container` per application (built from the `Injector`), and one `Scope` per request.

| Lifetime | Registration | Instances |
|---|---|---|
| Singleton | `add_singleton::<T>(T::new)`, `add_singleton_factory`, `add_instance(arc)` | One per container, created at router build. Concurrent first resolution runs the factory exactly once. |
| Scoped | `add_scoped::<T>(T::new)`, `add_scoped_factory` | One per request. Different requests get different instances. |
| Transient | `add_transient::<T>(T::new)`, `add_transient_factory` | A new instance on every resolution. |

Factories and constructor injection:

```rust
injector.add_scoped_factory::<OrderService>(|r| Ok(Arc::new(OrderService::new(r.get::<OrderRepo>()?))));
// Trait objects: register under `dyn Trait`
injector.add_scoped_factory::<dyn IUserService>(|r| {
    let service: Arc<dyn IUserService> = r.get::<UserService>()?;
    Ok(service)
});
// Tests: a later registration of the same type replaces the earlier one
injector.add_instance::<dyn IUserService>(Arc::new(MockUserService::new()));
```

Factories are synchronous constructors. Do async initialization, such as creating a database
pool, before registering, and register the result with `add_instance`.

**Failures are errors, not panics or hangs** (`DiError`):

| Variant | When |
|---|---|
| `Missing` | No registration for the type (names the requester). |
| `Cycle` | A dependency cycle; `path` lists it, e.g. `A -> B -> A`. |
| `ScopeRequired` | A scoped service resolved from the root, or from a singleton's factory (a singleton cannot capture a request-scoped service). |
| `Factory` | A factory returned an error (kept as `source`). |
| `FactoryPanicked` | A factory panicked. The panic is caught and does not unwind into the request. |

At request time, a DI failure becomes a generic `500` Problem Details response. The details
are logged with `tracing` and never sent to the client.

**Locking.** No lock is held across an `.await`. One container-wide lock serializes singleton
*construction* only (not resolution of existing singletons, and never business logic), so a
cycle between singletons on two threads cannot deadlock. The scope cache lock is held only
for a map lookup or insert.

### Arc and lifetime limitations

- Services are handed out as `Arc<T>`. A request scope and its scoped instances are dropped
  when the request **completes, fails or is cancelled** (the client disconnects, or a timeout
  drops the future).
- An `Arc` that **escapes** the request extends that instance's lifetime until its last owner
  drops it. Examples: storing it in a singleton or a static, or moving it into
  `tokio::spawn`. The framework does not and cannot shorten that.
  `example-app/tests/scope_lifecycle.rs` shows both behaviours.
- Handler inputs must be owned (`DeserializeOwned`), so borrowed DTOs such as `&str` fields
  are not supported. Services are shared by reference counting, never by borrowed lifetimes.
  The framework uses no `unsafe`, no `Box::leak` and no artificial lifetime extension.

## Mocking and direct unit tests

Depend on a trait object to make a handler mockable:

```rust
#[async_trait::async_trait]
pub trait IUserService: Send + Sync {
    async fn search(&self, input: SearchUserInput) -> SearchUserOutput;
}

#[route(path = "/search", methods = [GET, POST], inject = [IUserService])]
pub async fn search_mockable(input: SearchUserInput, user_service: Arc<dyn IUserService>) -> SearchUserOutput {
    user_service.search(input).await
}

#[tokio::test]
async fn test_search_direct() {
    let service = Arc::new(MockUserService::new());   // defined in the test suite
    let result = search_mockable(SearchUserInput { name: "Long".into() }, service).await;
    assert_eq!(result.id, 100);
}
```

No server, router or listener is involved. The cost of `async_trait`: each call through
`Arc<dyn IUserService>` is a dynamic dispatch plus one heap-allocated, boxed future. That's
negligible next to I/O, but measurable in tight loops. Use a concrete type in `inject` where
you don't need mocking.

## Middleware

```rust
server.layer(axum::middleware::from_fn(security_headers));        // whole application
admin.layer(AuthLayer::new("Bearer", |parts| /* AuthDecision */)); // one route group
```

Any Tower layer accepted by `axum::Router::layer` works. Later layers run first.
`framework_core::auth::AuthLayer` is a small hook for authentication: your check returns
`Allow`, `Unauthenticated` (`401` + `WWW-Authenticate`) or `Forbidden` (`403`), and the layer
short-circuits with Problem Details. Credential verification itself (tokens, identity
providers) is out of scope. Middleware can extract `framework_core::RequestScope` to resolve
the same scoped instances the handler will get.

## Problem Details (RFC 9457)

Every error response the framework produces is an RFC 9457 Problem Details object sent as the
**top-level JSON object** (no envelope) with `Content-Type: application/problem+json`. This
covers routing failures, extractor rejections, middleware rejections, DI failures and
`AppError`s.

```http
HTTP/1.1 400 Bad Request
Content-Type: application/problem+json

{"type":"/problems/validation-error","title":"Validation failed","status":400,
 "detail":"One or more input fields are invalid.","errors":{"name":["Name is required."]}}
```

- **Schema:** `type`, `title` and `status` are always present, and `status` equals the HTTP
  status. `detail` and `instance` are optional. `ProblemDetails::with_extension` refuses the
  five standard member names, so extensions can't conflict with them. When parsing, unknown
  members are kept as extensions, so consumers can ignore what they don't understand.
- **Types:** generic HTTP errors use `about:blank` with the status's reason phrase as `title`
  (e.g. `404` → `Not Found`). Framework problems use the stable URI references below, and the
  server serves a human-readable page at each one (`GET /problems/{slug}`, index at
  `/problems`). Clients never need to parse `detail` to know the problem type. Your own types
  can use absolute URIs: `ProblemDetails::new("https://api.example.com/problems/x", ...)`.
- **Central conversion:** handlers return `AppError` (`validation`, `bad_request`,
  `unauthorized`, `forbidden`, `not_found`, `conflict`, `internal`, or any `ProblemDetails`).
  Any `std::error::Error` converts with `?` into a generic `500`. Extractors map Axum
  rejections. The router fallback answers unknown paths. Finally, a pipeline step rewrites any
  other 4xx/5xx without a Problem Details body (such as Axum's empty 405, or plain text from
  third-party middleware) and **keeps its headers** (`Allow`, `WWW-Authenticate`, ...).
- **No body where HTTP forbids one:** `HEAD` responses, `204` and `304` are sent without a
  body.
- **Nothing sensitive:** `500` responses carry a generic `detail`. Internal errors (and
  DI/type names) are only logged. Path errors name the parameter, never its Rust type.

### Status mapping

| Status | Cause | `type` |
|---|---|---|
| 400 | Query string doesn't deserialize | `/problems/invalid-query` |
| 400 | Body isn't valid JSON | `/problems/malformed-json` |
| 400 | Application validation failed (`errors` extension) | `/problems/validation-error` |
| 400 | Path parameter doesn't parse | `/problems/invalid-path-parameter` |
| 400 | Body couldn't be read | `/problems/invalid-request-body` |
| 401 | Authentication required (auth middleware); `WWW-Authenticate` sent | `/problems/authentication-required` |
| 403 | Access denied (auth middleware) | `/problems/access-denied` |
| 404 | No route matches | `about:blank` |
| 404 | Application resource doesn't exist | `/problems/resource-not-found` |
| 405 | Method not allowed; `Allow` preserved | `about:blank` |
| 409 | Application conflict | `/problems/conflict` |
| 413 | Body exceeds the configured limit | `/problems/payload-too-large` |
| 415 | Missing or non-JSON `Content-Type` on a JSON endpoint | `/problems/unsupported-media-type` |
| 422 | Valid JSON that doesn't match the DTO | `/problems/incompatible-json` |
| 500 | Unexpected error or request-time DI failure | `about:blank` |

The 400-vs-422 split and the `errors` extension are this framework's own policies, not RFC
requirements. Failures before HTTP processing (TLS, malformed HTTP), disconnected clients, and
errors after the response headers are sent can't be turned into Problem Details.

### Documented problem types

| Type URI | Title | Status | Meaning | Extensions |
|---|---|---|---|---|
| `/problems/validation-error` | Validation failed | 400 | Well-formed request, but fields failed application validation. | `errors`: field name → array of messages |
| `/problems/invalid-query` | Invalid query string | 400 | Missing query parameters or values of the wrong shape. | none |
| `/problems/malformed-json` | Malformed JSON body | 400 | The body couldn't be parsed as JSON. | none |
| `/problems/invalid-path-parameter` | Invalid path parameter | 400 | A path parameter can't be converted to the expected type. | none |
| `/problems/invalid-request-body` | Unreadable request body | 400 | The body couldn't be read completely. | none |
| `/problems/authentication-required` | Authentication required | 401 | Missing or invalid credentials; see `WWW-Authenticate`. | none |
| `/problems/access-denied` | Access denied | 403 | Authenticated, but not permitted. | none |
| `/problems/resource-not-found` | Resource not found | 404 | The route exists; the addressed resource doesn't. | none |
| `/problems/conflict` | Conflict | 409 | Conflicts with the current state, e.g. a duplicate unique value. | none |
| `/problems/payload-too-large` | Request body too large | 413 | The body exceeds the configured limit. | none |
| `/problems/unsupported-media-type` | Unsupported media type | 415 | A JSON endpoint received no `application/json` content type. | none |
| `/problems/incompatible-json` | JSON body does not match the expected shape | 422 | Valid JSON with missing fields or wrong value types. | none |

## Testing

```sh
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

In-memory HTTP tests drive the **real production pipeline** (`build_router()` +
`tower::ServiceExt::oneshot`) with test dependencies. They don't use sockets, a network or a
database:

```rust
let app = example_app::build_server("127.0.0.1", 0, test_injector(mock)).build_router()?;
let response = app.oneshot(request).await?;
```

Where each acceptance criterion is covered:

| AC | Evidence |
|---|---|
| AC01 | `cargo build --workspace` and `cargo build --workspace --release` |
| AC02 | The three commands above |
| AC03 | `crates/example-app/src/main.rs`, `handlers.rs` (`#[route]` on every endpoint) |
| AC04 | `example-app/tests/http_routes.rs`: `get_and_post_call_the_same_handler`, `test_search_get`, `test_search_post` |
| AC05 | `http_routes.rs` (prefixes, path parameters, PUT/PATCH/DELETE, input overrides), `tests/routing_build.rs` (duplicates, conflicts) |
| AC06 | `example-app/tests/direct_handler.rs` |
| AC07 | `http_routes.rs`: `test_search_post`, `test_search_get` |
| AC08 | `example-app/tests/problem_details.rs` (every mapping, headers, HEAD, docs, no leaks), `src/problem.rs` unit tests |
| AC09–AC11 | `tests/di.rs` |
| AC10 (HTTP) | `example-app/tests/scope_lifecycle.rs` (success, error, cancellation, escaped `Arc`) |
| AC12 | `di.rs` (missing, cycles, factory errors and panics), `tests/compile_fail.rs` + `tests/ui/` |
| AC13 | `example-app/tests/concurrency.rs` |
| AC14 | `tests/source_policy.rs`; `#![forbid(unsafe_code)]` in every crate |
| AC15 | `example-app/tests/tcp_smoke.rs` (loopback, port 0, graceful shutdown with an in-flight request) |
| AC16 | This README |

## Benchmarks

```sh
cargo run -p benchmarks --release -- run                     # full matrix, writes crates/benchmarks/reports/report.md
cargo run -p benchmarks --release -- run --runs 1 --measure 1 --concurrency 1,100 --modes memory   # quick
```

The harness compares raw Axum and the framework on identical DTOs, payloads, service and
responses, in three separate modes: direct handler call, in-memory router (`oneshot`), and
HTTP/1.1 over loopback TCP against a separate server process. It records throughput,
p50/p95/p99 latency, CPU, peak RSS and error rate at concurrency 1/100/1000/2000, with warm-up
and three runs per cell. See [`crates/benchmarks/reports/report.md`](crates/benchmarks/reports/report.md)
for the latest results and environment. No performance threshold has been agreed; the numbers
are reported as measured.

Latest run (i7-12650H, 16 logical cores, Windows 11; medians of 3 runs, 0 errors in every
cell):

| Mode | Framework overhead vs raw Axum | What it measures |
|---|---|---|
| TCP HTTP/1.1 | −4% to +14% throughput; p50 within ±15% | What clients see. Network/HTTP cost dominates, so the difference is close to run-to-run noise. At c=1 the framework measured *faster* (−51%), which is noise, not a real gain. |
| In-memory router | +28% to +37% throughput; p50 2.3 → 3.2 µs at c=1 | About 1 µs of pipeline work per request: request-scope allocation, DI resolution, response finalization. |
| Direct handler | ±0% at c=1; +22% to +47% at c≥100 | The handler takes `Arc<T>` by value, so each call clones a shared `Arc`. Atomic reference-count contention across 16 threads costs ~0.4 µs; raw Axum's function takes `&T`. |

## Scope

Out of scope for this release: ORM, database drivers, distributed tracing, full authentication
providers, OpenAPI generation, automatic controller discovery and runtime reflection.
