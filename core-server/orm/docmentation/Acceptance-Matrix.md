# Ma trận nghiệm thu DX Rust v1

Ngày: 16/11/2026. Trạng thái: kế hoạch kiểm thử, chưa có kết quả chạy. Mỗi test phải chỉ rõ requirement ID trong DX-Rust-V1-Requirements.md. PASS SQLite không được chuyển thành PASS MSSQL hoặc PostgreSQL.

## 1 Bộ conformance bắt buộc

| Nhóm | Ca kiểm thử tối thiểu | Backend phải đạt |
|---|---|---|
| Macro/model | Valid model; sai target/type/attribute; duplicate PK/cột; flatten; nullable; typed projection | Compile tests và metadata cho cả ba |
| Driver/codec | Bool, integer boundaries, Unicode, bytes, UUID, decimal chính xác, UTC/precision, NULL | MSSQL, PG, SQLite |
| CRUD | Generated ID, insert/default/unset, update/null/unchanged, delete, affected rows, CAS conflict | Cả ba |
| Query | Boolean precedence, bind, null, IN rỗng, joins/aliases, aggregate, count/paging, NULL ordering | Cả ba |
| Query composition DX1-037/038/039 | Composition select/projection/derived query tĩnh được build trước; clone/rẽ nhánh descriptor/slots không đổi base; aggregate/distinct/paging; tenant/bind scope; không I/O trước terminal | Cùng query và fixture trên MSSQL, PG, SQLite |
| Dynamic query DX1-080..085 | Chỉ output alias query BE; lineage nhiều bảng; typed operators; AND/OR/NOT; multi-sort; tenant/policy; limits; không mở model/field nguồn | Cùng request/corpus trên MSSQL, PG, SQLite |
| Query analysis và auto-group DX1-086..089 | Tables/AccessFields/OutputFields/lineage mọi clause; alias/self-join/derived query; policy fail closed; auto/explicit group semantics và count/paging | Cùng metadata logic và kết quả trên MSSQL, PG, SQLite |
| Bulk | Chia batch, giới hạn bind parameters, rollback, lỗi một dòng và kết quả committed | Cả ba |
| Contains | Hoa/thường ASCII và Unicode, NFC/NFD, dấu, `%`, `_`, `[`, backslash, NULL, keyword trắng/rỗng | Cùng corpus và tập kết quả trên cả ba |
| FTS tối thiểu | Token distinct AND qua nhiều field, normalization/tokenizer version, empty input, tenant filter | Cùng corpus trên cả ba; native rank ngoài scope |
| Tenant database | Hai tenant trùng PK/code, đổi pool, transaction không rò DB, pool lifecycle | MSSQL, PG, SQLite file/tenant |
| Tenant schema | Hai schema trùng tên bảng/PK, join/DDL/FK đúng schema, pool không rò context | MSSQL, PG; SQLite phải trả UnsupportedFeature |
| Tenant field | Select/count/detail/joins/relations/bulk/update/delete; tenant payload giả; unique/FK chéo tenant | Cả ba |
| Global/admin | Global table theo registry, cross-tenant chỉ qua API đặc quyền, thiếu context fail closed | Cả ba |
| Transaction | Commit, explicit rollback, error/cancel rollback, isolation capability, connection pinning | Cả ba |
| Lifecycle | Audit, ID/path atomic, move subtree, cycle, bulk event, post-commit, rollback/commit failure không phát event | Cả ba |
| Schema sync | Bảng mới; thêm nullable/default column; giữ dữ liệu; flatten field mới; sync hai lần không DDL thừa | Cả ba |
| Schema limits | NOT NULL không default, rename/drop/narrow, constraint không thêm an toàn được | Lỗi/plan đúng policy trên cả ba |
| Sync coordination | Hai host cùng apply, lỗi giữa DDL và resume, tenant mới/pending/failed/ready, không nhận traffic sớm | Cả ba theo topology tương ứng |
| Errors | Unique/FK/not-null, timeout/cancel, unavailable, unsupported, mapping, migration-required | Cùng nhóm lỗi logic trên cả ba |
| Backend switch | Cùng binary/model/service đổi config MSSQL -> PG -> SQLite trong mode portable | Cả ba, không sửa code nghiệp vụ |

