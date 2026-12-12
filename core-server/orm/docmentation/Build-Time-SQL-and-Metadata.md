# Build sinh SQL và metadata cho DX Rust v1

Ngày: 16/11/2026. Đây là kiến trúc ưu tiên thay thế cách hiểu phải phân tích query tĩnh ở runtime. Chưa triển khai code/compiler/runtime trong lần cập nhật này.

## 1 Quyết định có cần AST không

**Có AST/IR nội bộ lúc build; không cần full AST/parser/analyzer trong runtime mặc định.** AST giúp parse, resolve alias/type/scope, truy nguồn công thức, suy group và emit SQL ba dialect. Sau codegen có thể bỏ cây compiler, chỉ đóng gói SQL templates và descriptors cần thực thi. Không phải port nguyên toàn bộ package Go hoặc grammar DDL mới có thể đáp ứng.

Macro không thể phân tích closure Fn tùy ý hay tự xem mọi type cross-crate. Query phải là đầu vào compiler tĩnh có model bindings rõ. Runtime builder tổng quát là extension ngoài yêu cầu bắt buộc v1; không dùng nó để trì hoãn compile query mặc định đến request.

## 2 Artifact phải sinh cùng nhau

| Thành phần | Nội dung |
|---|---|
| Identity | Query ID, format/compiler/schema contract version, fingerprint plan |
| SQL variants | MSSQL, PostgreSQL, SQLite; data/count/exists/layout wrapper theo capability |
| Parameter descriptors | Tên/ID, logical type/nullability, source slot và placeholder/ordinal mapping từng dialect |
| Tables | Canonical model/table/schema binding và source occurrences/aliases |
| AccessFields | Canonical field, purpose và scope; kể cả field WHERE/JOIN không trả về |
| OutputFields | Alias public, logical type/nullability, biểu thức descriptor và lineage mọi bảng/field nguồn |
| Group metadata | Auto/explicit, group expressions được resolve lúc build |
| Result mapping | Ordinal/name -> output DTO/type; không suy lại từ SQL text |
| Dynamic slot descriptors | Value, alias filter/sort/paging, approved policy/tenant fragments và identifier slots đáng tin |

SQL và metadata phải sinh từ cùng resolved plan, không bảo trì hai nguồn độc lập. Fingerprint/version chống ghép nhầm artifact, không thay thế xác thực quyền. Không giữ full AST chỉ để mô tả một field output nếu descriptor phẳng/lineage graph đủ dùng.

## 3 Pipeline

```text
BUILD
model + query tĩnh + composition
 -> lexer/parser (custom quote khi input là SQL string)
 -> AST/IR + type/alias/tenant capability resolution
 -> lineage + auto-group + dialect compilation
 -> Rust constants/descriptors + SQL templates ba backend

RUNTIME
CompiledQuery + principal/tenant + values + FE alias filter/sort
 -> validate descriptor/alias/type/limits và policy
 -> chọn dialect + quote/bind/render approved slots
 -> freeze executable command + kiểm tra metadata quyền/scope cuối
 -> driver thực thi
```

Không có bước runtime parse lại SQL gốc để tìm bảng/field, group hoặc điểm chèn điều kiện. Describe/preview lấy SQL/metadata artifact và shape slot, không cần AST compiler. Không có DB I/O khi build; schema validate/sync và query integration vẫn chạy runtime/test.

## 4 Phần nào vẫn động

- Giá trị parameter và số phần tử IN: bind theo schema/type/limit và ordinal recipe.
- FE filter AND/OR/NOT và sort: chỉ alias output được phép, validate theo descriptor có sẵn. Tiny request tree là dữ liệu runtime hợp lệ, khác SQL AST tổng quát.
- Tenant database: thường chọn pool/connection, không rewrite SQL query.
- Tenant schema: render identifier slot từ registry tin cậy và quote từng segment; không thay chuỗi theo tên người dùng.
- Field tenant và row policy: compiler đặt slot ở đúng source/join scope, với dependencies được khai báo. Bỏ tenant column khỏi projection không được làm mất isolation.
- Paging và wrapper alias: dùng layout/fragment recipe/variants đã sinh để giữ group/distinct/page boundaries và tính hợp lệ SQL từng DB.

Tổ hợp filter có thể sinh SQL text khác ở runtime, nhưng không cần compile/analyze lại query gốc. Không sinh trước mọi tổ hợp thành hàng triệu templates; renderer chỉ thực hiện các operator/dialect recipes được công bố. Không cho FE chọn model, source field, join hoặc native SQL. Policy tùy ý ngoài slot không được giả là đã có metadata; cần build lại hoặc advanced feature riêng.

## 5 Ví dụ query nhiều bảng

Query tĩnh BE xuất name và total = Employee.salary + Bonus.amount. Build artifact lưu output total với type/nullability thực và lineage hai nguồn; đồng thời lưu join/filter dependency, group và SQL của ba dialect. FE filter total > value chỉ resolve descriptor total và bind value vào wrapper/slot đã sinh. Runtime authorize quyền filter/sort trên lineage nguồn mà không parse lại biểu thức salary + amount.

Tùy query, SQL cuối có thể bọc query gốc thành derived table; compiler quyết định trước ranh giới được bọc. Không đẩy predicate qua LIMIT/TOP, DISTINCT hoặc GROUP làm đổi nghĩa. COUNT dùng cùng scope/filter/policy của data theo hợp đồng total, không tự đếm current page. ORDER BY trong derived query phải tuân dialect; không bê nguyên template không hợp lệ từ PG sang MSSQL.

## 6 AST2 và provenance

Custom backticks được giữ trong build parser theo [AST-Design-and-Go-Parity.md](AST-Design-and-Go-Parity.md). Runtime không cần lexer chỉ để xử lý profile quote của input đã compile. Output quote là nhiệm vụ dialect emitter/identifier-slot renderer, không dùng lại helper Backtick cố định của Go. Source manifest giữ parity nguồn và license; chưa có code Rust được port bởi tài liệu.

## 7 Tiêu chí nghiệm thu

DX1-096..099 và ma trận nghiệm thu phải chứng minh cùng SQL/metadata plan, build không cần DB, runtime base-parse/analyze count bằng 0, runtime dependencies tách compiler, alias-only input, tenant mọi source, count/data parity và kết quả đúng MSSQL/PG/SQLite. Không chứng minh performance bằng suy luận; đo compile time, binary size và request latency với fixtures cố định.


## Runtime syntax update - 2026-11-18

The user requested Go-style dx/syntax for runtime dynamic queries. Optional `dx` feature `syntax` now provides AST/DSL analysis and typed owned runtime plans through the shared compiler. Static macro SQL/meta generation remains preferred for known queries. See [Runtime-Syntax.md](Runtime-Syntax.md) for implemented syntax, API, limits and remaining Go-parity gaps; earlier build-only descriptions apply to the static/default path, not to this opt-in feature. This update is not full v1 or full Go-parity acceptance.
