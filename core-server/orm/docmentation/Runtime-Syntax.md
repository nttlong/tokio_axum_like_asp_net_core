# AST runtime và DSL tương thích dx/syntax Go

Cập nhật 18/11/2026. Bật feature `syntax` của crate `dx` để phân tích truy vấn
động khi chạy. Module mới là `dx::syntax`; không phải port hoàn chỉnh toàn bộ
Go `dx/syntax`. Bảng phạm vi bên dưới là hợp đồng hiện tại.

## Hai đường biên dịch, một compiler

```text
dx_query! khi build ── SQL frontend ──┐
                                    ├─ AST/compiler chung ─ SQL MSSQL/PG/SQLite + metadata
dx::syntax khi chạy ─ DSL/SQL frontend┘
```

Macro vẫn sinh sẵn SQL/meta khi build; query tĩnh không tự parse lại khi chạy.
Parser runtime chỉ được thêm vào dependency target khi bật feature `syntax`.
`dx-core` vẫn không chứa lexer/parser. Artifact format 2 vẫn dùng schema slots.

AST runtime và compiled plan sở hữu String/Vec, có thể clone hoặc giữ trong Arc.
Không `Box::leak`, registry global hoặc chuỗi static giả cho từng query động.
Metadata core nay mượn dữ liệu theo lifetime; các macro static hiện có giữ nguyên
cách dùng. Command sở hữu query ID, SQL và values, nên vẫn dùng sau khi bỏ AST.

## Sử dụng

```toml
[dependencies]
dx = { path = "D:/bk/gx/rust/dx/crates/dx", features = ["syntax", "servers"] }
```

```rust,ignore
use dx::{AllowAll, Request, Value};
use dx::syntax::{analyze, Catalog, CompileOptions};

let mut catalog = Catalog::new();
catalog.register::<Employee>()?;

let ast = analyze(r#"
    source(employees e),
    fields(e.id, e.name),
    filter(e.salary > {{minimum}})
"#)?;

let compiled = ast.compile(
    "employee-report",
    &catalog,
    &CompileOptions::field_tenant("tenant_id"),
)?;

// Tenant context is resolved by the backend, never taken directly from FE.
let mut session = db.tenant(&verified_tenant)?;
let command = session.prepare_syntax(
    &compiled,
    &[("minimum", Value::I64(150))],
    &Request::default(),
    &AllowAll, // Demo only: real host supplies its authorization policy.
)?;
let rows = session.query(&command)?;
```

Trên SQLite có thể gọi `compiled.prepare(Dialect::Sqlite, bindings, context,
request, policy)` rồi `db.query(&command)` như query macro. Xem example
`runtime_syntax` để chạy mẫu không cần server DB.

Phân tích AST không cần kết nối DB và không cần đăng ký ORM. Để tạo plan thực
thi, host cung cấp Catalog: từ `DxModel` hoặc khai báo `ColumnDef` thủ công cho
bảng/view động. Không tự suy đoán kiểu/quyền của field lạ. Catalog được host
quản lý, không lấy schema/tenant flags do FE tự khai báo làm bằng chứng quyền.

## DSL và metadata

| Go dx/syntax | DX Rust syntax hiện tại |
|---|---|
| `source(users u)` / `source(users AS u)` | Có; alias hoặc tên nguồn mặc định |
| `fields(u.id,u.name AS name)` | Có; công thức bắt buộc alias |
| `fields_distinct(...)` | Có |
| Alias công thức được dùng lại trong fields/filter | Có, alias trước đó được bung về biểu thức gốc; có budget chống bùng nổ |
| `filter(...)` | Có, lặp filter kết hợp AND |
| Tự tách WHERE/HAVING | Có: tách AND ở mức ngoài; cả nhóm OR chứa aggregate giữ nguyên trong HAVING |
| Auto GROUP BY từ fields/HAVING | Có; explicit `group_by(...)`/`groupby(...)` được kiểm tra coverage |
| `source(a,b,left(b.a_id=a.id))` | Có: inner/left/right/full; mỗi join nối một nguồn mới vào graph |
| `source(a,left(b,b.a_id=a.id))` | Có |
| `source(a.id += b.a_id)` / `*=` / `=+` / `=*` / `=` | Có; giữ thứ tự nguồn trái/phải, chuẩn hóa điều kiện bằng nhau |
| Named `subsets(subsets(...) AS name)` | Có; có thể tham chiếu subset đã khai báo trước, inline thành derived source |
| `{{param}}`, `@param`, `:param` | Có; bind values, kiểm tra thiếu/trùng/sai kiểu; tenant param reserved |
| Comments `--`, `//`, `/*...*/` | Có, không làm đổi nội dung literal |
| Backticks, `[]`, Unicode alias và delimiter tùy chỉnh kiểu AST2 | Có qua `analyze_with_quotes`, escape bằng lặp ký tự đóng |
| SUM/COUNT/MIN/MAX/COALESCE/ISNULL/IF và CASE | Có; IF thành CASE, ISNULL thành COALESCE, COUNT(*) được phép |
| `Tables`, `AccessFields`, `OutputFields` | Có, cùng physical-source lineage và purpose như macro |
| FE filter/sort/paging | Chỉ alias đầu ra; sử dụng renderer/policy/binding chung với macro |

