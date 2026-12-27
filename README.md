# WinKit

Bộ tiện ích Windows bằng Rust và Slint, dùng tiếng Việt, chạy từ một tệp `winkit.exe`. Mã nguồn phát hành theo [GPL-3.0-only](LICENSE).

## Dùng thử Milestone 1

Nhấn **Ctrl + Alt + Space** để mở Quick Hub. Nhập `1250000` để đọc số tiền thành chữ hoặc dán văn bản VNI/TCVN3 để chuyển sang Unicode. Nếu đoạn chữ quá ngắn để nhận diện, chẳng hạn `Vieät`, nhấn **Tab** và chọn chuyển mã VNI để nhận `Việt`.

Dùng ↑ ↓ để chọn, **Tab** để xem hành động, **Enter** để thực hiện và **Esc** để quay lại. Trong **Plugin & Cài đặt**, bạn có thể đổi phím gọi nhanh, xem địa chỉ LAN và đổi giao diện sáng/tối.

Tìm tệp và lịch sử clipboard, Disk Radar và LAN Drop sẽ được triển khai ở các mốc sau. Bản này không tự thu thập clipboard, xóa tệp hay mở máy chủ LAN.

## Kiến trúc

| Crate | Vai trò |
| --- | --- |
| `winkit-core` | Hợp đồng plugin, tìm kiếm tiếng Việt, điều phối truy vấn, tác vụ và hủy |
| `winkit-win` | Win32, COM, phím tắt, clipboard, thông tin tệp, mạng và nguồn điện |
| `winkit-plugins` | VietText chỉ phụ thuộc vào lõi |
| `winkit-app` | Ghép plugin, hai cửa sổ Slint, khay hệ thống và vòng đời ứng dụng |

Xem [bản đồ module](CAPABILITY-MAP.md), [đặc tả lõi](SPEC-platform-core.md), [đặc tả Win32](SPEC-win-bridge.md) và [lộ trình](docs/ideas/winkit.md).

## Build trên Windows x64

Cần Rust 1.95 trở lên. Máy đã có Visual Studio C++ Build Tools thì build thẳng:

```powershell
.\scripts\build.ps1
```

Máy không có Visual Studio thì chạy thêm một lần script dưới đây. Script tải Rust 1.101.0 (`x86_64-pc-windows-gnullvm`) cùng LLVM-MinGW, kiểm tra SHA-256 rồi cài vào `.toolchain\` trong dự án, không đụng tới hệ thống.

```powershell
.\scripts\setup-gnullvm.ps1
.\scripts\build.ps1
```

`build.ps1` thay `dist\winkit.exe` bằng bản mới sau khi build thành công, rồi xóa `target\` và `.tmp\` để không chiếm ổ đĩa. Thêm `-KeepTarget` nếu muốn giữ lại cho lần build sau. Bản phát hành chính thức do GitHub Actions build cho `x86_64-pc-windows-msvc`.

## Kiểm thử

```powershell
. .\scripts\env.ps1
cargo test --workspace --all-targets
cargo test --workspace --doc
cargo test -p winkit-core --features serde --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
.\scripts\check-deps.ps1
cargo test -p winkit-app --test ui_shots -- --ignored
```

Test `ui_shots` dùng cửa sổ giả lập và lưu ảnh ở `.tmp/shots/`. Trước khi phát hành cần kiểm tra thủ công UniKey, EVKey và Windows Telex khi gõ nhanh, sửa giữa từ và chuyển DPI.

Chỉ chạy `cargo test -p winkit-win --tests -- --ignored --test-threads=1` trên máy thử cô lập. Các test này dùng clipboard, phím tắt và Thùng rác thật. Chưa bật xóa tệp trong giao diện.
