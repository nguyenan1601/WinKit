# Capability Map: WinKit

> Tài liệu chỉ mục chính thức về ranh giới module, chiều phụ thuộc, hợp đồng lõi, quy chuẩn build/UI và thứ tự xây dựng của `WinKit`.
> **Trạng thái:** Đã qua phản biện chéo độc lập kèm kiểm chứng thực nghiệm Win32/Rust bởi **Codex (`gpt-6.3-astra`)** và **Claude Opus 5.6 (`high`)**.
> **Repository đích:** `https://github.com/nguyenan1601/WinKit` (`GPL-3.0-only`)

---

## 1. Bảng Module & Chiều Phụ Thuộc

| Module ID | Crate / Binary | Trách nhiệm chính | Không làm (Boundary) | Phụ thuộc nội bộ trực tiếp | Tiêu chí nghiệm thu cấp module |
|---|---|---|---|---|---|
| `platform-core` | `crates/winkit-core` | Hợp đồng lõi (`WinKitPlugin`, `CommandProvider`, `ActionHandler`, `ActionPayload`, `ActionOutcome`, `ActionError`, `JobError`, `ViewId`), `PluginRegistry` (vòng đời `start_all`/`stop_all`), `ActionRegistry`, `JobManager` (snapshot + `broadcast` + cancel + `catch_unwind`), bộ tìm kiếm tiếng Việt (`fold_into`, `accent_key`, `PreparedQuery`). | Không phụ thuộc `Slint`, không phụ thuộc `windows`, không chứa tên tab/feature cụ thể, không lưu config chi tiết từng module. | `—` | 100% unit test headless pass; panic trong job/provider được bắt thành `Failed` không abort process; `PreparedQuery` phân biệt chuẩn `đ/Đ/Ð/Ɖ` và `NFC/NFD`. |
| `win-bridge` | `crates/winkit-win` | Lớp bọc Win32 thuần (`windows-rs` + `windows-core` khóa phiên bản): Global Hotkey động (`HWND_MESSAGE`), Clipboard Monitor & Writer (`WinKit.ClipboardOrigin`, worker đọc riêng tránh block hotkey), xóa an toàn 5 lớp qua `SafeTrash` (`IFileOperation` + `IFileOperationProgressSink` từng tệp), `open_recycle_bin()`, nhận sự kiện suspend/resume (`PowerRegisterSuspendResumeNotification`), `fs_meta` (`EntryHint`, `FileAttributeTagInfo`, `FileStandardInfo`, 128-bit `FileIdInfo`), `network` (ưu tiên `MobileHotspot` & `vEthernet` có gateway), `window_util` (`raw-window-handle` mượn). | Không phụ thuộc `platform-core`, không phụ thuộc `Slint` hay `tokio`, không quản lý System Tray (dùng `SystemTrayIcon` của `Slint`), không bao giờ xóa vĩnh viễn âm thầm, không yêu cầu quyền Admin cho P0. | `—` | Pass unit test + bộ test Win32 thật trên Windows 10/11 (kể cả ca từ chối file quá quota/UNC/mạng và khôi phục nguyên byte từ Thùng rác); thoát sạch mọi luồng không rò rỉ handle. |
| `quick-hub` | `crates/winkit-quick-hub` | **Trụ cột 1:** Chỉ mục file thư mục người dùng (lưu sẵn cả khóa `accent_key` & `folded`, khởi động watcher trước khi quét, đối soát khi tràn buffer và khi nhận sự kiện suspend/resume từ `win-bridge`), tìm tiếng Việt không dấu `< 25 ms`, Clipboard History văn bản (opt-in, `SQLite`), tổng hợp lệnh từ mọi `CommandProvider` trên pool tìm kiếm riêng & điều phối `Tab` Action Chaining. | Không quản lý Clipboard ảnh ở P0, không đi theo name-surrogate symlink/junction, không quét `AppData`/`node_modules`/`.git` mặc định, không import `disk-radar`/`lan-drop`/`sample-plugins`. | `platform-core`, `win-bridge` | Gõ `dong` tìm ra `Hợp đồng.pdf` (`NFC` & `NFD`); `p95 < 25 ms` trên 500k mục; hủy truy vấn cũ sạch và báo UI biết khi mọi provider đã hoàn tất. |
| `disk-radar` | `crates/winkit-disk-radar` | **Trụ cột 2:** Quét thư mục đa luồng (pool riêng có giới hạn luồng, truyền `EntryHint` sang `win-bridge`), danh sách/biểu đồ thanh phân cấp (tuần 7) + Squarified Treemap tối đa `2.000` ô tính ngoài UI thread (tuần 8), lọc trùng 3 tầng (`size -> partial -> BLAKE3`), xóa qua `SafeTrash` (kiểm tra lại identity/size/mtime ngay trước khi xóa, luôn giữ ít nhất 1 bản), nút mở Thùng rác, preset phân tích `Zalo PC`/`Downloads` chỉ đọc. | Không xóa vĩnh viễn, không tự động xóa dữ liệu nội bộ Zalo, không đếm hardlink 2 lần (khóa dedup không gồm `link_count`), không kích hoạt tải file OneDrive cloud-only, không ảnh gần trùng ở P0. | `platform-core`, `win-bridge` | Bộ test phá hoại (junction loop, hardlink, `page.htm` + `page_files`, file bị đổi giữa chừng) đạt 0 mất dữ liệu; báo rõ Thùng rác chưa giải phóng ổ đĩa ngay. |
| `lan-drop` | `crates/winkit-lan-drop` | **Trụ cột 3:** Máy chủ HTTP/1.1 streaming cục bộ (`hyper`) + mã QR tải 1 file (hoặc gói `.zip` nhiều file) với hỗ trợ `Range`, token ngẫu nhiên `>= 128 bit` hết hạn nhanh, xác nhận trên PC, sanitize tên file, ưu tiên IP `MobileHotspot` / LAN hợp lệ & cho đổi IP thủ công, chẩn đoán Firewall/Hotspot. *(Mở rộng cuối tuần 10–11: chiều upload điện thoại -> PC).* | Không dùng `QUIC`/`quinn`, không dùng `mDNS` ở P0, không tuyên bố mã hóa E2E cho luồng trình duyệt HTTP, không tự thêm rule Firewall bằng quyền Admin. | `platform-core`, `win-bridge` | Tải thành công file `1 GB` trên iOS & Android qua Wi-Fi và Windows Mobile Hotspot khớp hash `BLAKE3`; chặn path traversal và hết hạn token đúng hạn. |
| `sample-plugins` | `crates/winkit-plugins` | Plugin mẫu P0 **`VietText`**: đọc số tiền thành chữ tiếng Việt và chuyển mã `VNI`/`TCVN3` -> `Unicode` trực tiếp từ `Quick Hub` / `ActionPayload::Text`. *(P1 Tuần 13: thêm plugin `:port` phụ thuộc `win-bridge`).* | Không sửa lõi hay các trụ cột khác; không tự mang UI `Slint` riêng; không phụ thuộc `win-bridge` ở P0. | `platform-core` | Thêm/gỡ crate không ảnh hưởng build lõi; unit test chuyển mã và đọc số phủ đủ biên tiếng Việt. |
| `desktop-ui` | `crates/winkit-app` (`winkit.exe`) | Composition root & giao diện **`Slint >= 1.19.1` (`software renderer`)**: khởi tạo `tokio` runtime & lifecycle controller (`start_all`/`stop_all`), ánh xạ `ViewId` -> màn hình, 2 `Window` (Popup không viền + Cửa sổ chính) & `SystemTrayIcon`, vẽ Treemap vào `SharedPixelBuffer`, áp dụng `window_util::configure_popup`, thiết kế UI **đẹp, dễ dùng, tinh tế** theo chuẩn Windows 11 tối giản. | Không chứa business logic tìm kiếm/quét đĩa/HTTP streaming; không bật `Skia` renderer; không nhúng CLI benchmark. | `platform-core`, `win-bridge`, `quick-hub`, `disk-radar`, `lan-drop`, `sample-plugins` | Gõ mượt `UniKey`/`EVKey`/`Windows Telex`; đạt ngưỡng RAM/latency/kích thước `.exe` đã kiểm chứng ở PoC Tuần 1; giao diện tinh tế, phản hồi rõ ràng. |
| `bench-harness` | `crates/winkit-bench` (`winkit-bench.exe`) | Công cụ benchmark dòng lệnh tách biệt khỏi app GUI: chạy thực nghiệm RQ1 (tìm tiếng Việt dưới tải nền), RQ2 (lọc trùng 2 vs 3 tầng), RQ3 (chi phí điều phối plugin), xuất CSV thô + bảng Markdown cho báo cáo đồ án. | Không phát hành kèm `winkit.exe`; không ảnh hưởng kích thước binary người dùng cuối. | `platform-core`, `win-bridge`, `quick-hub`, `disk-radar`, `lan-drop`, `sample-plugins` | Tái lập được với seed cố định, xuất đủ CSV thô cho `>= 10` lần lặp mỗi cấu hình. |

