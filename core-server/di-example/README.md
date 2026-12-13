# di-example: học `unvs_commons` qua 10 bài

Chạy:

```
cargo run -p di-example --example lessons
```

Mỗi bài là một file trong `examples/lessons`, đọc theo thứ tự rồi so với output trên console. `src/main.rs` để bạn tự viết code.

| Bài | File | Học gì |
|---|---|---|
| 1 | `l1_injectable.rs` | `#[injectable]` tự sinh constructor từ field `Arc<T>`; `provide!` đăng ký theo thứ tự bất kỳ; mỗi type là singleton trong một graph; `#[no_inject]` cho field dùng `Default`; vẫn gọi `T::new(...)` bằng tay được |
| 2 | `l2_trait_binding.rs` | Phụ thuộc vào trait `Arc<dyn Mailer>`; `bind!(b, dyn Mailer => SmtpMailer)` |
| 3 | `l3_factory_and_instance.rs` | `instance(Arc::new(config))` cho giá trị có sẵn; `factory` dựng object từ dependency, trả `Err` để chặn startup |
| 4 | `l4_async_factory.rs` | `async_factory` cho việc khởi tạo cần `await` (gọi mạng, mở kết nối) |
| 5 | `l5_factory_of.rs` | `factory_of` + `Factory<T>`: mỗi lần `create()` ra object mới (transient), dùng chung các singleton |
| 6 | `l6_hooks.rs` | `on_start` chạy theo thứ tự phụ thuộc, `on_stop` chạy ngược lại khi `shutdown()`; `hook_timeout` |
| 7 | `l7_replace_for_tests.rs` | `replace` thay một dependency (mock, fake) mà không sửa code đăng ký gốc |
| 8 | `l8_errors.rs` | Lỗi được phát hiện lúc startup: thiếu provider, vòng lặp, đăng ký trùng, factory lỗi, `get` type không có |
| 9 | `l9_container_scope.rs` | `Container` đơn giản theo kiểu runtime; `scope()` tạo container con cho từng request |
| 10 | `l10_commons.rs` | `Config::load` + `config_section::<T>()` đưa config YAML vào DI; `use_memory_cache()` (`dyn Cache`), `use_memory_bus()` (`dyn MessageBus`) |

## Ý chính

- **Graph** (`GraphBuilder` → `build().await` → `Graph`): mọi thứ được dựng một lần lúc khởi động, theo thứ tự phụ thuộc. Lỗi cấu hình hiện ra ngay, không phải lúc đang chạy.
- **`validate()`** kiểm tra graph mà không dựng gì, trả về thứ tự dựng.
- **`get::<T>()`** trả `Arc<T>`: cùng một graph luôn trả cùng một instance.
- **Không ghi đè**: đăng ký trùng là lỗi; muốn thay thì dùng `replace`.
- `#[injectable(crate = unvs_commons)]` dùng khi phụ thuộc thẳng vào `unvs_commons`. Nếu dùng qua `unvs` thì chỉ cần `#[injectable]`.
- Tài liệu đầy đủ của package: [commons/readme.md](../commons/readme.md).

## Bài tập

1. Thêm `OrderService` phụ thuộc `UserService` và `dyn Mailer`, đăng ký rồi gọi thử.
2. Ở bài 3, đặt `pool_size: 0` và xem lỗi `ProviderFailed`.
3. Ở bài 6, cho một `on_start` trả `Err("boom".into())` và xem `build()` báo gì.
4. Ở bài 7, viết `#[tokio::test]` dùng `FixedClock` để kiểm tra `Report`.
