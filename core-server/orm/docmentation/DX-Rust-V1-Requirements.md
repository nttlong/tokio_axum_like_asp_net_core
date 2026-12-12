# Yêu cầu DX Rust v1

Ngày: 16/11/2026. Trạng thái: đặc tả yêu cầu, chưa triển khai. Phạm vi là ORM/query/schema/tenant runtime cho Rust; không phải chuyển toàn bộ BX/WX/EX sang Rust trong v1.

## 1 Mục tiêu và cam kết portability

**DX1-001** DEV khai báo model và viết query nghiệp vụ một lần. Với tập tính năng portable v1, đổi cấu hình Microsoft SQL Server sang PostgreSQL hoặc SQLite phải chạy cùng code và cho cùng kết quả logic, cùng isolation tenant và cùng phân loại lỗi. Không yêu cầu DEV chèn SQL/dialect branch trong service.

**DX1-002** MSSQL và PostgreSQL là hai backend triển khai chính. SQLite hỗ trợ test và demo local trên máy khách hàng; không được bỏ kiểm tra quyền, FK, transaction, Unicode hoặc rowVersion vì là demo.

**DX1-003** Portability bao gồm model mapping, bind parameter, query, paging/count, transaction, generated ID, schema sync và error contract. Không hứa mọi tính năng riêng của mọi DBMS đều portable. API native phải tách rõ khỏi API portable và trả `UnsupportedFeature` có cấu trúc nếu backend không đáp ứng; không fallback âm thầm sang kết quả khác.

**DX1-004** Chọn backend lúc khởi động bằng cấu hình, không sửa model/service. Binary phân phối để chuyển backend bằng cấu hình phải chứa các driver tương ứng. Compile-time Cargo features có thể giảm binary riêng, nhưng bản chỉ có một driver không được quảng cáo đổi backend tự do.

## 2 Kiến trúc và macro

**DX1-010** Ưu tiên kiến trúc build-first: model/derive metadata; build-time parser/AST/resolver/compiler; generated SQL templates + query descriptors; runtime bind/alias-filter renderer/policy/tenant/driver; schema synchronizer và lifecycle. AST trung lập là công cụ nội bộ compiler, không bắt buộc đóng gói parser/analyzer/full query AST trong executable v1 mặc định. Driver/runtime không phụ thuộc ngược crate build compiler.

**DX1-011** Macro sinh mapping/typed columns/traits cho model và, với query tĩnh, SQL templates cho MSSQL/PG/SQLite kèm Tables, AccessFields, OutputFields, lineage, parameter layout, group và slot descriptors ngay lúc build. Compiler kiểm tra kiểu/scope bằng metadata được cung cấp, không kết nối DB, không chạy DDL và không cần server DB để build. Schema discovery/sync vẫn chạy runtime.

**DX1-012** Không cần giữ DSL chuỗi DX Go. Chọn cú pháp khai báo query thân thiện Rust nhưng toàn bộ cấu trúc query portable phải khả dụng cho macro/build compiler khi build. SQL tĩnh được sinh trước theo từng dialect, không biên dịch lại mỗi request. Runtime chỉ chọn artifact và render các slot động có giới hạn; không coi closure Fn tùy ý là expression tree. Tên API minh họa là dự kiến, chưa triển khai.

**DX1-013** Constructor/runtime nhận dependency tường minh; service có thể mock executor/clock/ID source. Không buộc DEV dùng DI container cụ thể. Không đưa connection global vào model. Host sở hữu pool, đóng worker/transaction/resource đúng vòng đời.

## 3 Model và mapping

**DX1-020** Dùng struct có derive/helper attributes, chi tiết tại [ORM-Declaration.md](ORM-Declaration.md). Macro phát lỗi compile có span cho field/type/attribute sai, field trùng cột, thiếu hoặc trùng PK, tenant key sai và embedded field xung đột.

**DX1-021** Hỗ trợ khóa đơn, khóa ghép, FK, index thường/unique, generated integer ID và khóa do ứng dụng cấp. Identity/sequence có thể có khoảng trống; không dùng `MAX(id)+1` hoặc hứa ID liên tục.

**DX1-022** Kiểu portable v1: boolean, signed integer, string Unicode, bytes, UUID, decimal có precision/scale, date và UTC timestamp có precision khai báo. `Option<T>` nghĩa là nullable. Đọc NULL vào T không nullable phải báo mapping error; không đổi thành zero/empty.

