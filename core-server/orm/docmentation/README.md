# Đặc tả DX Rust v1

Ngày: 16/11/2026. Trạng thái: đặc tả v1; code alpha và bằng chứng kiểm thử nằm trong [trạng thái triển khai](../IMPLEMENTATION-STATUS.md) và [báo cáo kiểm chứng](../VERIFICATION.md). Đặc tả không đồng nghĩa toàn bộ v1 đã hoàn thành.

DX Rust v1 là ORM độc lập DBMS, hỗ trợ Microsoft SQL Server, PostgreSQL và SQLite. MSSQL/PG là backend triển khai chính; SQLite phục vụ test nhanh và demo tại khách hàng. Code nghiệp vụ và model viết một lần, backend được chọn bằng cấu hình.

Đọc theo thứ tự:

1. [Yêu cầu v1](DX-Rust-V1-Requirements.md): phạm vi, hợp đồng đa DBMS, tenant, auto-sync, transaction và lifecycle.
2. [Khai báo ORM](ORM-Declaration.md): quyết định dùng struct, derive macro và helper attributes theo phong cách Rust.
3. [Ma trận nghiệm thu](Acceptance-Matrix.md): các ca phải đạt trên DB thật trước khi công bố hỗ trợ.
4. [AST Go và AST2](AST-Design-and-Go-Parity.md): compiler AST lúc build, custom backticks và lineage alias.
5. [Build sinh SQL và metadata](Build-Time-SQL-and-Metadata.md): kiến trúc ưu tiên, artifact và runtime không parse lại query gốc.

Quyết định đã chốt từ yêu cầu chủ dự án:

- Build compiler dùng AST/IR lấy Go sqlparser/sqlparser2/syntax làm chuẩn, có AST2 custom backticks; sinh sẵn SQL ba dialect cùng metadata. Runtime mặc định không cần full AST/parser của query gốc; quyền/tenant và alias slots xử lý runtime.
- Analyzer xuất bảng/field/lineage phục vụ quyền và auto GROUP BY như năng lực DX Go syntax; DX1-086 đến DX1-089.
- FE chỉ filter/sort theo output alias của query gốc do BE định nghĩa; giữ lineage nhiều bảng cho quyền, không cho chọn model/field nguồn; DX1-080 đến DX1-085.
- Query/composition tĩnh được build trước, plan tái sử dụng/rẽ nhánh qua immutable descriptor và slots; select tiếp trên projection không tải dữ liệu về RAM; DX1-037 đến DX1-039.
- Không cần giữ DSL chuỗi giống DX Go; ưu tiên API có kiểu dễ dùng với Rust.
- Khai báo bằng `struct` + `#[derive(DxModel)]` + `#[dx(...)]`.
- `contains()` mặc định không phân biệt chữ hoa/thường, tìm chuỗi con nguyên văn; không cần tên `contains_ignore_case()`.
- Không mặc định bỏ dấu tiếng Việt. Không dùng khác biệt collation mặc định của từng DB để quyết định kết quả.
- Hỗ trợ tenant kiểu database, schema và field trong phạm vi backend có khả năng tương ứng; SQLite không được giả vờ có schema tenant native.
- Thêm field vào model phải được schema synchronizer tự phát hiện và thêm cột phù hợp; không bắt DEV viết migration cho mỗi cột bổ sung an toàn.
- SQLite pass không thay thế MSSQL/PG pass. Cam kết portability chỉ áp dụng cho tập tính năng trung lập đã nghiệm thu.

Các quyết định chi tiết trong đặc tả là baseline đề xuất để triển khai v1. Chưa chốt crate driver, MSRV hoặc phiên bản server tối thiểu; phải ghi vào manifest tương thích trước khi phát hành. Không có kết quả benchmark hoặc runtime test nào được tuyên bố bởi bộ tài liệu này.

## Hướng dẫn triển khai đã có

- [Multi-tenant theo schema](Schema-Multitenancy.md): registry, tenant session, schema slots lúc build, sync và kiểm thử MSSQL/PG.


## Runtime syntax update - 2026-11-18

The user requested Go-style dx/syntax for runtime dynamic queries. Optional `dx` feature `syntax` now provides AST/DSL analysis and typed owned runtime plans through the shared compiler. Static macro SQL/meta generation remains preferred for known queries. See [Runtime-Syntax.md](Runtime-Syntax.md) for implemented syntax, API, limits and remaining Go-parity gaps; earlier build-only descriptions apply to the static/default path, not to this opt-in feature. This update is not full v1 or full Go-parity acceptance.
