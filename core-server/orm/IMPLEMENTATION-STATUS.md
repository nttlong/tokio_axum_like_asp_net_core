# Implementation status

DX Rust 0.1.0-alpha.1, 2026-11-16. This is a first executable slice of the specification, not an assertion that all 64 requirement IDs are complete.

| Area | Implemented | Remaining before v1 |
|---|---|---|
| Workspace/compiler boundary | Four crates, procedural macros build-only; shared compiler opt-in for runtime syntax; parser-free core/alias renderer | Binary/dependency audit automation and stable public API freeze |
| Model derive | Struct/table/column/PK/generated/tenant/version/length, integer/text/bool/bytes/Option, record codec; const column/type validation | Flatten/embedded audit base, UUID/decimal/date/time, indexes/FK/default attributes and richer errors |
| Query compiler | SELECT direct/derived sources, inner/left/right/full joins, arithmetic/comparisons, Boolean conditions, parameters, CASE, SUM/COUNT/MIN/MAX/COALESCE/ISNULL/IF, distinct, auto/explicit group | Portable AVG/decimal, general function set, wildcard expansion, richer source spans and full parity corpus |
| Build artifact | SQL for three dialects, source tables/access-purpose/output lineage and parameters/fingerprint and artifact version 2 with precompiled schema fragments | Stable artifact compatibility policy, explicit operator exposure policy and complete count/exists variants |
| Dynamic query | Output-alias predicates/Boolean groups, multi-sort, explicit NULLS LAST, bounded paging/filter depth/IN/sort, unique output proof for paging, binding and policy checks | Full parameter-byte limits, public metadata endpoint policy |
| Text | Portable normalized direct-column contains, Rust-maintained shadow fields, Unicode/casefold and literal wildcard tests | Normalized computed/derived/grouped text projections, backfill workflow, index selection/performance and FTS |
| Tenant | Field mode at every compiled source including left join; schema registry/context, precompiled source slots, tenant sessions, schema-qualified reads/writes/sync and cross-tenant/dialect command checks on PG/MSSQL | Database registry/pool ownership and binding validation, shared/global table exceptions, global/admin capability model and composite tenant FK/index rules |
| Schema | Additive create/nullable columns and idempotence on SQLite, PG, MSSQL; transaction locks; schema provisioning and per-schema metadata/DDL; plan and unsafe-change rejection | Full unique/FK/type/length/identity diffing, defaults/backfill, durable journal/recovery and multi-tenant orchestration |
| Writes/transaction | Shared insert/update/delete SQL, version predicate, real DB execution, rollback (including closure panic path) | Typed CRUD terminal APIs/conflict normalization, bulk chunking, audit/lifecycle/post-commit event registry, self-join PathId/move |
| Drivers | Bundled SQLite, real PG and MSSQL basic value codecs and query/execute | Async/public pool API, production TLS/options/timeouts/cancellation, structured driver constraint errors |
| Tests | Compiler, SQLite integration, macro compile-fail and real MSSQL/PG suite | Full conformance matrix, fuzz, race-equivalent concurrency coverage, MSRV/platform matrix and performance baselines |

Unsupported types/syntax/capabilities fail explicitly in the implemented paths. The specification files remain requirements, not evidence of an implemented feature. The alpha must not be used as a production replacement for Go GX/DX without completing the outstanding gates.

Boolean expression projection and native Boolean literal/predicate portability need additional dialect conformance coverage before v1.

Schema tenancy is verified on both servers; see [usage and isolation boundaries](docmentation/Schema-Multitenancy.md). The legacy Database context is still host-trusted only and is rejected by TenantSession pending real connection binding.

Runtime syntax added 2026-11-18: Go-style DSL frontend, immutable AST filters, named subsets, typed manual/model Catalog, owned compiled plan, shared three-dialect emission/policy/tenant renderer and explicit input budgets. This implements the common runtime pipeline, not the whole Go function/editor/SQL catalog. See [scope and parity](docmentation/Runtime-Syntax.md).