## 2 Kịch bản mẫu bắt buộc để demo nghiệm thu

1. Đăng ký cùng model Employee có id, tenant key, code, name, audit và version. Tạo tenant A/B, dữ liệu có cùng code/PK logic để phát hiện lọt tenant.
2. Chạy schema sync, seed fixture có kiểm soát và query cùng tên tiếng Việt với hoa/thường, ký tự tổ hợp và ký tự wildcard nguyên văn.
3. Chạy tạo/sửa/xóa, stale version, unique conflict, join và paging/count; xác minh cùng dữ liệu logic và cùng loại lỗi trên ba DB.
4. Dừng host, thêm field nullable description vào model, build lại và chạy Additive; chứng minh cột mới có trên đúng target, dữ liệu cũ không mất, lần sync thứ hai không tạo thay đổi.
5. Tạo transaction lỗi sau insert/update; chứng minh rollback dữ liệu/audit/path và không có post-commit event. Commit thành công phát đúng event theo hợp đồng.
6. Chạy database mode trên ba backend, schema mode trên MSSQL/PG, field mode trên ba backend; mọi test tenant không được chỉ kiểm tra SELECT.
7. Demo chỉ đổi config backend, giữ nguyên source model/query. SQLite schema mode phải báo UnsupportedFeature, không tự đổi mode hoặc ghép tenant vào tên bảng.

## 3 Nghiệm thu query composition

- Tạo projection id/total = salary + bonus, rẽ hai nhánh filter/select khác nhau; thực thi cả hai và base để chứng minh plan không bị mutation chéo. Lặp với alias trùng ở nguồn/join và tham số khác nhau để phát hiện bind collision.
- Spy executor xác nhận build/clone/compose không I/O; mỗi terminal all/count/exists/stream thực hiện đúng hợp đồng. Không đếm query metadata của setup thành query nghiệp vụ. Không có bước fetch toàn bộ dữ liệu để filter/select ở Rust; kiểm chứng qua SQL plan/executor và fixture đủ phân biệt client-side fallback.
- Field projection sai tên/kiểu phải lỗi rõ ràng; NULL từ left join và arithmetic có NULL được bảo toàn. SQL snapshot chỉ là bằng chứng phụ, phải thực thi trên DB thật.
- So sánh kết quả cho select -> filter -> select, group -> aggregate -> filter, distinct -> query ngoài, order/page -> filter ngoài. Fixture phải có dòng khiến việc đổi thứ tự filter/paging hoặc tự thêm PK làm kết quả sai.
- Hai tenant có cùng PK và giá trị total: projection không chứa tenant_id vẫn không lộ dữ liệu. Ghép query hai tenant/connection khác nhau bị từ chối trước I/O; rollback và transaction snapshot không bị thoát scope.
- Chạy lại plan sau thay đổi DB phải đọc lại dữ liệu, trừ khi transaction isolation quy định snapshot. Không giả định hai terminal operations là một transaction hoặc một snapshot tự động.

## 4 Test architecture và báo cáo

- Query/macro unit tests không cần DB; dùng fake executor để kiểm tra DI và boundary.
- Integration tests chạy DB disposable với version/collation/options được ghi lại. SQLite vừa in-memory vừa file có FK bật và được xác minh; test concurrent write phải dùng file thật.
- Dùng một fixture/corpus mong đợi chung; không viết expected khác nhau để che khác biệt backend. Chuẩn hóa ID/time biểu diễn nếu cần nhưng không bỏ qua ý nghĩa dữ liệu.
- Mock driver hoặc snapshot không chứng minh cú pháp/DDL chạy đúng trên server thật. MSSQL/PG thiếu môi trường nghĩa là chưa nghiệm thu, không phải pass.
- Có API contract compile tests chứng minh service portable không import dialect và bản binary đa driver chọn backend bằng config.
- Chạy fmt, clippy, unit/compile/integration; sửa và chạy lại đến khi pass. Publish exact command, toolchain/MSRV, DB version, test count, skipped/failed và artifact liên quan.
- Ghi benchmark clean/incremental/release build và runtime bằng fixture cố định; không tự đặt SLO hay hứa nhanh hơn DX Go khi chưa đo.

