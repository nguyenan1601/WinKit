# WinKit

> **Nền tảng tiện ích hệ thống Windows mã nguồn mở, siêu nhẹ, lõi Rust + giao diện Slint.**

- **Tên dự án:** `WinKit`
- **Giấy phép (License):** `GPL-3.0-only` (mã nguồn mở, miễn phí hoàn toàn với `Slint`)
- **Mục tiêu:** Đồ án tốt nghiệp CNTT 2027 (1 sinh viên thực hiện trong 16 tuần, khóa tính năng ở tuần 12), phát hành bản portable cho người dùng thật trên Windows 10 (21H2+) & Windows 11 (`x86_64-pc-windows-msvc`), mã nguồn lưu tại `https://github.com/nguyenan1601/WinKit`
- **Định hướng kỹ thuật:** Lõi ứng dụng viết bằng **Rust (`>= 1.95`, edition 2024) + `Slint >= 1.19.1`** (không Electron, không WebView; có liên kết thư viện C `SQLite` khi lưu lịch sử cục bộ), dùng **`software renderer`** mặc định (cấm `Skia`), giao diện **đẹp, dễ dùng, tinh tế** (Windows 11 tối giản), tập trung vào hiệu năng đo đạc thực nghiệm và kiến trúc plug-in trong tiến trình.
- **Kỷ luật build tại workspace:** Toàn bộ thư mục build (`target/`, `dist/`) đặt gọn trong `G:\Workspace\test`; sau mỗi lần build phát hành app mới, xóa bản cũ trong `dist/` và dọn `target/` qua `scripts/build.ps1` để tránh tràn dung lượng ổ đĩa.

---

## Đặt vấn đề (Problem Statement)

Làm thế nào để xây dựng một nền tảng tiện ích hệ thống Windows mã nguồn mở, gọn nhẹ bằng **Rust + `Slint`** giúp người dùng Việt Nam (đặc biệt dân văn phòng, sinh viên và power user) giải quyết nhanh 3 nhu cầu thực tế thường ngày — **tìm file tiếng Việt không dấu & lịch sử clipboard**, **phân tích dung lượng thư mục & phát hiện file trùng lặp an toàn**, và **chia sẻ file gốc sang điện thoại/máy khác trong mạng LAN qua mã QR** — gói gọn trong 1 file `.exe` portable nhỏ gọn, không yêu cầu quyền Administrator mặc định?

---

## Hướng đi đề xuất (Recommended Direction)

Xây dựng `WinKit` theo **kiến trúc plug-in trong tiến trình theo mẫu microkernel** (*in-process plug-in architecture*): một lõi hợp đồng mỏng (`winkit-core`) định nghĩa kiểu dữ liệu, giao diện lệnh (`CommandProvider`), giao diện hành động (`ActionHandler`), và quản lý tác vụ nền (`JobManager`); còn các module tính năng hoàn toàn **không phụ thuộc chéo nhau** và được ghép lại tại `winkit-app`.

Thay vì ôm đồm nhiều công cụ rời rạc, P0 tập trung làm thật sắc **3 trụ cột liên thông qua Action Chaining (`Tab`)** + **1 plugin mẫu độc lập**:
- Tìm file tiếng Việt không dấu (xử lý chuẩn `đ`/`Đ`, `NFC`/`NFD`) qua popup phím tắt toàn cục -> nhấn `Tab` -> **mở mã QR tải file gốc qua điện thoại** hoặc **kiểm tra file trùng lặp trong thư mục**.
- Copy số tiền hoặc đoạn văn bản lỗi font `VNI`/`TCVN3` -> gọi plugin **`VietText`** ngay từ popup mà không cần sửa bất kỳ dòng code nào trong lõi.

---

## Ngân sách hiệu năng & Giả thuyết cần kiểm chứng bằng PoC

*(Tất cả chỉ tiêu dưới đây là mục tiêu thiết kế, bắt buộc đo kiểm thực tế ở PoC Tuần 1 trước khi công bố chính thức.)*

| Chỉ số | Mục tiêu thiết kế | Cách đo |
|---|---|---|
| RAM nền khi ẩn (chưa nạp chỉ mục lớn) | `Private Working Set < 40 MB` *(phấn đấu `< 30 MB`)* | Đo sau 60 giây ẩn xuống khay hệ thống, `software renderer` |
| RAM khi nạp chỉ mục 500.000 file | `Private Working Set < 100 MB` | Lưu compact (`parent_id + tên`) hoặc chỉ mục đĩa + cache hữu hạn |
| Độ trễ bật popup phím tắt | `p95 < 80 ms` | Đo từ `WM_HOTKEY` tới khung hình đầu tiên (60 Hz = 16,7 ms/frame) |
| Tìm kiếm tiếng Việt trên 500k tên file | `p95 < 25 ms` (cả lúc nghỉ lẫn đang quét nền) | Đo tách riêng có/không giới hạn worker nền |
| Tương tác biểu đồ/Treemap | Hover & zoom `p95 < 16,7 ms` | Tối đa `2.000` ô ở `1920x1080`, render `SharedPixelBuffer` |
| Kích thước binary `winkit.exe` | `< 20 MB` (bản portable) | Release `LTO + strip`, không `Skia`, đo tăng dần từng crate |

