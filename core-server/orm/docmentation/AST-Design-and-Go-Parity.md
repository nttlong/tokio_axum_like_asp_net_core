# Thiết kế AST DX Rust và đối chiếu AST DX Go

Ngày: 16/11/2026. Trạng thái: đặc tả trước khi port mã nguồn, theo xác nhận của chủ dự án. Chưa có parser/AST/compiler Rust được triển khai bởi tài liệu này.

## 1 Nguồn Go phải dùng làm chuẩn đối chiếu

| Thành phần | Source đã đọc | Vai trò và kết quả đối chiếu |
|---|---|---|
| Parser/AST thế hệ đầu | `D:/bk/gx/dx/sqlparser/ast.go` | `Parse(sql string)` tạo Statement; AST SQL làm nền |
| Parser/AST thế hệ hai | `D:/bk/gx/dx/sqlparser2/ast.go` | `Parse(sql, backticks)`; `ParseStrictDDL`, `ParseNext`, split statement; visitor/formatter |
| Lexer AST2 | `D:/bk/gx/dx/sqlparser2/token.go` | `NewStringTokenizer`/`NewTokenizer` nhận backticks; custom delimiter mở/đóng và escape |
| Formatter AST2 | `ast.go`, `tracked_buffer.go`, `parsed_query.go` trong sqlparser2 | Walker/format/bind support; helper Backtick vẫn emit dấu backtick cố định, không tự là output dialect |
| Phân tích DX | `D:/bk/gx/dx/syntax/readme.md` và implementation liên quan | Tables, AccessFields, OutputFields, alias resolution, expression lineage, AutoGroupBy/GroupByColumns |

Tên người dùng gọi AST2 được đối chiếu với package thực tế `sqlparser2`. Không nhầm AST SQL của parser với metadata nghiệp vụ/quyền do lớp syntax/resolver sinh. Port cần giữ cả hai năng lực và test sự tích hợp.

Các file parser có header Copyright 2017 Google Inc., Apache License 2.0. Khi port/derive code phải giữ attribution/license/NOTICE phù hợp và kiểm tra provenance dependency, không đổi nhãn thành mã hoàn toàn mới. Các dependency querypb/sqltypes cần rà soát; không copy mù Go protobuf/generated parser sang Rust hoặc kéo toàn bộ dependency không dùng. `sqlparser2/ast.go` hiện còn import dependency từ `dx/sqlparser/...`; phải ghi nhận thay vì giả định package hoàn toàn độc lập.

## 2 Quyết định AST chỉ phục vụ build mặc định

Ưu tiên [Build-Time-SQL-and-Metadata.md](Build-Time-SQL-and-Metadata.md). AST cần thiết cho compiler lúc build để xác định nguồn/field/lineage/group và emit SQL đa dialect; không cần giữ AST hoặc parser của query tĩnh trong executable. Không port nguyên cả Go parser chỉ để analyze SQL mỗi request.

```text
Build: query/model -> parser + AST + resolver -> SQL MSSQL/PG/SQLite + metadata
Runtime: CompiledQuery + bind values + alias filter/sort -> authorize + render slots -> DB
```

AST enum/struct Rust dùng chung trong macro/build compiler; runtime chỉ phụ thuộc crate descriptor/driver/renderer nhỏ. Node build tối thiểu gồm query/source/join/derived scope, expressions, projection alias, group/order/page và source spans. Source occurrences/lineage được resolve lúc build. Sau codegen có thể bỏ cây đó, chỉ giữ metadata và fragment recipes cần runtime. Visitor và immutable clone dùng cho compiler; không ép app phải có general-purpose query visitor runtime.

Custom quote parser thuộc build-time frontend. Query tĩnh có thể khai báo qua Rust token syntax hoặc SQL string/raw literal có profile; tất cả hạ về cùng IR compiler. Optional runtime compiler nếu có sau này phải tách feature, không trở thành dependency mặc định của v1.

## 3 Custom backticks theo AST2

Trong Go, backticks là cấu hình delimiter cho identifier, không nhất thiết chỉ ký tự dấu huyền. Hành vi source đã đối chiếu:

| Cấu hình Go | Ý nghĩa |
|---|---|
| Chuỗi rỗng | Chuẩn hóa thành hai dấu backtick |
| Một ký tự | Lặp ký tự đó làm cả mở và đóng |
| Chuỗi có nhiều ký tự | Scanner dùng byte đầu làm mở, byte cuối làm đóng; không có nghĩa mọi byte giữa đều là token delimiter |
| Mở bằng `[` | Scanner chọn `]` làm đóng khi nhận dạng identifier ở profile tương ứng |
| Dấu đóng xuất hiện hai lần | Decode thành một ký tự đóng nằm trong identifier |
| EOF trước khi đóng hoặc identifier rỗng | Lexical error |

