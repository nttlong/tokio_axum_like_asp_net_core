# Quy ước khai báo ORM DX Rust v1

Ngày: 16/11/2026. Quyết định thiết kế: Rust struct + derive macro + helper attributes. Đây là cách quen thuộc trong hệ sinh thái Rust, không phải khẳng định có số liệu thị phần cho một cú pháp cụ thể.

## 1 Căn cứ lựa chọn

[SeaORM entity format](https://www.sea-ql.org/SeaORM/docs/generate-entity/entity-format/) dùng struct, derive và attributes; [Diesel Getting Started](https://diesel.rs/guides/getting-started.html) cũng dùng derive trên struct cho mapping. DX chọn cùng phong cách để DEV không phải khai báo schema trong XML/YAML hoặc học DSL chuỗi riêng. Không yêu cầu tương thích trực tiếp với SeaORM/Diesel.

DX dùng tên miền `dx` cho attributes, macro `DxModel` cho model bảng và `DxEmbedded` cho nhóm field tái sử dụng. Macro cung cấp diagnostic có vị trí nguồn, sinh code có thể inspect và tài liệu rõ ràng. Các tên dưới đây là API dự kiến cần triển khai.

## 2 Ví dụ model

```rust,ignore
use dx::prelude::*;

#[derive(Clone, Debug, DxEmbedded)]
pub struct AuditFields {
    pub created_on: UtcTimestamp,
    pub created_by: Uuid,
    pub modified_on: Option<UtcTimestamp>,
    pub modified_by: Option<Uuid>,
}

#[derive(Clone, Debug, DxModel)]
#[dx(table = "employees")]
#[dx(index(name = "ux_employee_tenant_code", columns(tenant_id, code), unique))]
pub struct Employee {
    #[dx(primary_key, generated)]
    pub id: i64,

    #[dx(tenant_key)]
    pub tenant_id: Uuid,

    #[dx(length = 50)]
    pub code: String,

    #[dx(length = 200)]
    pub name: String,

    pub description: Option<String>,

    #[dx(version)]
    pub row_version: i64,

    #[dx(flatten)]
    pub audit: AuditFields,
}
```

Uuid/UtcTimestamp là logical types được prelude cung cấp hoặc re-export theo dependency đã chốt; không phải kiểu có sẵn trong standard library. Actor Uuid chỉ là ví dụ; hợp đồng identity thực phải khai báo đúng kiểu.

Model có tenant key dùng được với Field mode. Trong Database/Schema mode, tenant key vẫn là cột vật lý nếu được khai báo; runtime phải kiểm tra/gán tenant nhất quán, không âm thầm bỏ cột khi đổi mode. Model không có tenant key bị từ chối trong Field mode nếu không được đánh dấu global. Một model muốn chạy chung cả ba mode phải có metadata đáp ứng cả ba.

## 3 Quy tắc attributes và kiểu

| Khai báo dự kiến | Ý nghĩa | Kiểm tra bắt buộc |
|---|---|---|
| `#[derive(DxModel)]` | Struct ánh xạ bảng | Named fields; không nhận enum/union trong v1 |
| `#[dx(table = "...")]` | Tên bảng logic | Tên hợp lệ, không chứa SQL expression |
| `#[dx(column = "...")]` | Override tên cột | Không trùng cột sau flatten/rename |
| `#[dx(primary_key)]` | Thành phần PK | Có ít nhất một; nhiều field tạo composite PK |
| `#[dx(generated)]` | ID sinh bởi DB | Kiểu/chế độ khóa được cả ba dialect hỗ trợ |
| `#[dx(tenant_key)]` | Field bắt buộc cho Field mode | Duy nhất, non-null, kiểu tenant key được registry chấp nhận |
| `#[dx(global)]` trên model | Bảng toàn cục | Không tự mở cross-tenant quyền; không kết hợp tenant key mâu thuẫn |
| `#[dx(length = N)]` | Giới hạn text portable | N hợp lệ; semantics độ dài được chốt và validate thống nhất |
| `#[dx(precision = P, scale = S)]` | Decimal | 0 <= S <= P và nằm trong tập portable |
| `#[dx(default = ...)]` | Default logical | Literal/biểu thức portable có registry; không chấp nhận SQL tùy ý |
| `#[dx(version)]` | Optimistic concurrency | Non-null, integer version; CAS nguyên tử |
| `#[derive(DxEmbedded)]` + `#[dx(flatten)]` | Tái sử dụng nhóm field | Flatten metadata thật; phát hiện cycle/column collision; không sinh bảng riêng |
| `#[dx(index(...))]` | Index/unique nhiều field | Field tồn tại; tenant scoping đúng; tên ổn định |
| `#[dx(skip)]` | Field không lưu | Không được dùng như persistent column trong query |

`Option<T>` quyết định nullability. Không tạo thêm `nullable = true` có thể mâu thuẫn với Rust type. Table/column mặc định snake_case xác định và ổn định; dùng override khi map DB cũ. Không âm thầm pluralize theo ngôn ngữ.

Rust không có class inheritance. Dùng trait + composition để đáp ứng ý nghĩa BaseOrm; không ép DEV viết class giả hoặc sao chép audit cho mọi model. Flatten là chức năng DX phải thực hiện và kiểm thử, không phải annotation của Serde.

## 4 Dữ liệu ghi và dữ liệu đọc

Generated ID/default cần trạng thái Unset/Set riêng trong insert builder; không dùng số 0 làm sentinel. Update cần phân biệt Unchanged, Set(value) và SetNull; `Option<T>` đơn lẻ không diễn đạt đủ PATCH. Metadata model không có nghĩa toàn bộ field đều client-writable. ORM model tách DTO API; audit/tenant/version do server quản lý.

Typed query có thể được sinh theo ví dụ sau; cú pháp cuối phải được khóa bằng compile tests và tài liệu public trước release:

```rust,ignore
let rows = Employee::query(&tenant_db)
    .filter(Employee::name().contains(keyword))
    .order_by(Employee::id().asc())
    .page(1, 50)
    .all()
    .await?;
```

`contains()` luôn tuân theo text contract trong đặc tả chính. Query builder không được lộ `.ilike()` hoặc SQL Server collation trong code portable. Native expressions là API opt-in riêng.

## 5 Thêm field và auto-sync

DEV thêm `description: Option<String>` vào model rồi gọi sync Additive; DX tự tạo cột thiếu trên từng target hợp lệ. Không cần migration thủ công cho phép thêm cột an toàn đó. `#[dx(flatten)]` thêm field con cũng phải được phát hiện.

Khi thêm field non-null trên bảng có dữ liệu, phải có default/backfill hợp lệ. Rename/drop/change type không được suy đoán từ diff struct. Model chỉ mô tả schema mong muốn; macro không truy cập DB, không tự chạy DDL ở compile time.

## 6 Yêu cầu dành cho người hiện thực macro

- Tách crate proc-macro theo quy tắc Rust; re-export macro từ crate dx để consumer thường chỉ khai một dependency public.
- Dùng parser token/AST có cấu trúc, không dùng replace chuỗi để đọc Rust hoặc SQL.
- Kiểm tra namespace/argument/type/duplicate attributes và trả compile error có span dễ hiểu; không panic cho input người dùng sai.
- Generic support phải khai báo rõ; struct concrete là bắt buộc v1, generic model ngoài tập được hỗ trợ phải lỗi compile rõ ràng.
- Giữ nguyên field/doc comments/visibility của model; generated code không dựa vào import ngầm và hạn chế xung đột tên.
- Có compile-pass/fail tests và snapshot metadata/SQL cho cả ba dialect. Snapshot SQL không thay thế integration tests DB thật.

## 7 Tái sử dụng query và select trên projection

Theo DX1-037 đến DX1-039, query plan phải compose được như LINQ chưa thực thi. Ví dụ sau là pseudocode thiết kế, chưa phải API Rust đã triển khai; projection/field expression sẽ có cú pháp public và compile tests riêng:

```text
base = Employee.query(tenant_db)
    .select(id, total = salary + bonus)

high = base.clone().filter(total > min_total).select(id, total)
small = base.clone().filter(total <= min_total).select(total)

rows_a = high.all().await
rows_b = small.all().await
```

`total` là typed field của kết quả projection, không phải field mới của Employee. Cả hai nhánh chạy SQL trên DB; không collect query gốc vào Vec trước rồi dùng Iterator để lọc. Build compiler phải cung cấp scope và diagnostic cho field projection; composition tĩnh sinh artifact trước execution, runtime chỉ dùng descriptor/slots có sẵn. Ví dụ shape SQL cho nhánh high:

```sql
SELECT q.id, q.total
FROM (
    SELECT id, salary + bonus AS total
    FROM employees
    WHERE tenant_id = <bound_tenant>
) AS q
WHERE q.total > <bound_min_total>
```

SQL trên chỉ minh họa semantics: placeholder/quote cụ thể do dialect sinh; không copy thành raw SQL nghiệp vụ. Tenant predicate của nguồn vẫn bắt buộc dù projection bỏ tenant_id. Query không được chuyển executor/tenant khi clone hoặc compose. Query gốc dùng lại vẫn giữ nguyên projection và filter; clone plan không sao chép các bản ghi DB. Query aggregate/distinct/paged phải được bọc đúng ranh giới nếu flatten làm đổi kết quả. Terminal operations mới gửi query; thực thi lại không đồng nghĩa dùng kết quả cache.

## 8 Metadata cho filter và sort theo output alias

DX1-080 đến DX1-085 được chốt lại: BE định nghĩa query gốc và output scope; FE chỉ gửi alias đầu ra được phép. Metadata model vẫn do derive sinh, nhưng input FE phải resolve qua descriptor query output, không qua model registry mở. Macro query tĩnh tạo descriptor output và lineage sẵn lúc build; công thức nhiều bảng giữ tất cả field nguồn để runtime authorize.

Ví dụ query BE xuất name, total = Employee.salary + Bonus.amount. Request FE dự kiến:

```json
{
  "filter": { "field": "total", "operator": "gt", "value": "100.00" },
  "sort": [{ "field": "name", "direction": "asc" }],
  "page": 1,
  "pageSize": 50
}
```

Không có model/table hoặc tên salary/amount trong request. Decimal representation trên wire cần schema validation giữ precision; đây là ví dụ hợp đồng dự kiến, không phải API đã hiện thực. Lineage total -> Employee.salary, Bonus.amount dùng nội bộ kiểm tra quyền filter, không cho FE chọn các field gốc. Tenant/predicate query BE vẫn bắt buộc. Nếu cần, compiler bọc query gốc thành derived query để filter/sort alias mà không đẩy điều kiện qua group/distinct/page làm đổi kết quả.

## 9 Query analysis và auto group by

DX1-086 đến DX1-089 yêu cầu giữ năng lực phân tích metadata của DX Go syntax trong DX Rust mà không phụ thuộc cú pháp DSL cũ. Macro sinh mapping field/model; query tĩnh trong macro được phân tích lúc build để tạo plan và lineage sẵn. Runtime đọc SQL/metadata artifact đã sinh, không cần parser/analyzer lại query gốc; FE chỉ chọn alias và render slot của plan đã công bố.

Ví dụ query logic (pseudocode, không phải API đã hiện thực):

```text
query = Employee.query(tenant_db)
    .filter(Employee.status == "active")
    .select(department = Employee.department_id,
            total = sum(Employee.salary))
    .order_by(total.desc())

info = query.analyze()
authorize(info, principal)
rows = query.all().await
```

Metadata phải ghi ít nhất bảng Employee, các AccessFields status/department_id/salary cùng field tenant do scope bắt buộc thêm; OutputFields department và total; lineage total -> Employee.salary; AutoGroupBy = true; group expression Employee.department_id. Alias total trong ORDER BY resolve tới aggregate, không thành cột vật lý tên total. Query cuối vẫn phải authorize theo đúng plan; lời gọi authorize minh họa không cho phép sửa plan rồi dùng grant cũ.

SQL logic cần tương đương SELECT department_id, SUM(salary) ... WHERE ... GROUP BY department_id ORDER BY SUM(salary) DESC; quote/parameter/NULL ordering do dialect đảm nhiệm. Không group theo status chỉ vì status được dùng trong WHERE. Khi DEV khai explicit group_by, library validate thay vì tự thêm field làm thay đổi tập nhóm.

Metadata model/table/field phải là ID canonical và có source occurrence riêng. Tên public JSON, alias Rust/query và physical DB identifier là ba lớp mapping, không dùng lẫn để quyết định quyền. Output biểu thức có thể phụ thuộc nhiều field/bảng; descriptor không được rút gọn thành chỉ alias đầu ra.

## 10 Nguồn AST Go và AST2

[AST-Design-and-Go-Parity.md](AST-Design-and-Go-Parity.md) quy định đưa thiết kế sqlparser/sqlparser2/syntax vào DX Rust, đặc biệt custom backticks và tách input quote/output dialect. Đây là bước đặc tả; chưa tạo Cargo crate hoặc port code. Macro model thông thường vẫn dùng struct/derive/helper attributes; macro query SQL có custom delimiter cần nhận Rust string/raw string để hợp lệ với lexer Rust.

## 11 Artifact SQL và metadata

DX1-096 đến DX1-099 ưu tiên sinh SQL cho MSSQL/PG/SQLite cùng parameter layout, Tables, AccessFields, OutputFields và lineage ngay lúc build. AST là build-only implementation detail; crate runtime không cần parse SQL tĩnh. Query reuse/composition ở mục 7 được biên dịch trước khi đóng gói executable; request bind, filter/sort alias và tenant slots có descriptor riêng. Cú pháp runtime query minh họa không được hiểu là yêu cầu parser/compiler tổng quát lúc request. Xem [Build-Time-SQL-and-Metadata.md](Build-Time-SQL-and-Metadata.md).
