# Multi-tenant theo schema

Ngày kiểm chứng: 16/11/2026. Trạng thái: đã triển khai và kiểm thử trên MSSQL và PostgreSQL trong bản alpha. Đây không phải cam kết đã hoàn thành toàn bộ DX Rust v1.

## Hợp đồng định tuyến

- Backend đăng ký ánh xạ `tenant_id -> schema` bằng `TenantRegistry`; tenant ID được lấy từ danh tính đã xác thực. Registry không phải một API cho FE chọn schema.
- `resolve()` từ chối tenant chưa đăng ký. Không fallback sang `public`, `dbo` hoặc schema của tenant trước đó.
- Schema là identifier ASCII chữ thường, bắt đầu bằng chữ, tối đa 63 byte, chỉ chứa chữ/số/underscore. Schema hệ thống, schema mặc định, tên không hợp lệ và ánh xạ trùng bị từ chối.
- `SchemaTenant` có dữ liệu private, không có constructor từ chuỗi tùy ý và không deserialize từ request. Chỉ registry backend tạo được context này.
- Kết nối server do backend cung cấp và cố định database đích. Mỗi truy vấn ghi rõ `schema.table`; không dùng `SET search_path`, đổi default schema hoặc `USE` để chuyển tenant.
- Mọi nguồn vật lý trong join, subquery/derived query được gắn cùng schema. Chưa hỗ trợ ngoại lệ bảng global hoặc join xuyên tenant/schema.
- Metadata `Tables`, `AccessFields`, `OutputFields` và lineage vẫn dùng tên bảng/field logic để quyết định quyền, không biến schema thành field do FE chọn.

## API sử dụng

Khai báo model bằng `DxModel` như bình thường. Query dùng schema không khai báo `tenant = "tenant_id"`; tùy chọn đó dành riêng cho field mode. Query đã đóng tenant field sẽ từ chối schema context.

```rust,ignore
use dx::*;

// Một lần khi backend nạp cấu hình tin cậy.
let mut registry = TenantRegistry::new();
registry.register_schema("customer-a", "tenant_customer_a")?;
registry.register_schema("customer-b", "tenant_customer_b")?;

// Trong request: lấy tenant ID từ auth middleware, không lấy tên schema từ FE.
let context = registry.resolve(authenticated_tenant_id)?;
let mut session = db.tenant(&context)?; // db: servers::Postgres hoặc servers::Mssql

// Provision/sync là thao tác backend có quyền DDL, không mở endpoint tự do cho FE.
session.sync::<Employee>()?;

let command = session.prepare(&EMPLOYEES, &[], &request, &permission_policy)?;
let rows = session.query(&command)?;

session.insert(&employee)?;
session.update(&employee, Some(expected_version))?;
session.delete(&employee)?;

session.transaction(|tx| {
    tx.insert(&first)?;
    tx.insert(&second)?;
    Ok(())
})?;
```

Đường sử dụng ứng dụng là `TenantSession`: context được giữ cố định, CRUD tự dùng context này. Session từ chối command của tenant khác, dialect khác và raw SQL không có scope. `query/execute/setup_batch` trực tiếp trên adapter và `Command::trusted_setup/scoped` là API backend có đặc quyền, không phải ranh giới sandbox đối với code Rust không tin cậy. Host vẫn phải áp dụng policy/quyền đối với truy vấn và write service. Không chuyển tenant session hoặc registry vào FE.

## Build trước, không phân tích SQL ở runtime

Artifact version 2 chứa cả SQL thông thường và các fragment SQL dành cho schema. Compiler đặt ranh giới fragment tại từng nguồn bảng vật lý, kể cả bên trong derived query. Runtime chỉ nối các fragment với schema đã xác thực và quote theo dialect. Không tìm/thay tên bảng trong chuỗi SQL và không parse lại SQL gốc; literal chứa tên bảng vẫn giữ nguyên. Cần rebuild query khi cập nhật compiler/macro/artifact.

Có thể chạy ví dụ không cần DB bằng `cargo run -p dx --example schema_routing`.

## Tự đồng bộ bảng

`sync_in::<M>(&context)` và `session.sync::<M>()` dùng cùng schema với query/CRUD. Schema được provision nếu thiếu; tạo schema và đồng bộ bảng nằm trong cùng transaction. PostgreSQL dùng advisory transaction lock; MSSQL dùng `sp_getapplock`, khóa schema trước rồi khóa bảng để tránh hai tác vụ tạo cùng namespace.

Đọc metadata luôn bằng tên bảng đã qualify. Thêm cột nullable và cột normalized liên quan chỉ áp dụng cho schema được chọn; chạy lại không sinh DDL. Chuyển kiểu/thêm cột bắt buộc vào bảng có dữ liệu vẫn yêu cầu migration rõ ràng theo hợp đồng additive hiện có. Lỗi trả về được rollback; không tự chuyển sang schema khác để tiếp tục.

Transaction lồng nhau và gọi sync trong transaction ứng dụng đang mở bị từ chối rõ ràng; savepoint chưa triển khai. Đây là API đồng bộ, connection thuộc host, chưa có pool production hoặc lịch chạy sync toàn bộ tenant.

## Kiểm chứng

Chạy suite gồm cả DB thật:

```shell
cargo test --workspace --all-features -- --include-ignored --test-threads=1
```

Suite schema tạo hai schema fixture riêng với tên `dxrt_<process>_<timestamp>_{a,b}`. Trong cùng connection, cả hai có cùng tên bảng và PK nhưng dữ liệu khác nhau. Kiểm tra join/derived query, contains, insert/update/delete, version conflict, rollback, đổi qua lại giữa session, từ chối command sai tenant/dialect và từ chối raw command. Thêm field ở A không làm B thay đổi; sync B vẫn phải tạo cột riêng. Fixture chỉ xóa đúng các bảng/schema của nó và không dùng CASCADE.

SQLite không có schema tenant native nên báo `Unsupported`; dùng field mode hoặc database/file riêng cho demo. Database tenant registry/pool và xác minh connection binding vẫn chưa hoàn thành; không dùng `TenantContext::Database` cũ làm bằng chứng đã cách ly database. Pool, quyền DB theo tenant, lifecycle/migration orchestration và kiểm thử tải/đồng thời vẫn là các hạng mục tiếp theo.