Rust v1 phải cung cấp ParseOptions/IdentifierQuote tương đương, có profile mặc định backtick, cặp vuông `[]`, cặp double quote và custom pair. Có thể cung cấp adapter tên backticks để chuyển fixture Go, nhưng public API nên là delimiter pair được validate thay vì string mơ hồ.

Các yêu cầu bắt buộc:

1. Không hard-code dấu backtick trong lexer hoặc compiler. Quote input được cấu hình theo mỗi parser/macro invocation; không dùng global mutable quote mode.
2. Cùng cấu hình được truyền xuyên parse, parse-next, split-statements, nested query và lexical context; split chỉ tách dấu chấm phẩy ngoài string/comment/quoted identifier.
3. Hỗ trợ custom open/close khác nhau, identifier có Unicode/khoảng trắng/từ khóa/dấu chấm/dấu chấm phẩy và escape lặp dấu đóng. Tên decode được giữ chính xác, không tự lower-case, trim hoặc normalize Unicode làm đổi identifier.
4. Phân biệt identifier quote với string literal, comment, operator và bind marker. Profile mâu thuẫn/không hợp lệ phải bị từ chối rõ ràng. Không dùng replace chuỗi để đổi dấu quote trên toàn SQL, vì sẽ làm đổi literal/comment.
5. Baseline v1 bảo đảm delimiter ASCII đơn cho mỗi phía. Custom Unicode/multi-character delimiter chưa được hứa hỗ trợ; reject nếu ngoài phạm vi. Khác biệt với Go dùng byte đầu/cuối phải được ghi trong parity matrix, không âm thầm cắt chuỗi cấu hình.
6. Syntax macro dạng Rust token không tự nhận mọi dấu quote SQL. Đường parse SQL có custom delimiters phải nhận Rust string/raw string literal hoặc token representation được định nghĩa rõ; không dùng Rust backtick ngoài string rồi giả định rustc chấp nhận.
7. Identifier giữ provenance để diagnostic/format; semantic lookup dùng canonical segment và metadata DB. Quote style đầu vào không được ảnh hưởng quyền hoặc làm cùng alias trở thành field khác.

Ví dụ parse cùng query với cấu hình `[]`:

```sql
SELECT [e].[Lương cơ bản] + [b].[Tiền thưởng] AS [Tổng thu nhập]
FROM [Nhân viên] AS [e]
LEFT JOIN [Thưởng] AS [b] ON [e].[id] = [b].[employee_id]
```

Alias public là `Tổng thu nhập` đã bỏ wrapper; lineage vẫn có đủ hai field nguồn. FE chỉ gửi chính alias này, không gửi physical field `Lương cơ bản` hoặc tự thêm bảng. Các tên là ví dụ cần đăng ký mapping thật; parser chấp nhận tên không tự cho phép execute.

## 4 Quote đầu ra và dialect compiler

Parse quote configuration khác output dialect. AST decoded có thể emit identifier MSSQL bằng ngoặc vuông, PG bằng double quote và SQLite bằng double quote với escape phù hợp. Custom quote input không cho phép FE thay đổi dialect hoặc chèn SQL. Compiler quote từng segment, không bọc một lần cả `schema.table` hoặc `alias.field`.

Go AST2 helper Backtick vẫn cố định dấu backtick; không port nguyên helper đó làm formatter SQL portable. Formatter phục vụ debug/round-trip và dialect emitter phải có vai trò riêng. Các literal/parameters dùng encoder/bind đúng kiểu, không dùng identifier quoting thay parameter binding.

## 5 Build sinh cả SQL và metadata

Macro/build compiler parse, resolve types/model bindings, phân tích Tables/AccessFields/OutputFields/lineage/group và emit SQL cho ba dialect trước khi đóng gói executable. Parameter placeholders/layout, output mapping và slots được sinh cùng plan. Không cần kết nối DB khi build; syntax/type/capability được kiểm tra từ metadata và compiler contract, còn tính hợp lệ DB thực phải có integration test.

Runtime chọn template, validate/bind values, authorize principal/tenant và render filter/sort chỉ theo alias descriptors. Describe đọc dữ liệu đã sinh, không parse lại SQL. Tenant schema identifiers lấy từ registry và quote theo segment. Policy fragments phải có dependency/placement slots sẵn; không append SQL tùy ý rồi kỳ vọng metadata tĩnh vẫn đúng.

Query composition tĩnh được resolve khi build. Runtime reuse/branch dùng immutable compiled descriptor và các slot có giới hạn; thêm nguồn/join/projection tùy ý không thuộc đường bắt buộc v1. Advanced runtime compiler có thể là extension riêng nhưng không được che chi phí bằng lời hứa query đã compile sẵn.