**DX1-023** Chốt giới hạn chung cho length, numeric range, timestamp precision và decimal trước phát hành; validation giống nhau trên cả ba backend. Không dùng f64 thay decimal chính xác. SQLite cần storage codec/validation rõ ràng để giữ decimal, UUID và timestamp; dynamic typing không được làm mất dữ liệu âm thầm.

**DX1-024** Mapping tên bảng/cột có quote identifier theo dialect. Tên schema/database/column từ runtime phải qua registry/allowlist, không được nối trực tiếp từ input người dùng. Database tag riêng của backend chỉ được phép trong namespace native rõ ràng.

**DX1-025** Dùng trait và composition cho AuditOrm/BaseOrm/BaseSelfJoinOrm; macro hỗ trợ flatten metadata có kiểm chứng. Đây là khả năng DX Rust cần xây, không giả định Rust hoặc ORM khác tự flatten struct. Schema vendor được ánh xạ đúng cột thật, không tự thêm audit/PK/tenant vào bảng ngoài.

## 4 Query portable và text

**DX1-030** V1 hỗ trợ select/projection/DTO, filter AND/OR/NOT, equality/range/IN/null, inner/left join, aliases, order nhiều cột, paging/count, distinct và aggregate count/sum/min/max/avg/group/having trong tập kiểu được công bố. Có thứ tự ổn định khi paging, bổ sung PK tie-breaker khi phù hợp. NULL ordering phải có hợp đồng tường minh, không theo mặc định khác nhau của DB.

**DX1-031** Parameter luôn bind đúng kiểu; không ghép giá trị vào SQL. Phải định nghĩa hành vi IN rỗng, filter rỗng, NULL và page/pageSize không hợp lệ. Ngày giờ của tập portable chỉ nhận phép toán có semantics đã được xác định và test chung; không đưa hàm riêng PG/MSSQL ra service.

**DX1-032** CRUD bao gồm insert và trả generated ID, update/delete có predicate và affected count, bulk có batching theo giới hạn tham số backend. Lệnh sửa/xóa không có predicate phải bị chặn, trừ API toàn bảng được đánh dấu tường minh và vẫn bị giới hạn tenant. Upsert chỉ thuộc portable khi có conflict target, atomicity và kết quả giống nhau đã kiểm chứng; không tự đưa SQL MERGE thành fallback mặc định.

**DX1-033** `contains(value)` mặc định là tìm chuỗi con nguyên văn không phân biệt hoa/thường. `%`, `_`, dấu ngoặc vuông và backslash là ký tự dữ liệu, không là wildcard. NULL không match; keyword rỗng hoặc chỉ whitespace bị từ chối bằng validation error. Không âm thầm trim keyword có nội dung. Phải có API case-sensitive tường minh cho nhu cầu khác.

**DX1-034** Kết quả Unicode phải giống nhau trên ba DB: dùng một chính sách chuẩn hóa/version Unicode được pin, ví dụ NFC và Unicode default case folding, xử lý thống nhất cả dữ liệu lẫn keyword. Không phân biệt hoa/thường không đồng nghĩa bỏ dấu; `Nguyễn` không bắt buộc match `Nguyen`. Phải kiểm thử Unicode ngoài ASCII, ký tự tổ hợp và case folding nhiều ký tự. Không dựa riêng vào SQLite LIKE mặc định, PG ILIKE hoặc collation mặc định MSSQL để cam kết tương đương.

**DX1-035** Dialect có thể dùng biểu thức DB tương đương đã test, hoặc normalized shadow columns do DX quản lý với so sánh xác định. Nếu chọn shadow columns, mọi đường ghi và backfill phải được bao phủ trước khi kích hoạt search; external writer cần integration riêng hoặc bị chặn khỏi hợp đồng đó. Bảo toàn dữ liệu gốc. Không tải toàn bộ bảng về Rust để lọc thay SQL. Index không được hứa luôn được dùng cho contains; phải kiểm tra execution plan.