`compiled.tables()`, `access_fields()`, `output_fields()`, `auto_group()`,
`fingerprint()` và `sql(dialect)` phục vụ inspection. Alias công thức nhiều bảng
chứa toàn bộ source fields, kể cả source trong subset. Policy kiểm tra cả bảng,
projection, join, filter, grouping và source của alias FE lọc/sắp xếp.

`ast.to_sql(dialect)` chỉ inspection không kiểm quyền hay tự chọn tenant.
Đường thực thi chuẩn luôn đi qua compile(Catalog) và prepare(tenant,policy).
Không dùng trusted_setup để thực thi SQL do FE/user gửi.

`ast.filter("...")` trả AST mới, không sửa AST gốc. `analyze_sql(sql,quotes)`
nhận SELECT SQL động qua cùng AST/compiler; không chấp nhận trailing statements.
Đây là xử lý AST thực sự, không tìm/thay chuỗi để chèn tenant hoặc phân quyền.

## Tenant, type checking và giới hạn

- Field tenant: compile đánh dấu tenant key trên **mọi nguồn** và yêu cầu cùng
  kiểu non-null; prepare lấy giá trị tenant từ trusted context, không cho bind đè.
- Schema tenant: dùng TenantRegistry và schema fragments chung; qualify từng
  nguồn vật lý, giữ logical metadata. SQLite vẫn từ chối schema mode.
- Không phối field-bound plan với schema/global context. TenantSession tiếp tục
  từ chối command sai tenant/dialect hoặc raw SQL không scoped.
- Binding, phép toán, boolean, IF/COALESCE và parameter reuse được kiểm kiểu.
  Unknown field/table, type mismatch và syntax không hỗ trợ trả lỗi trước query.
- Input 64 KiB, runtime tối đa 4096 token, expression depth 64/budget 8192 node,
  subset depth 16, 256 outputs và 32 joins mỗi query. Core giữ giới hạn filter
  depth/node count, sort/IN/paging như trước. Catalog tối đa 128 bảng/512 cột/bảng.
- Các literal được lexer parse và emitter escape; giá trị runtime truyền bằng
  parameters. Query ID, SQL fingerprint và metadata không chứa binding secrets.

## Chưa tương đương toàn bộ Go

Chưa port DSL vars, UNION, editor source spans/UTF-16 mutation APIs, wildcard
expansion (`fields(*)`), decimal/AVG, aggregate DISTINCT/conditional đầy đủ,
DSL sort/take/skip (use bounded Request instead), date/time/statistical/string catalogs, FTS/highlight, native raw clauses hoặc
ToExecutableSQL inline values. `IN`/`IS NULL` trong DSL SQL expression chưa có;
FE Request vẫn có In/IsNull trên output alias. Không lặng lẽ bỏ qua tính năng.

Contains không phân biệt hoa/thường hiện đi qua FE Request `Contains` và
normalized projection giống macro. Chưa nhận hàm DSL `contains(...)`; không
fallback LOWER/ILIKE làm thay đổi hợp đồng Unicode. Function/type còn thiếu
sẽ được thêm theo acceptance matrix, không giả định đã có từ tên AST.

## Kiểm chứng

16 runtime regression tests, macro compile-fail và conformance suite cũ đều
được giữ. Server conformance hiện thực thi thêm DSL động có grouping/HAVING,
parameters, boolean, LEFT/RIGHT/FULL JOIN và field tenant trên PG/MSSQL thật.
Fixtures chỉ là bảng temporary của connection. Xem VERIFICATION.md để biết
lệnh và kết quả, không suy kiểm thử này thành full Go-parity acceptance.