---

## Stack kỹ thuật dự kiến

| Lớp | Công nghệ | Vai trò & lưu ý |
|---|---|---|
| Giao diện Desktop | `Slint` (`>= 1.19.1`, `GPLv3`, `software renderer`) | 2 `Window` độc lập chung event loop + `SystemTrayIcon` có sẵn; cấm `Skia`; giữ state ở Rust |
| Tích hợp Windows | `windows-rs` | Global Hotkey (cho đổi phím vì `Alt+Space` dễ trùng PowerToys/Copilot), Clipboard Monitor, `IFileOperation` (Recycle Bin an toàn), liệt kê card mạng LAN |
| Bất đồng bộ & đa luồng | `tokio`, `rayon` | Runtime mạng/IO bất đồng bộ; thread pool riêng có giới hạn luồng cho quét & băm để không làm nghẽn tìm kiếm |
| Quét ổ & phát hiện trùng | `rayon` + `read_dir_entries` (`winkit-win`), `blake3` | Quét cây thư mục bỏ qua junction/OneDrive recall; lọc trùng 3 tầng (`size -> partial hash -> BLAKE3`) |
| Lưu trữ cục bộ | `rusqlite` (`SQLite`, liên kết thư viện C) | Lưu lịch sử Clipboard văn bản (opt-in) và/hoặc metadata chỉ mục |
| Truyền file LAN & QR | `hyper` (HTTP/1.1 streaming trên TCP), `qrcode` | 1 giao thức duy nhất cho P0 (hỗ trợ HTTP `Range` nối tiếp cho download); bỏ `QUIC`/`quinn` |
| Benchmark độc lập | `winkit-bench` (binary riêng) | Tách khỏi GUI `winkit.exe` để tránh vướng console subsystem và không làm phình file phát hành |

---

## Mô hình đe dọa & An toàn dữ liệu (Threat Model)

- **Dọn ổ đĩa & Thùng rác:** Chuyển file vào Recycle Bin **không giải phóng dung lượng ổ C ngay** cho đến khi người dùng làm trống Thùng rác. UI bắt buộc hiển thị rõ *"Đã chuyển X GB vào Thùng rác — dung lượng sẽ được giải phóng sau khi làm trống Thùng rác"* kèm nút mở Thùng rác. Dùng cơ chế phòng vệ **5 lớp** (`SafeTrash` với `IFileOperation` riêng từng tệp + `IFileOperationProgressSink` + kiểm tra `BitBucket` quota/drive + `FOF_NO_CONNECTED_ELEMENTS` + `FOF_WANTNUKEWARNING`, không bật `FOF_NOCONFIRMATION`) để từ chối xóa thay vì xóa vĩnh viễn âm thầm. Luôn giữ ít nhất 1 bản khi xử lý file trùng.
- **Dữ liệu `Zalo PC`:** Đường dẫn lưu dữ liệu Zalo khác nhau theo máy (ví dụ `%APPDATA%\ZaloData`) và người dùng có thể đổi sang ổ đĩa khác; xóa nhầm gây mất dữ liệu offline. Trong P0, preset `Zalo PC` **chỉ chạy chế độ chỉ đọc** (đo dung lượng, giải thích từng thư mục, mở thư mục hoặc hướng dẫn dùng mục *Quản lý dữ liệu* của Zalo). Tuyệt đối không tự động chọn xóa file nằm trong kho nội bộ Zalo.
- **HTTP LAN & QR cho điện thoại:** Trình duyệt di động không tin chứng chỉ tự ký, nên luồng QR dùng **HTTP không mã hóa trên mạng nội bộ** (tương tự cơ chế web của LocalSend). Do đó:
  - Chỉ khuyến nghị sử dụng trên **mạng LAN/Wi-Fi tin cậy**; UI hiển thị cảnh báo rõ trên mạng công cộng.
  - Phòng vệ tối thiểu: token ngẫu nhiên `>= 128 bit` hết hạn nhanh, chỉ lộ đúng file/phiên đang chia sẻ, xác nhận thủ công trên PC khi nhận file, kiểm tra `Host`, làm sạch tên file (`..`, tên thiết bị Windows như `CON`/`NUL`, ký tự `:`), giới hạn dung lượng.