**DX1-036** FTS khác substring search. V1 cần một contract tìm từ tối thiểu dùng chung: tập field text khai báo, normalization/tokenization cùng version, các token distinct kết hợp AND, mỗi token có thể xuất hiện trong bất kỳ field được chọn; không mặc định stemming hoặc bỏ dấu. Input rỗng phải bị từ chối. Phương án triển khai có thể là search index portable được cập nhật trong transaction, hoặc native backend đã chứng minh cùng tập kết quả. Không lấy LIKE làm bằng chứng FTS tương đương. Ranking, fuzzy, phrase/proximity và analyzer theo ngôn ngữ nằm ngoài contract portable v1, chỉ có qua capability/native API rõ ràng. Nếu FTS tối thiểu chưa đạt thì phải ghi nhận thiếu nghiệm thu, không báo v1 đã đủ.

**DX1-037** Query tĩnh có thể khai báo một lần rồi tái sử dụng/rẽ nhánh/select tiếp; các định nghĩa và composition tĩnh được compiler resolve và sinh artifact hoàn chỉnh khi build. Runtime clone/share descriptor bất biến, bind giá trị và tạo các nhánh filter/sort theo output alias độc lập; không clone dữ liệu DB. V1 không bắt buộc arbitrary runtime builder thêm nguồn/join/projection/aggregate mới. Composition loại đó là feature nâng cao tách riêng, không âm thầm fallback sang parse/recompile query tĩnh.

**DX1-038** Hỗ trợ select tiếp trên projection trước, kể cả field tính toán/alias, và dùng query đã tạo làm nguồn derived table cho query ngoài. Kiểu field, nullability, alias và parameter scope phải được bảo toàn. Compiler được flatten hoặc tạo subquery/CTE tùy dialect nếu giữ nguyên semantics; không được đơn giản thay SELECT cũ làm mất projection. Các tổ hợp đã công bố như select -> filter -> select, aggregate -> filter kết quả aggregate, distinct/paging -> query ngoài phải giữ đúng thứ tự logic, cardinality và scope. Không đẩy filter/paging qua ranh giới nếu làm đổi tập kết quả. Projection không có khóa unique không được tự thêm cột PK làm đổi distinct/group semantics; paging phải yêu cầu thứ tự đủ xác định hoặc báo lỗi rõ ràng.

**DX1-039** Khai báo/build/clone/bind/compose descriptor không gửi business query. Terminal all/first/count/exists/stream thực thi theo SQL artifact/variant được sinh và capability đã công bố. Thực thi lại đọc DB lại, không tự memoize hoặc mặc định cùng snapshot. Query phải giữ executor/tenant/transaction; từ chối ghép scope không tương thích. Build compiler quản lý alias/bind cho composition tĩnh; renderer quản lý bind/slot động nhưng không phân tích lại query gốc. Không client-side evaluation; cấu trúc không có artifact hoặc slot hỗ trợ phải bị từ chối, không nhận closure tùy ý rồi thử dịch SQL runtime.

## 4.1 Filter và sort động từ FE

**DX1-080** FE chỉ gửi filter/sort theo output alias của query gốc BE đã biên dịch. Không chọn model/bảng, thêm join/công thức hoặc source field ngoài projection. Endpoint chọn template chỉ khi được host allowlist/authorize. Dùng cùng bộ SQL artifact và alias descriptors cho typed binding và request FE; không yêu cầu runtime query AST toàn phần. Renderer của từng dialect chỉ dựng điều kiện/sort/paging trong slot được compiler khai báo.

**DX1-081** Macro sinh metadata model và descriptor query/output alias đã được BE công bố. Output descriptor có alias, logical type/nullability, biểu thức và lineage đầy đủ tới canonical bảng/field/occurrence nguồn. Alias có thể khác Rust/DB field; công thức nhiều bảng giữ tất cả nguồn, không chỉ tên output. BE quyết định output alias nào được filter/sort và quyền theo lineage; có metadata không đồng nghĩa được expose. Alias trùng/không resolve hoặc mơ hồ phải lỗi compile/plan validation. Không resolve input FE qua registry model toàn hệ thống để truy cập field không có trong output scope.

**DX1-082** Deserialize request thành cấu trúc filter giới hạn gồm AND/OR/NOT và predicate theo alias, operator/value; đây không phải SQL AST hay parser query tổng quát. Hỗ trợ eq/ne, range khi hợp lệ, in, is_null/is_not_null và contains theo kiểu output đã sinh. Validate nullable, date/time/UUID/decimal và giới hạn portable trước bind; không ép kiểu theo locale hoặc bỏ điều kiện sai. Decimal không mất precision; alias/operator/direction/value sai trả lỗi có path. Contains giữ DX1-033/034; không resolve field ngoài output descriptor.

