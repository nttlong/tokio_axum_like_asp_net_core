# Verification

Verified locally on 2026-11-16, Windows MSVC, Rust/Cargo 1.100.
These results apply to the alpha implementation, not to all v1 requirements.

| Gate | Result |
|---|---|
| `cargo test --workspace --all-features -- --include-ignored --test-threads=1` | Passed: 14 SQLite integration tests, 5 compiler tests, 5 schema-tenant tests (including 2 real-server tests), 2 existing real-server tests and the compile-fail harness |
| Compile-fail harness | All 4 expected diagnostics matched: missing primary key, unknown column, incompatible arithmetic types, trailing raw SQL |
| MSSQL real connection | Passed using user-provided test configuration; connection-local temporary fixtures |
| PostgreSQL real connection | Passed using user-provided test configuration; temporary fixtures |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | Passed |
| `cargo run -p dx --example quickstart` | Passed; returned the expected Vietnamese employee name and generated lineage |
| Runtime dependency inspection | `cargo tree -p dx-core --edges normal`: no dx-compiler or SQL parser; Rust derive tooling appears only through procedural macro dependencies |
| Credential scan | No test configuration passwords copied into owned workspace files; config remains external |

The same real-server suite covers joins, field tenant isolation, aggregate conversion, typed parameters, normalized Unicode substring filters, additive schema sync, model insert/update, stale version predicates and rollback. SQLite tests also cover output-alias restrictions, table/field policy checks, CASE lineage, derived query lineage, immutable request branches, unique paging proof and literal wildcard handling.

Server tests are ignored in ordinary offline test runs and must be enabled explicitly. This report includes an actual successful run with both servers enabled. There are no production load, cross-platform, race/fuzz or complete v1 acceptance results yet. Remaining capabilities and limitations are tracked in [IMPLEMENTATION-STATUS.md](IMPLEMENTATION-STATUS.md).

## Schema tenant verification, 2026-11-16

Both `real::postgres_schema_tenants` and `real::mssql_schema_tenants` passed against the supplied test servers. Same-PK fixtures are isolated by schema; joins and derived sources stay within the selected schema. Scoped commands cannot cross tenant/dialect or use unscoped raw SQL through TenantSession. CRUD/version checks, rollback, normalized contains and per-schema additive synchronization passed. Fixtures were cleaned up using exact table/schema names, without CASCADE. Offline registry/SQL-fragment/model-plan tests also passed. Database tenant connection binding and production pool/load/concurrency coverage remain unverified and unimplemented as noted in the status.


## Runtime AST / Go syntax - 2026-11-18

Implemented optional dx feature `syntax`: Go-style DSL/SQL analysis, owned AST,
typed model/manual Catalog, reusable compiled plan and common macro/runtime SQL
emitter for MSSQL/PostgreSQL/SQLite. Metadata exposes table/access/output alias
lineage, parameter types, grouping and fingerprint. Includes tenant/session policy
integration and borrowed core descriptors without leaked dynamic strings.

Validation commands (Windows Rust/Cargo 1.100):

- `python tools/cargo_task.py test -j 1 --workspace --all-features -- --include-ignored --test-threads=1`: PASS, 43 tests total, 0 failed/ignored. Includes 16 runtime tests, existing 4 negative compile fixtures inside one harness, SQLite and all 4 real server test functions.
- Real server conformance now additionally executes dynamic DSL grouping/HAVING,
  bound parameters, boolean and LEFT/RIGHT/FULL JOIN with field-tenant isolation.
  Uses only existing test config privately and connection-local temporary fixtures.
- `python tools/cargo_task.py clippy -j 1 --workspace --all-targets --all-features -- -D warnings`: PASS.
- `python tools/cargo_task.py fmt --all -- --check`: PASS.
- `python tools/cargo_task.py run -j 1 -p dx --features syntax --example runtime_syntax`: PASS; bound filter returned the expected employee in SQLite.
- Consumer `D:/icms/test-001/r-be`: `python tools/cargo_task.py check -j 1 --all-targets`: PASS with syntax feature off, preserving the existing macro integration.

Tests cover immutable AST reuse, formula lineage, custom quotes/comments, aliases,
named subsets, WHERE/HAVING split preserving OR, aggregate-only filters, GROUP BY
with bound expressions, nullable outer-derived aliases, FE alias restrictions,
type/parameter errors, tenant guards and bounded alias/input expansion.

An initial parallel build hit Windows paging-file error 1455; the complete run
passed using `-j 1`. Initial lifetime/import test API and Clippy layout issues were
fixed; no tests were disabled and compile-fail snapshots were not weakened.

This is the common dynamic-query pipeline, not complete Go dx/syntax function,
editor, UNION, wildcard, decimal or FTS parity. Read docmentation/Runtime-Syntax.md
for exact supported syntax and exclusions. No benchmark or production acceptance
claim is made. Static macro/default execution still does not parse base SQL.