- **Clipboard bảo mật:** Tắt theo mặc định hoặc cho opt-in rõ ràng, có nút tạm dừng và xóa sạch; tôn trọng định dạng loại trừ mật khẩu của Windows (`ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory`).

---

## Các giả định bắt buộc phải kiểm chứng ở PoC Tuần 1 (Cổng Go/No-Go)

- [ ] **IME tiếng Việt trên `Slint`:** Kiểm thử `UniKey`, `EVKey`, và bộ gõ Telex có sẵn của Windows (cả Telex & VNI, gõ nhanh, sửa giữa từ, khi danh sách kết quả đang cập nhật, chuyển focus và DPI). *Phương án dự phòng nếu lỗi không sửa được trong 2 ngày:* thử backend/ô nhập Win32 hoặc đánh giá lại toolkit trước khi vào Tuần 2.
- [ ] **Ngân sách RAM & kích thước `.exe`:** Build bản release `software renderer` + thêm từng dependency để có số đo thực tế. *Nếu vượt 40 MB ở trạng thái nghỉ:* điều chỉnh mục tiêu công bố theo số đo thật, không sa lầy tối ưu sớm.
- [ ] **QR LAN trên 3 mạng Wi-Fi thật (nhà, trường học, quán cà phê) & cả tài khoản Windows thường:** Kiểm tra hành vi Windows Firewall (kể cả khi bấm Cancel) và trường hợp *AP Isolation*. *Nếu chỉ chạy được trên 1/3 mạng:* đưa **Windows Mobile Hotspot** thành luồng hướng dẫn chính thức.
- [ ] **Khảo sát thực tế cấu trúc thư mục `Zalo PC`:** Xác nhận thực tế đường dẫn trên nhiều máy; giữ chế độ chỉ đọc cho Zalo xuyên suốt đồ án nếu cấu trúc không đồng nhất.

---

## Phạm vi MVP (16 tuần, đóng băng tính năng ở Tuần 12)

### P0 — Bắt buộc hoàn thiện, kiểm thử và đánh bóng cho bảo vệ
1. **Lõi nền tảng (`winkit-core`, `winkit-win`) & `Quick Hub` (`winkit-quick-hub`):**
   - Chạy nền qua `SystemTrayIcon` của `Slint`, bật popup bằng phím tắt toàn cục (mặc định có thể đổi được, xử lý khi `Alt+Space` bị chiếm).
   - Lập chỉ mục thư mục người dùng đã chọn: khởi động file watcher (`ReadDirectoryChangesW`) **trước khi quét**, gộp sự kiện, quét đối soát khi tràn bộ đệm hoặc sau khi máy ngủ dậy; loại trừ mặc định `AppData`, `node_modules`, `.git`, thư mục build và junction.
   - Tìm kiếm tiếng Việt không dấu xử lý chuẩn `đ`/`Đ`, `NFC`/`NFD`, ưu tiên khớp đúng dấu.
   - Lịch sử Clipboard **chỉ văn bản** (opt-in, giới hạn số mục/thời gian, tôn trọng cờ loại trừ mật khẩu, có nút tạm dừng & xóa hết).
   - **Action Chaining (`Tab`)** đẩy `ActionPayload` sang bất kỳ module/plugin nào đăng ký tương thích.
2. **`Disk & Duplicate Radar` (`winkit-disk-radar`):**
   - Quét thư mục đa luồng trên thread pool riêng (điều chỉnh luồng an toàn cho HDD), bỏ qua junction và file OneDrive cloud-only (recall), tránh đếm hardlink hai lần.
   - Chế độ xem dung lượng **danh sách/biểu đồ thanh phân cấp** (bắt buộc trước) + **Squarified Treemap** tối đa 2.000 ô vẽ qua `SharedPixelBuffer`.
   - Lọc trùng **3 tầng**: `kích thước` -> `băm đầu/cuối` -> `BLAKE3` toàn bộ; kiểm tra lại trước khi chuyển vào Thùng rác qua `IFileOperation` và luôn giữ ít nhất 1 bản.
   - Preset phân tích dung lượng `Zalo PC` & `Downloads` ở **chế độ chỉ đọc + mở thư mục an toàn**.
3. **`LAN Drop & Phone QR` (`winkit-lan-drop`):**
   - Chia sẻ **1 file (hoặc gói `.zip` cho nhiều file)** từ PC sang điện thoại/PC khác qua **HTTP/1.1 streaming (`hyper`) + mã QR**, hỗ trợ `Range` nối tiếp, chọn đúng card mạng LAN (lọc IP ảo VPN/WSL/Hyper-V) và cho phép người dùng đổi IP thủ công.
   - Chẩn đoán gợi ý nguyên nhân khi điện thoại không kết nối được (Firewall / mạng Public / khả năng AP Isolation -> gợi ý Mobile Hotspot).
   - *(Mục tiêu mở rộng trong Tuần 10–11 nếu chiều tải đã ổn trên iOS & Android)*: Chiều gửi ngược từ điện thoại lên PC có xác nhận trên PC.