**DX1-083** Danh sách sort hỗ trợ nhiều output alias và asc/desc, NULL policy và tie-breaker portable. Filter/sort chỉ trên alias tồn tại và được phép của query output hiện tại, kể cả alias tính toán khi được công bố. Dù biết field nguồn từ lineage, FE không được gọi field đó nếu không có output alias tương ứng. Không cho request thêm relation path, join, table/schema, SQL function hoặc expression. Bọc derived query khi cần để filter alias; giữ đúng group/distinct/paging và không đổi semantics của query gốc.

**DX1-084** Không nối tên hoặc giá trị từ FE vào SQL. Identifier được resolve qua metadata tin cậy và quote theo dialect, giá trị dùng bind parameter. Predicate quyền/tenant được BE áp dụng như ràng buộc bắt buộc bên ngoài cây filter người dùng: `(tenant_and_policy) AND (user_filter)`. OR/NOT, projection, nested query và count không được nới scope. Không cho request thay tenant/module/View/transaction/connection; lỗi bị từ chối trước business query và không lọt schema/field nhạy cảm qua diagnostic. Quyền filter/sort có thể khác quyền xem field và phải được policy chỉ định, không mặc định cho phép suy luận dữ liệu ẩn.

**DX1-085** Giới hạn payload, predicate count/depth, IN, số sort, pageSize và timeout trước execution. Runtime chỉ duyệt request filter nhỏ và render các fragments/bind dựa trên descriptor tin cậy, không parse SQL/query gốc, không tự tạo source/join/projection. Không client-side filter hoặc fallback bỏ điều kiện. Slot phải bảo toàn base predicate/tenant/group/distinct/paging. Metadata FE chỉ trả alias/type/operator/capability được phép, không lộ physical schema/lineage nội bộ.

## 4.2 Phân tích bảng và field cho quyền và tự group by

**DX1-086** Build compiler dùng AST/resolver để xuất sẵn Tables, AccessFields, OutputFields, lineage, AutoGroupBy và GroupByColumns/GroupExpressions cho query tĩnh. Describe/preview runtime đọc descriptor/SQL đã sinh, không scan/parse/analyze lại SQL. Runtime chỉ kiểm tra alias được FE dùng và quyền/tenant hiện hành, hợp dependency của các policy slots đã được khai báo. Optimizer không được xóa dependency cần phân quyền. Analyzer runtime cho arbitrary BE builder là feature tùy chọn, không phải yêu cầu đường mặc định v1.

**DX1-087** Tables ghi model/bảng nguồn thực, schema logic, từng source occurrence và alias để phân biệt self-join. AccessFields ghi canonical model/field, occurrence, vị trí sử dụng và đường lineage qua alias/projection/derived table; bao phủ SELECT, WHERE, JOIN ON, GROUP BY, HAVING, ORDER BY, aggregate arguments, CASE và expression lồng nhau. Field chỉ dùng để filter/sort/join dù không trả về vẫn là field được truy cập. OutputFields ghi tên/alias đầu ra, logical type/nullability, expression/aggregate classification và tập field nguồn; COUNT(*) ghi table/row dependency thay vì bịa field '*'. Wildcard phải được expand từ metadata trong scope, không bypass quyền. Parameter/literal không được nhận nhầm thành field. Field không resolve được hoặc biểu thức native không có dependency declaration đáng tin phải fail closed trong đường query phân quyền.

**DX1-088** Authorize mọi bảng/field và purpose dựa trên metadata artifact cùng descriptor slot đang dùng trước execution. Metadata build-time không là grant; tenant/quyền vẫn kiểm tra runtime. Policy thêm điều kiện chỉ qua slot/fragment đã có dependency descriptor tin cậy; thêm cấu trúc ngoài artifact phải rebuild hoặc dùng feature advanced được kiểm chứng riêng. Không authorize plan rồi cho mutate SQL/metadata; freeze executable command và bind nó với query ID/version/slot selection/scope đã kiểm tra. Không bỏ kiểm tra source lineage vì alias chỉ là output.