---

## 2. Sơ Đồ Phụ Thuộc & Quy Tắc CI

```text
  platform-core                           win-bridge
        │                                     │
        ├──────────────────┬──────────────────┼──────────────────┐
        │                  │                  │                  │
        ▼                  ▼                  ▼                  ▼
  sample-plugins      quick-hub          disk-radar          lan-drop
  (chỉ cần core)     (core + win)       (core + win)       (core + win)
        │                  │                  │                  │
        └──────────────────┴────────┬─────────┴──────────────────┘
                                    ▼
                     desktop-ui  &  bench-harness
```

**Thứ tự xây dựng (Build order):**
1. `platform-core`, `win-bridge` *(song song, hoàn toàn độc lập)*
2. `quick-hub` -> `disk-radar` -> `lan-drop` *(cùng `sample-plugins` độc lập)*
3. `desktop-ui` *(ghép theo từng lát cắt dọc)* và `bench-harness` *(dựng từ tuần 3)*

**Quy tắc biên phụ thuộc kiểm tra tự động trong CI:**
- Dùng `cargo metadata --format-version 1` đọc đồ thị `resolve.nodes` theo package ID & target (không grep thô cả metadata vì `tokio` kéo gián tiếp `windows-sys`):
  - Cấm phụ thuộc **trực tiếp** hai chiều giữa `winkit-core` và `winkit-win`.
  - Cấm phụ thuộc **trực tiếp** từ `winkit-core` tới `windows` / `windows-core` / `slint`.
  - Cấm phụ thuộc **trực tiếp** từ `winkit-win` tới `winkit-core` / `slint` / `tokio`.
  - Cấm phụ thuộc chéo giữa 4 crate tính năng: `winkit-quick-hub`, `winkit-disk-radar`, `winkit-lan-drop`, `winkit-plugins`.