4. **1 Plugin mẫu độc lập (`winkit-plugins`):**
   - **`VietText`**: đọc số tiền thành chữ tiếng Việt và chuyển mã `VNI`/`TCVN3` -> `Unicode` trực tiếp từ `Quick Hub` / `ActionPayload::Text` (chỉ phụ thuộc `winkit-core`, chứng minh không sửa lõi và không phụ thuộc chéo).
5. **Benchmark & Phát hành (`winkit-bench` + CI):**
   - Harness benchmark độc lập (dựng sớm từ tuần 3), xuất CSV thô & bảng tổng hợp.
   - CI GitHub Actions kiểm tra `cargo test`, `clippy`, quy tắc cấm import chéo bằng `cargo metadata`, và đóng gói 1 file `winkit.exe` portable trên GitHub Releases.

### P1 — Chỉ thực hiện ở Tuần 13 (tuần đệm) nếu P0 đã hoàn toàn ổn định
- Plugin mẫu thứ 2: **`:port` (`Port & Process Inspector`)** sử dụng `ActionPayload::Process { pid, started_at }`.
- Tìm ảnh gần trùng dùng `image_hasher` (có cache, lưu ý kiểm thử HEIC).
- Khám phá thiết bị tự động (`mDNS`) cho PC-to-PC và Clipboard hình ảnh (có giới hạn dung lượng).

### Hướng phát triển sau tốt nghiệp (ngoài phạm vi đồ án)
- Quét `NTFS MFT` bằng tiến trình phụ tách quyền (tránh lỗi UIPI chặn bộ gõ `UniKey` khi app chính chạy Admin).
- Thực thi plugin ngoài trong sandbox `WASM` (`wasmtime`).
- Bộ cài đặt có ký số (`Code Signing`) và hỗ trợ đa nền tảng macOS/Linux.

---

## Kiên quyết KHÔNG làm (và lý do)

- **Không làm OCR tiếng Việt qua `Windows.Media.Ocr`:** Đã kiểm chứng API OCR tích hợp của Windows không hỗ trợ tiếng Việt (`vi-VN`), còn nhúng model ONNX ngoài sẽ phá vỡ mục tiêu nhẹ gọn.
- **Không dùng `QUIC` (`quinn`) trong P0:** `quinn-udp` trên Windows tắt gộp gói nhận mặc định và tốn thêm một ngăn xếp giao thức/chứng chỉ không cần thiết khi HTTP/TCP đã phủ cả điện thoại lẫn PC.
- **Không tự động dọn dữ liệu nội bộ `Zalo PC` và không xóa vĩnh viễn file:** Tránh tuyệt đối rủi ro mất dữ liệu người dùng.
- **Không xây Cloud / tài khoản / đồng bộ Internet / Plugin Marketplace online:** Giữ triết lý 100% cục bộ, chi phí vận hành 0đ.
- **Không nhúng trình quay màn hình, xử lý Excel hay soạn thảo văn bản:** Giữ đúng định vị nền tảng tiện ích hệ thống.
- **Không dùng `Rattle`:** Tập trung 100% vào lõi Rust, kiến trúc phần mềm và thực nghiệm định lượng.

---

## Giá trị học thuật & Câu hỏi nghiên cứu (Đồ án 2027)

1. **RQ1 — Tìm kiếm tên file tiếng Việt & cô lập độ trễ dưới tải nền:** So sánh quét tuyến tính bộ đệm liền khối, `SQLite FTS5` và `n-gram` (có/không chuẩn hóa `đ/Đ` & `NFC/NFD`) trên `50.000` và `500.000` đường dẫn theo `Recall@10` / `MRR@10`, `p50`/`p95`, RAM và độ trễ tìm kiếm khi hệ thống đang quét/băm file đồng thời (có/không giới hạn worker).
2. **RQ2 — Hiệu quả lọc trùng đa tầng:** So sánh 2 tầng (`size -> BLAKE3`) với 3 tầng (`size -> partial hash -> BLAKE3`) về tổng byte đọc I/O, thời gian và số luồng trên cả SSD và HDD.
3. **RQ3 — Khả năng mở rộng kiến trúc plug-in trong tiến trình:** Kiểm chứng thêm plugin mới không sửa lõi (`0` file thay đổi ở `winkit-core` và các trụ cột), đo chi phí điều phối `ActionRegistry`, thực thi tự động luật biên phụ thuộc trong CI.

*Quy trình đo:* Tối thiểu 2 máy, 10 lần lặp mỗi cấu hình, báo cáo trung vị + `p95` + độ phân tán, tách rõ cache nóng/lạnh, công bố script benchmark và dữ liệu CSV thô.