**DX1-089** Khi SELECT trong một query scope có aggregate thường và biểu thức phụ thuộc row không nằm trong aggregate, auto-group bật mặc định và suy ra tập group expressions tối thiểu hợp lệ từ phần phụ thuộc row ngoài aggregate. Ví dụ department_id + SUM(salary) group theo department_id; salary + SUM(bonus) group theo salary. Literal/parameter không tạo group key; field chỉ có trong WHERE/JOIN không tự thêm vào GROUP BY. Giữ nguyên cấu trúc biểu thức và semantics, deduplicate bằng AST canonical; không thao tác bằng chuỗi tên alias. Aggregate-only không thêm group key. Window function không tự được coi là aggregate làm co số dòng; expression không aggregate nhưng chứa window/volatile hoặc loại không group được phải validate hoặc báo unsupported rõ ràng. Mỗi derived query có group scope riêng; không gộp group keys của các scope vào nhau. Explicit group_by là authoritative, không âm thầm bổ sung group key làm đổi kết quả; validate projection/HAVING/ORDER theo cùng quy tắc portable và trả lỗi nếu không hợp lệ. Auto-group phải kiểm tra field quyền, NULL, count/paging sau grouping và cho cùng kết quả MSSQL/PG/SQLite, không dựa vào SQLite cho phép bare columns. GroupByColumns/GroupExpressions và cờ auto/explicit phải xuất trong metadata để inspect và nghiệm thu.

## 4.3 AST lúc build và AST2 custom backticks

**DX1-090** Cần AST nội bộ lúc build để parse/resolution/lineage/auto-group/dialect emission; không cần full AST runtime cho query tĩnh. Lấy Go sqlparser/sqlparser2/syntax làm nguồn parity để port phần cần thiết, không bắt port nguyên grammar/package hoặc nhúng Go qua FFI. SQL templates và metadata được sinh thành artifact theo [Build-Time-SQL-and-Metadata.md](Build-Time-SQL-and-Metadata.md). Nếu thêm runtime compiler sau này thì tách optional feature/crate và không đổi default path.

**DX1-091** Giữ khả năng custom backticks của AST2 thực tế tại dx/sqlparser2: lexer/parse/split nhận quote options theo invocation, hỗ trợ default backtick, cặp vuông, double quote và custom delimiter pair đã validate. Escape dấu đóng bằng lặp dấu đóng, giữ identifier Unicode/khoảng trắng/từ khóa và diagnostic span. Không dùng global mutable quote config hoặc string replace. Phân biệt identifier/string/comment/operator/bind, tách statement chỉ ngoài lexical context. Compatibility với Go byte đầu/cuối và các profile không hỗ trợ phải được công bố, không âm thầm parse khác.

**DX1-092** Input quote style độc lập output dialect: cùng AST emit identifier đúng MSSQL/PG/SQLite theo từng segment và escape, không giữ nguyên quote input hoặc port helper Backtick cố định làm output SQL. Macro SQL input phải dùng Rust literal/raw literal hoặc cú pháp Rust hợp lệ; không đòi compiler Rust nhận token backtick ngoài string. Parse không tự cấp quyền hoặc cho phép bảng ngoài registry.

**DX1-093** Query tĩnh sinh sẵn SQL cho ba dialect cùng metadata nguồn/output/lineage/group và parameter/slot layout lúc build. Runtime không parse/analyze/auto-group/lower lại query gốc; chỉ chọn dialect, authorize scope, bind và render slot. Cấu trúc query thay đổi cần build artifact mới; không quảng cáo tạo query tùy ý runtime như khả năng bắt buộc v1. Model bindings phải có sẵn cho generated code; macro không tự reflection mọi Rust type ở crate khác.

**DX1-094** AST/resolve phải giữ canonical identity và source occurrence, lineage qua CASE/function/aggregate/projection/derived query/self-join; FE chỉ dùng output alias của query gốc, quyền được kiểm tra trên mọi nguồn liên quan theo purpose. Strict validation không chấp nhận partial parse/unknown dependency làm query executable. Native escape hatch phải tách riêng và không bypass scope/quyền.

**DX1-095** Trước port lập parity corpus và source manifest có hash/commit cho Go parser/parser2/syntax, giữ Apache-2.0 attribution/provenance khi derive code. Test custom quote/escape/split/formatter, AST/metadata parity, macro-vs-builder, alias-only FE, auto-group và ba dialect. Go-only grammar/lenient DDL/formatter cố định hoặc lỗi cũ phải có quyết định parity/deviation rõ ràng. Có limit parser bytes/depth/nodes và fuzz malformed input; không tuyên bố port/test runtime Rust hoàn tất chỉ bằng tài liệu.