## 5 Cổng phát hành

Release v1 chỉ được công bố khi bảng trên có bằng chứng thực tế và các mục chưa chốt tại đặc tả chính đã có quyết định. Mục không hỗ trợ phải được khóa bằng capability check trước khi query/DDL tạo tác động. Không phát hành với cam kết tuyệt đối cho SQL native, destructive schema changes hoặc tenant mode không tồn tại trên backend.

## 6 Nghiệm thu filter và sort động

- Query output descriptor resolve đúng alias mà không viết switch từng field; alias công thức giữ lineage của tất cả nguồn. Model/physical/Rust field không có trong output không được FE gọi trực tiếp; alias collision bị từ chối.
- Cùng request JSON cho kết quả/filter/sort/count/paging giống nhau trên ba backend, kể cả contains Unicode, NULL, decimal/date/UUID và projection tính toán. Nhiều sort có tie-breaker xác định.
- Input chọn model/table, source field dù tồn tại nhưng không có output alias, alias lạ/chưa public, operator sai kiểu, value mất precision, ngày lỗi, direction lạ và array IN quá lớn đều bị từ chối; xác minh không gửi business query tới DB và không bỏ điều kiện để trả toàn bộ bảng.
- Input chứa tên bảng/cột hoặc value kiểu SQL injection không thành SQL thực thi ngoài query dự kiến. Không dùng string concatenation cho identifier/SQL expression từ FE; giá trị luôn bind.
- OR/NOT/nested group không vượt tenant/policy; mọi request cố chọn model/bảng hoặc tự thêm join đều bị chặn. Filter/sort field nhạy cảm cần quyền tương ứng, không chỉ kiểm tra quyền SELECT model.
- Query động compose vào base query có tenant/predicate/projection/group/distinct/paging vẫn đúng semantics. Tên field đã rời projection scope bị từ chối; alias projection public được hỗ trợ không cần client-side evaluation.
- Payload quá lớn, AST quá sâu, quá nhiều predicate/sort, pageSize sai và timeout có lỗi có cấu trúc/giới hạn rõ ràng. Nếu có metadata endpoint, nó chỉ trả public descriptors được phép.

## 7 Nghiệm thu analyzer và auto group by

- So sánh canonical metadata cho typed/dynamic/composed query tương đương: source Tables, AccessFields theo purpose, OutputFields/type/nullability/lineage và group metadata. Analyze/preview không gửi business query.
- Field chỉ xuất hiện trong WHERE, JOIN ON, HAVING hoặc ORDER BY vẫn bị kiểm tra quyền; alias total và derived field resolve về đúng source fields. COUNT(*) không sinh field giả, wildcard expand có kiểm soát. Self-join giữ hai occurrence; nested CASE/function và parameter không bị đọc nhầm.
- Từ chối query dùng field thiếu quyền dù field không trả về; raw/native dependency không xác minh được fail closed. Test plan mutate sau authorize và hook thêm predicate để không dùng metadata/grant cũ. Metadata public không lộ internal schema/field bị cấm.
- Auto-group: department + SUM(salary); salary + SUM(bonus); group key là biểu thức; aggregate-only; literal/parameter cùng aggregate; NULL và nhóm trùng; expression key dedup. Fixture phải phát hiện group nhầm field WHERE/JOIN hoặc thêm khóa không cần thiết.
- Query nhiều tầng có group scope độc lập, aggregate -> filter -> select và sort/paging/count nhóm phải đúng. Explicit group không hợp lệ trả lỗi thay vì tự nới group. SQLite bare columns không được chấp nhận nếu MSSQL/PG sẽ lỗi hoặc kết quả không xác định.
- Nếu window/volatile/kiểu không group được chưa thuộc capability portable thì trả lỗi rõ ràng; không coi window là SUM làm giảm số dòng. Mọi tập tính năng hỗ trợ phải chạy cùng fixture trên cả ba backend.

## 8 AST/AST2 và custom backticks DX1-090 đến DX1-095