## 6 Query gốc, alias và lineage nhiều bảng

FE không chọn model/bảng/field gốc hoặc tự viết công thức. BE đăng ký query/template và output aliases được phép thao tác. Input field có thể là tên public, nhưng bắt buộc resolve thành output alias trong scope của query đó, không phải model registry toàn hệ thống.

Ví dụ `total = e.salary + b.amount`:

```text
OutputField:
  alias: total
  type: Decimal
  nullable: phụ thuộc kiểu toán tử và left join
  source_fields:
    - occurrence: e, model: Employee, field: salary
    - occurrence: b, model: Bonus, field: amount
```

CASE/COALESCE/aggregate/function giữ hợp tập field thật của tất cả nhánh/argument có thể được dùng. Join/filter của query gốc vẫn có AccessFields riêng dù không xuất ra. Derived output tiếp tục truy ngược về nguồn gốc qua nhiều tầng; self-join giữ occurrence ngay cả khi cùng physical table. Không tự coi tổng từ left join non-null nếu không có COALESCE/hợp đồng tương ứng.

Filter alias tính toán/aggregate có thể cần bọc query gốc thành derived table. Giữ nguyên distinct/group/page scope; không đẩy filter ngoài vào trước LIMIT/TOP làm đổi tập dữ liệu. Tính toán group và dependency là chức năng của resolver/compiler, không do FE quyết định.

## 7 Auto group by

Thực hiện lúc build theo DX1-089: phát hiện aggregate thường và phần phụ thuộc row bên ngoài aggregate trong cùng scope, sinh group expressions hợp lệ; literal/parameter và field chỉ ở WHERE/JOIN không tự thành group key. Explicit group là authoritative. Không nhầm window function với aggregate làm co số dòng. Công bố AutoGroupBy/GroupExpressions để inspect, và kiểm thử cùng semantics trên ba backend.

## 8 Parity, kiểm thử và thứ tự port

Đầu tiên trích corpus từ Go parser/parser2/syntax; ghi source hash/commit và expected AST canonical/dependencies trước khi port. Go là oracle tham khảo, không phải mọi hành vi Go đều phải sao chép: lenient DDL, MySQL-only grammar, formatter quote cố định và lỗi lexer phải được phân loại rõ.

V1 ưu tiên SELECT/expression/visitor/format/alias/lineage/group trong build compiler cho ORM portable. Auto-sync DDL dùng schema AST trung lập; không bắt port mọi grammar DDL Go mới sync được schema. SQL DDL tùy ý parse chưa được hỗ trợ phải lỗi strict. Go Parse có đường trả partialDDL bỏ qua lỗi; Rust executable/authorization path không được nhận parse partial làm hợp lệ. Nếu cần inspect partial AST cho editor thì tách API non-executable rõ ràng.

Các cổng test bắt buộc:

- Custom quotes: mặc định/rỗng/một ký tự/cặp khác nhau, đóng lặp, Unicode tên, alias khoảng trắng, từ khóa, literal/comment có dấu quote và dấu chấm phẩy, malformed/empty/unterminated và concurrent parser options.
- Cùng query khác quote profile tạo cùng resolved AST/metadata; output dialect thay quote đúng từng segment và giữ nguyên literal/bind.
- Differential tests với corpus Go có expected parity và các sai khác đã phê duyệt; không dùng snapshot text SQL duy nhất để che khác AST.
- Artifact SQL/metadata cùng query ID/version/hash; runtime không parse/analyze/group lại SQL tĩnh. Nếu có optional runtime compiler, parity test riêng và không làm runtime mặc định phụ thuộc parser. FE alias-only không tạo dependency ngoài query.
- Công thức nhiều bảng, CASE/aggregate, derived projection, self-join, explicit/auto group, paging và phân quyền thiếu field ở mọi clause.
- Parser/analyzer có limit bytes/tokens/depth/node và diagnostic có span; malformed/fuzz input không panic/hang; input động không được làm compiler thực thi code.
- MSSQL/PG/SQLite integration chạy cùng query/expected result; test lexer/AST không thay thế test DB thật.

Tài liệu này chưa port mã nguồn, chưa thêm Cargo crate và chưa công bố kết quả Rust test. Mọi hình thức sử dụng source Go khi port phải giữ đúng license/provenance.


## Runtime syntax update - 2026-11-18

The user requested Go-style dx/syntax for runtime dynamic queries. Optional `dx` feature `syntax` now provides AST/DSL analysis and typed owned runtime plans through the shared compiler. Static macro SQL/meta generation remains preferred for known queries. See [Runtime-Syntax.md](Runtime-Syntax.md) for implemented syntax, API, limits and remaining Go-parity gaps; earlier build-only descriptions apply to the static/default path, not to this opt-in feature. This update is not full v1 or full Go-parity acceptance.