## 4.4 SQL và metadata sinh sẵn lúc build

**DX1-096** Mỗi query static sinh CompiledQuery có query ID/format version/fingerprint, SQL template/variants cho MSSQL/PG/SQLite, Parameters typed và ordinal layouts theo dialect, Tables/AccessFields/OutputFields với source lineage/purpose, group metadata, output shape/result mapping và slot descriptors. SQL và metadata phải được tạo từ cùng resolved plan và đóng gói cùng nhau, không ghép bản SQL với metadata khác version. Nếu tính năng không compile được portable cho backend bắt buộc thì báo lỗi build; không đợi khách đổi DB mới phát hiện, và không mở DB trong macro để kiểm tra.

**DX1-097** Slot động chỉ gồm bound values, alias filter tree/sort/paging trong scope công bố, tenant/policy fragments đã đăng ký dependency và identifier slots do registry BE cấp cho schema/database khi cần. Renderer dùng typed descriptors/token segments được sinh, không string replace SQL toàn cục hoặc chèn text từ FE. Quote identifier từng segment theo dialect; bind không dùng làm identifier. Tenant được áp dụng tại đúng source/join/derived scope đã biên dịch; không chỉ thêm outer WHERE lên query có thể đã mất tenant column. Empty optional slots có semantics deny/default đã khai báo, không làm rơi tenant/policy.

**DX1-098** Compiler sinh wrapper/layout/data-count variants hoặc fragment recipes cần thiết cho filter alias tính toán/aggregate và paging. Runtime không phải suy cấu trúc SQL gốc. Không cần sinh tất cả tổ hợp filter/sort thành SQL riêng: render theo descriptor giới hạn, bind offsets và Boolean precedence xác định. Giữ boundary group/distinct/page, NULL ordering, tie-breaker và sự hợp lệ ORDER BY trong derived query trên từng DB. Data/count dùng cùng filter/tenant/policy; count và exists không được đếm nhầm trang hoặc làm rơi quyền. Global query/order/limit không được đổi nghĩa do render slot.

**DX1-099** Bản runtime mặc định không kéo lexer/parser/resolver/full AST chỉ để chạy query tĩnh; build-only dependency và artifact inspection được kiểm chứng bằng dependency graph/binary build và instrumented tests. Sửa schema DB không tự đổi compiled query: cần sync/validate schema và build model/query mới nếu thay cấu trúc. Trace cho biết query ID/dialect/template/slot shape và giá trị đã redact; không tuyên bố đã hoàn toàn loại mọi cây dữ liệu runtime vì filter AND/OR/NOT vẫn cần cấu trúc nhỏ để validate/render. Acceptance phải chứng minh base SQL parse/analyze count bằng 0 trên request, artifact SQL/metadata đồng bộ và kết quả đúng trên ba DB thật.

## 5 Multi-tenant

**DX1-040** Có `TenantMode::Database`, `TenantMode::Schema`, `TenantMode::Field`. Tenant context tường minh, bất biến theo request/job/transaction và được host cấp từ identity đã xác thực. Không tin tenant key trong JSON/header như quyền truy cập. Thiếu context trên model tenant-owned phải fail closed. Truy vấn bảng global dùng API phân biệt rõ.

| Mode | MSSQL | PostgreSQL | SQLite |
|---|---|---|---|
| Database | Database riêng/tenant | Database riêng/tenant | File DB riêng/tenant |
| Schema | Schema riêng/tenant | Schema riêng/tenant | UnsupportedFeature, không giả lập ATTACH là schema native |
| Field | Chung bảng, tenant key bắt buộc | Chung bảng, tenant key bắt buộc | Chung bảng, tenant key bắt buộc |

**DX1-041** Database mode chọn pool bằng registry tenant đáng tin; giới hạn số pool, timeout, eviction và không đóng pool đang được transaction dùng. Không nhận DSN từ người dùng cuối. Schema mode qualify toàn bộ bảng, join, DDL, FK, metadata discovery và migration; nếu dùng session state phải pin/reset connection đúng cách, không rò scope qua pool. Không đổi schema global theo request.