- Dùng `cargo tree -p winkit-app --target x86_64-pc-windows-msvc -i skia` (hoặc kiểm cây feature build thực tế) để đảm bảo **không bật renderer `Skia`**.
- **Toolchain tối thiểu:** Rust `>= 1.95` (theo yêu cầu manifest của `Slint 1.19.1`), Rust `edition = "2024"`.

---

## 3. Quy Chuẩn Build Gọn Trong Workspace & Chuẩn UI/UX

### Quản lý dung lượng & lưu trữ tại `G:\Workspace\test`
- Mọi build artifact phải nằm gọn trong thư mục làm việc hiện tại (`G:\Workspace\test\target` và `G:\Workspace\test\dist`), không xả rác sang thư mục tạm ngoài ổ đĩa.
- Chuẩn hóa script `scripts/build.ps1`: sau mỗi lần build phát hành app Rust mới, **xóa sạch bản build cũ trong `dist\`**, sao chép bản `.exe` mới nhất vào `dist\`, rồi **xóa thư mục `target\` trung gian (`cargo clean`)** để không gây tràn dung lượng ổ đĩa.
- Cấu hình `.gitignore` loại trừ `target/`, `dist/`, file tạm/DB runtime cục bộ trước khi push lên `https://github.com/nguyenan1601/WinKit`.

### Tiêu chuẩn giao diện `Slint` (`desktop-ui`)
- **Đẹp, dễ dùng, tinh tế:** Thiết kế theo phong cách Windows 11 tối giản (Fluent-inspired), bố cục thoáng, khoảng cách nhất quán, phân cấp typography rõ ràng (hỗ trợ đầy đủ dấu tiếng Việt với font `Segoe UI Variable` / `Segoe UI`), màu sắc tiết chế (hỗ trợ Dark/Light mode), trạng thái hover/focus/loading tinh gọn.
- Không để giao diện trông như công cụ kỹ sư thô ráp; mọi thao tác nhạy cảm (dọn file trùng, mở HTTP LAN trên Wi-Fi công cộng) đều có thông điệp tiếng Việt tự nhiên, ngắn gọn, dễ hiểu.

### Cơ chế xử lý điểm nghẽn khi triển khai
- Đơn vị triển khai chính: **Codex (`gpt-6.3-astra`)**.
- Khi gặp bất kỳ điểm nghẽn nào (Win32 edge case, `Slint` IME/UI, tối ưu hiệu năng, hoặc thay đổi hợp đồng trait), **dừng lại và hỏi coordinator (Gemini Neon) và Claude Opus 5.6 (`high`)** để cùng phản biện tháo gỡ trước khi tự ý đổi kiến trúc.

---

## 4. Tóm Tắt Hợp Đồng Lõi (`platform-core`)