- Trích corpus/parser metadata Go với source hash và expected canonical AST trước khi port; ghi sai khác được phê duyệt cho lenient DDL/grammar native/formatter cố định.
- Quote profiles: backtick default/rỗng/một ký tự, cặp vuông, double quote/custom pair; doubled-close escape, Unicode identifier, khoảng trắng/từ khóa, dấu chấm trong quoted segment, literal/comment có dấu quote/chấm phẩy. Reject malformed/empty/unterminated và profile mơ hồ/ngoài capability.
- Parser instances chạy song song với quote config khác nhau không nhiễm state. ParseNext/SplitStatementToPieces nhận cùng quote context và không tách bên trong literal/comment/identifier.
- Cùng query khác input quote tạo metadata canonical tương đương; emit MSSQL/PG/SQLite quote từng segment đúng, không thay literal hoặc dùng formatter backtick cố định.
- Compile fixture query tĩnh không cần DB, kiểm tra metadata nguồn/lineage/group có trong generated plan; runtime không parse lại phần tĩnh. Đường runtime mặc định đọc artifact, không cần full AST; optional builder nếu có được nghiệm thu riêng. Runtime vẫn authorize principal/tenant và filter/sort alias trước business SQL.
- Công thức nhiều bảng/CASE/aggregate/derived/self-join giữ source occurrences và lineage; FE chỉ chọn alias, không chọn model/field gốc dù descriptor nguồn biết field đó. Test alias tổng thiếu quyền ở một nguồn phải bị từ chối.
- Parse lỗi/partial DDL/unknown native dependency không được thực thi hoặc cấp quyền. Có span diagnostics, token/depth/node bounds và fuzz không panic/hang. AST tests không thay MSSQL/PG/SQLite integration.

## 9 Build-first SQL artifact DX1-096 đến DX1-099

- Build query/model không cần server DB; artifact chứa SQL cho ba dialect, parameter layout, output mapping, Tables/AccessFields/OutputFields/lineage/group, slots và fingerprint cùng plan. Negative fixtures dùng cú pháp/capability không portable phải fail build rõ ràng.
- Instrument đường request xác nhận base SQL parse/analyze/auto-group count = 0, kể cả FE filter/sort nhiều tổ hợp. Dependency graph runtime mặc định không kéo parser/compiler full AST; tiny filter request tree/renderer vẫn được phép.
- Kiểm tra dialect chọn SQL artifact đúng; cùng value bind đúng ordinal/type khi ghép filter/in/sort/page và các parameter tên trùng. Không ghép SQL artifact với metadata khác query/version. Không cần sinh số tổ hợp SQL tăng theo mọi filter/sort.
- Alias công thức nhiều bảng, group/distinct/paging và ORDER BY trong derived MSSQL phải hợp lệ và đúng cùng kết quả trên ba DB. Data/count/exists có cùng tenant/policy/filter và semantics, không tự đếm trang thay total.
- Tenant/policy slots ràng buộc đúng từng source/left join/derived scope; query không xuất tenant column vẫn cô lập. Fake schema identifier/injection, absent tenant slot và fragment chưa đăng ký dependency đều bị từ chối; outer WHERE không thay được source enforcement.
- Compose query tĩnh và hai nhánh descriptor giữ base bất biến; thêm table/join/projection ngoài slot ở runtime bị từ chối hoặc chỉ qua optional advanced API tách biệt. Không parse lại base SQL để tìm vị trí chèn.
- Profile benchmark cold/warm runtime, binary size và clean/incremental compile time; báo kết quả thật, không khẳng định nhanh hơn trước khi đo. Query DB correctness vẫn kiểm tra DB thật, không suy từ SQL snapshot.


## Runtime syntax update - 2026-11-18

The user requested Go-style dx/syntax for runtime dynamic queries. Optional `dx` feature `syntax` now provides AST/DSL analysis and typed owned runtime plans through the shared compiler. Static macro SQL/meta generation remains preferred for known queries. See [Runtime-Syntax.md](Runtime-Syntax.md) for implemented syntax, API, limits and remaining Go-parity gaps; earlier build-only descriptions apply to the static/default path, not to this opt-in feature. This update is not full v1 or full Go-parity acceptance.