**DX1-042** Field mode tự inject tenant vào select/count/exists/join/subquery/relation, update/delete/bulk, và tự gán tenant cho insert. PK lookup vẫn phải có tenant. Caller không được đổi tenant key bằng update. Unique/FK phải kèm tenant khi quan hệ nghiệp vụ là trong tenant, ngăn FK trỏ bản ghi tenant khác. Không đặt tenant predicate ở vị trí làm hỏng semantics left join.

**DX1-043** Raw SQL không tự an toàn chỉ vì nhận TenantDb. API raw phải tách biệt, có quyền/capability rõ ràng và đường kiểm chứng scope; field/schema mode mặc định từ chối raw không chứng minh được isolation. Không tự sửa SQL bằng thay chuỗi. Cross-tenant admin là API đặc quyền có audit, không phải flag tiện lợi trong query thường.

**DX1-044** Chuyển backend chỉ đổi cấu hình trong capability chung. Demo dùng Schema mode không tự chạy được trên SQLite; phải chọn mode được hỗ trợ hoặc kế hoạch chuyển tenant đã được phê duyệt. Thay tenant mode không phải thao tác đổi connection string và không tự di chuyển dữ liệu.

## 6 Auto-sync schema

**DX1-050** Phải có synchronizer đọc metadata từ model, so sánh schema live theo đúng tenant, lập plan và áp dụng thay đổi bổ sung. Ví dụ DB có id/name/code, model thêm `description: Option<String>` thì lần sync tiếp theo tự thêm cột, giữ nguyên dữ liệu và các cột cũ. Không bắt viết tay ALTER TABLE cho trường hợp này.

**DX1-051** Các chế độ cấu hình: Off, ValidateOnly, Additive. Additive có thể được host gọi tự động ở bước khởi động/provision trước khi nhận traffic. Không âm thầm chạy DDL lúc import crate hoặc giữa request CRUD. Mặc định đề xuất ValidateOnly cho production và Additive cho DEV/demo; host được chọn Additive trên production khi đã cấu hình tài khoản/quyền và concurrency policy phù hợp. Đây là điều chỉnh cho DX Rust, không tự thay quy định startup của các app Go hiện có.

**DX1-052** Tự tạo bảng, cột nullable, cột có default portable, index và FK trong phạm vi backend cho phép. Với bảng có dữ liệu, thêm NOT NULL phải có default/backfill hợp lệ; nếu không đủ điều kiện thì trả migration-required trước khi phát hành query dựa vào cột đó. Không chấp nhận chỉ in warning rồi tiếp tục như schema đã đồng bộ.

**DX1-053** Không tự drop bảng/cột, rename dựa trên đoán tên, thu hẹp kiểu/length, đổi nullability hoặc rebuild bảng có dữ liệu. Những thay đổi này phải xuất plan và migration tường minh có backup/recovery. Khi SQLite không thêm được constraint/index/FK bằng thao tác bổ sung an toàn, phải báo giới hạn/migration-required; không bỏ qua silently.

**DX1-054** Có dry-run/plan, validate và apply, journal/checksum/version kết quả. Sync lặp lại phải idempotent. Identifier, kiểu, default và nullable discovery phải canonical hóa trước so sánh. Model metadata khác nhưng tương đương kiểu vật lý không được tạo DDL lặp vô hạn.

**DX1-055** Sync nhiều instance phải có lock theo target DB/schema; chỉ một coordinator apply. Không hứa DDL transaction toàn bộ giống nhau giữa DBMS; có journal và resumability cho lỗi giữa chừng. Không nhận traffic cho tenant chưa sync xong. Tenant mới sync trước khi được active; tenant cũ có trạng thái pending/running/ready/failed, retry có giới hạn và không bỏ qua lỗi.

**DX1-056** Database/schema mode phải enumerate registry tenant và áp dụng plan từng target có giới hạn concurrency; Field mode sync bảng dùng chung một lần. Model global và tenant-owned phải tách registry. Không sync schema BioStarX/vendor nếu chưa được đăng ký là DX-owned và cho phép DDL.

## 7 Transaction, audit và model event

**DX1-060** Transaction phải giữ đúng connection, DB và tenant. CRUD/bulk trong transaction không được thoát ra pool ngoài. Commit/rollback, cancellation, conflict và affected-row semantics phải có test trên cả ba backend. Isolation/lock nâng cao phải công bố capability; SQLite không được giả có concurrency writer như server DB.