Chi tiết đầy đủ định nghĩa kiểu, lỗi và quy tắc luồng nằm trong [SPEC-platform-core.md](./SPEC-platform-core.md) và [SPEC-win-bridge.md](./SPEC-win-bridge.md):
- `ActionPayload`: `Files(Arc<[PathBuf]>)`, `Text(Arc<str>)`, `Image(Arc<ImageData>)`, `Process { pid: u32, started_at: u64 }` *(FILETIME UTC, 100 ns)* — `#[non_exhaustive]`.
- `ActionOutcome`: `Done { message }`, `Navigate { view: ViewId, payload }`, `Started(JobId)` — `#[non_exhaustive]`.
- `ActionHandler::execute` luôn trả về nhanh (non-blocking); tác vụ nặng dùng `ctx.jobs().spawn_blocking(...)` hoặc `ctx.jobs().spawn_async(...)`.
- `JobManager`: kho snapshot có `revision` là nguồn sự thật (`snapshot(id)`, `snapshots()`, `ack_terminal(id, rev)`), phát tín hiệu qua `broadcast<JobSnapshot>` (cap 256), throttle progress 100 ms, bọc `catch_unwind` không cho panic làm abort process.
- `CommandProvider::query`: đồng bộ trên **pool tìm kiếm riêng** (tách khỏi pool quét đĩa của `JobManager`), `ResultSink: Clone + Send + 'static` gắn cứng `QueryId`; bản clone cuối của `ResultSink` bị drop báo hiệu kết thúc truy vấn.
- `SafeTrash` trong `win-bridge`: kiểm tra 5 lớp + `IFileOperation` riêng từng file + `IFileOperationProgressSink` + trả kết quả từng file (`TrashItemOutcome`).

---

## 5. Lộ Trình 16 Tuần & Cổng Kiểm Chứng

| Tuần | Mục tiêu & Module | Điều kiện qua cổng (Gate) |
|---|---|---|
| **Tuần 1** | **PoC rủi ro sống còn:** Cài toolchain Rust `>= 1.95`; test `Slint 1.19.1` `software renderer` + popup + `UniKey`/`EVKey`/`Windows Telex`; đo RAM & `.exe`; thử QR HTTP trên 3 Wi-Fi; khảo sát `Zalo PC`. | Có số đo thực tế; kích hoạt phương án dự phòng ngay nếu IME hoặc Wi-Fi không đạt. |
| **Tuần 2** | Triển khai & kiểm thử `platform-core`, `win-bridge` theo [SPEC-platform-core.md](./SPEC-platform-core.md) và [SPEC-win-bridge.md](./SPEC-win-bridge.md). | Pass 100% test lõi; 1 action giả chạy qua `JobManager` (`Started`), 1 action điều hướng (`Navigate`), có tiến độ và hủy hợp tác; pass cổng kiểm chứng `SafeTrash` trước khi mở xóa thật. |
| **Tuần 3–6** | Viết Spec & xây `quick-hub` + popup `desktop-ui` tinh tế + dựng `winkit-bench` (RQ1) -> **Alpha cho 3–5 người dùng.** | Bản thân tự dùng hằng ngày; tìm tiếng Việt không dấu đúng `đ/Đ/Ð/Ɖ` với `p95 < 25 ms`. |
| **Tuần 7–9** | Viết Spec & xây `disk-radar` (danh sách/thanh phân cấp tuần 7, Treemap `SharedPixelBuffer` tuần 8, lọc trùng 3 tầng + Zalo chỉ đọc tuần 9) + benchmark RQ2. | Pass bộ test phá hoại (junction, hardlink, `page.htm`, file đổi giữa chừng, quá quota Thùng rác) với 0 mất dữ liệu. |
| **Tuần 10–11** | Viết Spec & xây `lan-drop` (HTTP/1.1 streaming + QR tải file gốc + ưu tiên `MobileHotspot`/LAN; mở rộng upload nếu kịp). | Tải thành công file `1 GB` trên cả iOS & Android qua Wi-Fi & Hotspot, khớp `BLAKE3`. |
| **Tuần 12** | Xây `sample-plugins` (`VietText`), nối trọn Action Chaining, CI phát hành **Beta công khai**, **ĐÓNG BĂNG TÍNH NĂNG (Feature Freeze).** | Demo thông suốt: tìm tên Việt -> `Tab` -> QR / soi trùng / `VietText`. |
| **Tuần 13** | **Tuần đệm:** vá lỗi Beta; chỉ làm tối đa 1 mục P1 (`:port` hoặc `image_hasher`) nếu P0 sạch lỗi. | Không còn bug P0 (crash / mất dữ liệu). |
| **Tuần 14–16** | Chạy thực nghiệm RQ1–RQ3 trên `>= 2` máy (`winkit-bench`), xuất CSV/biểu đồ, hoàn thiện báo cáo & demo bảo vệ. | Số liệu tái lập được + bản phát hành trên `https://github.com/nguyenan1601/WinKit`. |