**DX1-061** Hook trước ghi có thể validate/gán audit và truyền lỗi để rollback. Event sau commit cho insert/update/delete chỉ phát khi commit thành công, không phát trên rollback/commit failure. Không mở goroutine/task không được host quản lý. Callback sau commit thất bại không được báo như DB đã rollback hoặc khiến service retry mutation đã thành công.

**DX1-062** Event bao phủ các đường ORM thực dùng, có thông tin model/action/tenant/key khi xác định được; bulk phải chỉ rõ tập key hoặc phạm vi. Raw SQL/external writer không tự có hook. Model hooks không tự là durable queue; nếu tích hợp hệ thống ngoài cần outbox riêng. Data cache không phải điều kiện bắt buộc v1; không đưa caching vào mục tiêu macro compilation.

**DX1-063** Audit server-managed: created immutable, modified cập nhật khi sửa nghiệp vụ. Compare-and-swap rowVersion phải nằm trong câu ghi nguyên tử. Tự liên kết dùng generated ID, ParentId và PathId với root `.ID.` và child `parent.PathId + ID + '.'`; insert/ID/path cùng transaction, move subtree kiểm tra cycle/scope và thay toàn bộ prefix nguyên tử. Không hoàn tất path bằng hook sau commit.

## 8 Lỗi, vận hành và chất lượng

**DX1-070** Chuẩn hóa lỗi driver thành các nhóm: config, validation/mapping, unsupported capability, not found khi API yêu cầu detail, unique/FK/not-null, concurrency conflict, timeout/cancel, connection và migration-required. Giữ source error cho log an toàn; không trả secret/SQL nhạy cảm qua API. Thư viện không tự quyết định HTTP hoặc dịch thông điệp nghiệp vụ.

**DX1-071** Có timeout/cancellation, TLS/config driver, pool bounds, SQLite FK verification, file/WAL/busy policy rõ ràng. Trace SQL template và timing theo tùy chọn; log parameter mặc định tắt/redact. Không chứa credential trong error hoặc telemetry.

**DX1-072** Macro có compile-pass/compile-fail tests; runtime có unit/DI fake và integration trên DB thật. Cùng corpus/conformance suite chạy cả ba backend. Không skip backend bị lỗi rồi tuyên bố pass. Chi tiết tại [Acceptance-Matrix.md](Acceptance-Matrix.md).

**DX1-073** Ghi baseline clean/incremental/release build time, code size và query/bulk latency với fixture cố định; chưa đặt SLO tùy ý. Kiểm chứng macro không nổ code theo tổ hợp field/query không cần thiết. Không dùng benchmark chỉ gặp lỗi thay cho đường CRUD thành công.

## 9 Phạm vi hoãn và quyết định trước phát hành

Không thuộc v1: driver MySQL/MariaDB/Oracle, DSL Go tương thích chuỗi, distributed transaction, di chuyển tenant tự động, destructive auto-migration, native FTS ranking đồng nhất, async lazy loading ngầm gây N+1, arbitrary runtime query compiler bắt buộc, hoặc toàn bộ thư viện BX/WX/EX.

Trước release phải chốt MSRV, Rust edition, runtime async, crate driver/license, phiên bản DB tối thiểu, Unicode/tokenizer version, codec decimal/time, kiểu tenant key và concurrency policy. Các mục chưa chốt không được biến thành mặc định khác nhau giữa driver.

## 10 Điều kiện hoàn tất v1

Tất cả yêu cầu bắt buộc và ca nghiệm thu portable đạt trên ba backend theo capability matrix; ba mode tenant đạt trên backend tương ứng; thay MSSQL sang PG bằng cấu hình chạy cùng app/query; demo SQLite giữ đúng dữ liệu logic; auto-sync thêm field giữ dữ liệu; không query chéo tenant; có hướng dẫn cấu hình, lỗi, migration và báo cáo test/build thực tế. Tài liệu này không chứng minh các điều kiện đó đã đạt.


## Runtime syntax update - 2026-11-18

The user requested Go-style dx/syntax for runtime dynamic queries. Optional `dx` feature `syntax` now provides AST/DSL analysis and typed owned runtime plans through the shared compiler. Static macro SQL/meta generation remains preferred for known queries. See [Runtime-Syntax.md](Runtime-Syntax.md) for implemented syntax, API, limits and remaining Go-parity gaps; earlier build-only descriptions apply to the static/default path, not to this opt-in feature. This update is not full v1 or full Go-parity acceptance.
