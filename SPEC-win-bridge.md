# Spec: win-bridge (`crates/winkit-win`)

> **Trạng thái:** Bản chuẩn v2 (đã qua phản biện chéo & kiểm chứng Win32 thật trên Windows 11 bởi **Codex `gpt-6.3-astra`** và **Claude Opus 5.6 `high`**)
> **Tham chiếu bản đồ:** [CAPABILITY-MAP.md](./CAPABILITY-MAP.md) (`module id: win-bridge`)
> **Chữ ký công khai đầy đủ và helper bổ sung (`read_dir_entries`, `known_folder`, `open_path`…):** [docs/CONTRACTS-M1.md](./docs/CONTRACTS-M1.md)

---

## 1. Objective

Xây dựng crate **`winkit-win`** đóng vai trò lớp bọc an toàn (*thin safe Rust facade*) trên `Win32 API` cho Windows 10 (21H2+) và Windows 11 (`x86_64-pc-windows-msvc`):
- Cô lập toàn bộ mã `unsafe` FFI Windows vào một crate duy nhất với ranh giới rõ giữa **tài nguyên sở hữu (owned — RAII `Drop`)** và **tài nguyên mượn (borrowed — cấm giải phóng)**.
- Cung cấp 7 năng lực hệ thống cần thiết cho P0:
  1. **Global Hotkey động** (`RegisterHotKey` / `UnregisterHotKey` trên `HWND_MESSAGE`), đổi phím nóng an toàn (đăng ký mới trước khi hủy cũ), xử lý mã `1409` khi `Alt+Space` bị PowerToys/Copilot chiếm.
  2. **Clipboard Monitor & Writer văn bản an toàn**: luồng `winkit-win-msg` chỉ bắt tín hiệu, luồng worker `winkit-win-clip` mới gọi `OpenClipboard` (tránh delayed rendering treo phím nóng); kiểm tra đủ format loại trừ mật khẩu; chống tự lặp bằng format `WinKit.ClipboardOrigin` + `GetClipboardSequenceNumber`.
  3. **Xóa an toàn 5 lớp vào Thùng rác (`SafeTrash`)**: `IFileOperation` + `IFileOperationProgressSink` riêng **từng tệp**, không bao giờ âm thầm xóa vĩnh viễn, trả kết quả chi tiết từng tệp, kèm hàm **`open_recycle_bin()`**.
  4. **Sự kiện ngủ/tỉnh hệ thống (`PowerRegisterSuspendResumeNotification`)** để `quick-hub` quét đối soát lại chỉ mục sau khi máy ngủ dậy.
  5. **Đọc siêu dữ liệu tệp hệ thống (`fs_meta`)**: nhận `EntryHint` từ duyệt thư mục (không mở handle nếu có `RECALL_ON_OPEN`), phân biệt name-surrogate symlink/junction qua `FileAttributeTagInfo`, dùng `FileStandardInfo.AllocationSize` (bỏ `GetCompressedFileSizeW`), định danh 128-bit `FileIdInfo`, hỗ trợ đường dẫn dài `\\?\`.
  6. **Liệt kê & xếp hạng card mạng LAN (`network`)**: nhận diện riêng **`MobileHotspot`** (`Microsoft Wi-Fi Direct Virtual Adapter`) ưu tiên đầu khi đang bật, xử lý `vEthernet` có gateway, gắn riêng `LinkLocalOnly` (`169.254.x.x`), sắp theo `Ipv4Metric`.
  7. **Cấu hình cửa sổ Popup (`window_util`)**: nhận `raw_window_handle::WindowHandle<'_>` mượn để đặt `WS_EX_TOOLWINDOW` ẩn khỏi taskbar mà không phụ thuộc `Slint`.

**Yêu cầu bất biến:** `winkit-win` **không có dependency trực tiếp** tới `winkit-core`, `slint`, hay `tokio`. System Tray thuộc `SystemTrayIcon` của `Slint` trong `desktop-ui`.

---

## 2. Tech Stack

- **Ngôn ngữ:** Rust `edition = "2024"`, toolchain workspace **`>= 1.95`**.
- **Dependencies trực tiếp (`crates/winkit-win/Cargo.toml`):**
  - Khóa **chính xác cùng một phiên bản** `windows` và `windows-core` (ví dụ `windows = "=0.62.2"` và `windows-core = "=0.62.2"`, kiểm chứng tại bước khởi tạo workspace vì chữ ký COM/macro `#[implement]` thay đổi giữa các phiên bản).
  - Danh sách feature `windows` bắt buộc đầy đủ:
    - `Win32_Foundation`
    - `Win32_Security` *(cho `CreateFileW`)*
    - `Win32_Graphics_Gdi` *(cho `WNDCLASSW` / `RegisterClassW`)*
    - `Win32_System_LibraryLoader` *(cho `GetModuleHandleW`)*
    - `Win32_System_Registry` *(đọc `BitBucket\Volume\{GUID}` `MaxCapacity` / `NukeOnDelete`)*
    - `Win32_System_Power` *(cho `PowerRegisterSuspendResumeNotification`)*
    - `Win32_UI_Input_KeyboardAndMouse`
    - `Win32_UI_WindowsAndMessaging`
    - `Win32_System_DataExchange`
    - `Win32_System_Memory`
    - `Win32_System_Ole` *(cho `CF_UNICODETEXT`)*
    - `Win32_System_Com`
    - `Win32_UI_Shell`
    - `Win32_UI_Shell_Common` *(nếu bản `windows` tách riêng kiểu shell)*
    - `Win32_Storage_FileSystem`
    - `Win32_NetworkManagement_IpHelper`
    - `Win32_NetworkManagement_Ndis` *(cho `IP_ADAPTER_ADDRESSES_LH` / `GetAdaptersAddresses`)*
    - `Win32_Networking_WinSock`
  - `raw-window-handle = "0.6"` (biên mượn `WindowHandle<'_>` an toàn)
  - `thiserror = "2"`
  - `tracing = "0.1"`

---

## 3. Commands

```powershell
# Biên dịch crate Win32 bridge
cargo build -p winkit-win

# Chạy unit test thuần (không đụng tài nguyên OS tương tác)
cargo test -p winkit-win --all-targets
cargo test -p winkit-win --doc

# Chạy integration test Win32 thật trên Windows (môi trường cô lập, 1 luồng)
cargo test -p winkit-win --tests -- --ignored --test-threads=1

# Kiểm tra lint nghiêm ngặt & định dạng
cargo clippy -p winkit-win --all-targets -- -D warnings
cargo fmt --all -- --check
```

---

## 4. Project Structure

```text
crates/winkit-win/
├── Cargo.toml
├── src/
│   ├── lib.rs          # Public exports, WinBridgeError, long-path helper (\\?\)
│   ├── msg_loop.rs     # 1 luồng HWND_MESSAGE ("winkit-win-msg") + kênh lệnh đồng bộ + shutdown sạch
│   ├── hotkey.rs       # HotkeySpec, Modifiers, VirtualKey, HotkeyEvent, HotkeyManager
│   ├── clipboard.rs    # ClipboardEvent, ClipboardMonitor (worker đọc riêng "winkit-win-clip"), write_clipboard_text
│   ├── power.rs        # PowerEvent::Resumed, PowerMonitor (PowerRegisterSuspendResumeNotification)
│   ├── trash.rs        # SafeTrash trait, TrashItemOutcome, WinFileOperationTrash (5 lớp + STA), open_recycle_bin()
│   ├── fs_meta.rs      # EntryHint, RecallRisk, FileId128, WinPathMeta, inspect_path()
│   ├── network.rs      # AdapterKind, LanInterface, list_lan_interfaces()
│   └── window_util.rs  # configure_popup(WindowHandle<'_>)
└── tests/
    ├── fs_meta_windows.rs     # Hardlink, junction, NTFS compression/sparse, long path > 260, locked file
    ├── trash_windows.rs       # 5 lớp an toàn: khôi phục đúng bytes, từ chối UNC/quá quota, page.htm + page_files
    └── hotkey_net_clip.rs     # Hotkey (F8/F24), rebind thất bại giữ phím cũ, mạng & clipboard cô lập
```

---

## 5. Core API Contract & Win32 Safety Specification

### Quy tắc `unsafe` & Quản lý tài nguyên
- Mọi khối `unsafe` đều có bình luận `// SAFETY:` giải thích vòng đời con trỏ, quyền sở hữu handle và thread affinity.
- **Phân biệt rõ tài nguyên Owned vs Borrowed:**
  - **Owned (phải có RAII `Drop`):** `HANDLE` từ `CreateFileW`, `HWND` của `winkit-win-msg` tự tạo, `ComStaGuard` (chỉ gọi `CoUninitialize` khi `CoInitializeEx` trả `S_OK` hoặc `S_FALSE`, và phải drop hết con trỏ COM **trước** `CoUninitialize`), `ClipboardLockGuard` (`CloseClipboard`), `GlobalLockGuard` (`GlobalUnlock`), `HGLOBAL` tự cấp phát khi `SetClipboardData` lỗi.
  - **Borrowed (TUYỆT ĐỐI KHÔNG giải phóng):** `HGLOBAL` nhận từ `GetClipboardData` (không bao giờ gọi `GlobalFree`), `HWND` mượn từ `Slint`/`WindowHandle<'_>` (không bao giờ gọi `DestroyWindow`).
- Không bao giờ để panic vượt qua biên `extern "system"` (bọc `std::panic::catch_unwind` trong WndProc và mọi callback COM `IFileOperationProgressSink`).
- Không `unsafe impl Send / Sync` cho struct giữ trực tiếp con trỏ COM hoặc `HWND`; giao tiếp đa luồng đi qua proxy gửi lệnh owned qua kênh.

### 5.1 Hợp đồng API công khai cốt lõi

```rust
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WinBridgeError {
    #[error("phím nóng đã bị ứng dụng khác đăng ký")]
    HotkeyAlreadyRegistered,
    #[error("tổ hợp phím nóng không hợp lệ: {0}")]
    InvalidHotkey(String),
    #[error("luồng Win32 đã dừng hoặc mất kết nối")]
    LoopDisconnected,
    #[error("lỗi Win32 ({code:#010x}): {context}")]
    Os { code: u32, context: String },
}

/// Sự kiện phát ra từ hệ thống Win32 để `desktop-ui` / `quick-hub` lắng nghe.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyEvent {
    Pressed { spec: HotkeySpec },
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardEvent {
    TextCopied { text: String, sequence: u32 },
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerEvent {
    Suspended,
    Resumed,
}

/// Kết quả chi tiết cho TỪNG tệp khi chuyển vào Thùng rác.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashItemOutcome {
    /// `hrDelete` thành công VÀ `PostDeleteItem` nhận được `psiNewlyCreated != null`.
    Recycled { path: PathBuf, logical_bytes: u64 },
    /// Bị từ chối ở lớp kiểm tra trước hoặc bị `PreDeleteItem` veto — tệp gốc còn nguyên.
    Refused { path: PathBuf, reason: TrashRefuseReason },
    /// Thao tác lỗi (ví dụ tệp đang khóa) — không tính là đã chuyển.
    Failed { path: PathBuf, hresult: i32, detail: String },
    /// Hủy trước khi xử lý.
    Cancelled { path: PathBuf },
    /// CẢNH BÁO NGHIÊM TRỌNG: `hrDelete` thành công nhưng `psiNewlyCreated == null`.
    /// Phải log mức error, dừng lô ngay lập tức và báo trung thực lên UI.
    PermanentlyDeleted { path: PathBuf },
    /// Tín hiệu mâu thuẫn / thiếu callback — dừng lô, không tự retry.
    Indeterminate { path: PathBuf, detail: String },
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashRefuseReason {
    NotRegularFile,
    UnsupportedDriveOrUnc,
    ReparsePointOrSymlink,
    CloudPlaceholder,
    RecycleBinDisabled,
    ExceedsRecycleBinQuota { file_bytes: u64, max_bytes: u64 },
    CapacityUnknown,
    PreDeleteVetoed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashBatchReport {
    pub items: Vec<TrashItemOutcome>,
    /// Tổng dung lượng logic CHỈ cộng các mục `Recycled` (chưa giải phóng ổ cho tới khi làm trống Thùng rác).
    pub total_recycled_bytes: u64,
}

pub trait SafeTrash: Send + Sync {
    fn move_to_trash(&self, paths: &[PathBuf]) -> TrashBatchReport;
}

/// Mở cửa sổ Thùng rác Windows (`shell:RecycleBinFolder`).
pub fn open_recycle_bin() -> Result<(), WinBridgeError>;

/// Gợi ý thuộc tính thu từ duyệt thư mục cha để tránh mở handle vào tệp OneDrive cloud-only.
#[derive(Debug, Clone, Copy, Default)]
pub struct EntryHint {
    pub known_attributes: Option<u32>,
    pub reparse_tag: Option<u32>,
    pub logical_size: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecallRisk {
    NoneKnown,
    Possible, // Có cờ RECALL_ON_OPEN / RECALL_ON_DATA_ACCESS / OFFLINE
    Unknown,
}

/// Khóa định danh tệp bất biến cho dedup hardlink (KHÔNG chứa `link_count` trong Eq/Hash).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileUniqueId {
    pub volume_serial: u64,
    pub file_id: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    pub unique_id: FileUniqueId,
    pub link_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinPathMeta {
    pub logical_size: u64,
    pub allocated_size: Option<u64>,
    pub is_reparse_point: bool,
    /// `true` khi `reparse_tag & 0x2000_0000 != 0` (name surrogate: junction / symlink cần bỏ qua khi duyệt).
    pub is_name_surrogate: bool,
    pub recall_risk: RecallRisk,
    pub file_attributes: u32,
    pub last_write_100ns: u64,
    pub identity: Option<FileIdentity>,
}

pub fn inspect_path(path: &Path, hint: EntryHint) -> Result<WinPathMeta, WinBridgeError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AdapterKind {
    MobileHotspot,     // Microsoft Wi-Fi Direct Virtual Adapter đang Up có IPv4 (ưu tiên đầu)
    LanWithGateway,    // Card vật lý hoặc Hyper-V External Switch (`vEthernet`) có default gateway
    LanNoGateway,      // Card vật lý Up không có default gateway
    VirtualOrTunnel,   // WSL, Hyper-V internal, VPN, Tailscale, WireGuard, TAP, Docker
    LinkLocalOnly,     // 169.254.0.0/16 (APIPA — không chọn mặc định)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanInterface {
    pub if_index: u32,
    pub name: String,
    pub description: String,
    pub ipv4: Ipv4Addr,
    pub prefix_len: u8,
    pub metric: u32,
    pub has_default_gateway: bool,
    pub kind: AdapterKind,
}

pub fn list_lan_interfaces() -> Result<Vec<LanInterface>, WinBridgeError>;

pub fn configure_popup(window: raw_window_handle::WindowHandle<'_>) -> Result<(), WinBridgeError>;
```

### 5.2 Quy tắc chi tiết từng phân hệ

#### A. Message Loop & Hotkey (`msg_loop.rs`, `hotkey.rs`)
- Tạo đúng 1 cửa sổ con của `HWND_MESSAGE` trên luồng `"winkit-win-msg"`, kèm `sync_channel` lệnh hữu hạn + `PostMessageW(hwnd, WM_APP_CMD, ...)` và ACK khởi động. Nếu `PostMessageW` lỗi -> báo lỗi ngay cho caller, không bỏ mặc lệnh trong hàng đợi.
- Truyền **handle cửa sổ vừa tạo** (không truyền `HWND_MESSAGE` hay `NULL`) vào `RegisterHotKey`, luôn gắn cờ `MOD_NOREPEAT`.
- **Thứ tự `rebind(new_spec)` an toàn:**
  1. Nếu `new_spec == current_spec` -> no-op thành công ngay (tránh Windows trả `1409`).
  2. Đăng ký tổ hợp **mới** với một `hotkey_id` mới chưa dùng trong `1..=0xBFFF` (không tái dùng ID cũ vì Windows không tự nhả phím cũ).
  3. Nếu đăng ký mới lỗi (`ERROR_HOTKEY_ALREADY_REGISTERED = 1409` -> `HotkeyAlreadyRegistered`) -> giữ nguyên phím cũ.
  4. Đăng ký mới thành công -> mới `UnregisterHotKey` phím cũ và cập nhật `active_id`. Bỏ qua mọi `WM_HOTKEY` cũ còn trong hàng đợi có `wParam != active_id`.
- **Thoát sạch:** Chặn lệnh mới -> `UnregisterHotKey` + `RemoveClipboardFormatListener` -> `DestroyWindow(hwnd)` trên owner thread -> `WM_DESTROY` gọi `PostQuitMessage(0)` -> `join()` luồng ngoài UI. Phân biệt đúng giá trị trả về `-1 / 0 / > 0` của `GetMessageW`.

#### B. Clipboard Monitor & Writer (`clipboard.rs`)
- Mặc định **tắt** cho tới khi người dùng opt-in; hỗ trợ `set_paused(bool)` tăng bộ đếm `generation` để hủy mọi lần retry đang chờ.
- Luồng `"winkit-win-msg"` nhận `WM_CLIPBOARDUPDATE` **chỉ gửi tín hiệu** (không gọi `OpenClipboard`/`GetClipboardData` trên WndProc) sang worker thường `"winkit-win-clip"` để tránh delayed rendering làm đơ phím nóng.
- Worker `"winkit-win-clip"`:
  - Khử trùng sớm bằng `GetClipboardSequenceNumber()`.
  - Thử `OpenClipboard` tối đa 10 lần (cách 5–15 ms, kiểm tra `generation`/`paused` mỗi lượt); hết lượt thì bỏ qua kèm log (không log nội dung).
  - **Trong cùng một phiên `OpenClipboard` (đóng bằng RAII guard):**
    1. Kiểm tra `IsClipboardFormatAvailable` với `WinKit.ClipboardOrigin`, `ExcludeClipboardContentFromMonitorProcessing`, `Clipboard Viewer Ignore` -> có mặt là bỏ ngay.
    2. Kiểm tra `CanIncludeInClipboardHistory`: nếu có mặt -> `GetClipboardData` -> kiểm tra `GlobalSize >= 4` -> `GlobalLock` (RAII `GlobalUnlock`) -> copy 4 byte đầu (`u32::from_le_bytes`); nếu giá trị `!= 1` hoặc đọc lỗi -> **bỏ qua** (fail-closed).
    3. Đọc `CF_UNICODETEXT`: giới hạn độ dài theo `GlobalSize / 2`, quét tối đa `262_145` UTF-16 code unit tới NUL đầu tiên; từ chối thiếu NUL, UTF-16 không hợp lệ, chuỗi trắng hoặc `> 262_144` byte UTF-8.
- **`write_clipboard_text(text)`:** Mở clipboard gắn `hwnd` của `"winkit-win-msg"`, `EmptyClipboard`, ghi đồng thời `CF_UNICODETEXT` và format riêng `WinKit.ClipboardOrigin` để monitor không tự ghi lặp lại vào lịch sử.

#### C. Xóa an toàn 5 lớp vào Thùng rác (`trash.rs`)
> **Bằng chứng thực nghiệm bắt buộc tuân thủ:** Trên Windows 11, `FOFX_RECYCLEONDELETE` **KHÔNG** tự ngăn xóa vĩnh viễn đối với file quá hạn mức Recycle Bin hoặc đường dẫn UNC, và `GetAnyOperationsAborted()` vẫn có thể trả `false` khi `PreDeleteItem` trả `E_ABORT`.

Do đó `WinFileOperationTrash::move_to_trash` thực thi **riêng từng tệp một** trên luồng STA chuyên dụng (`CoInitializeEx(COINIT_APARTMENTTHREADED)`) với đủ **5 lớp phòng vệ**:
1. **Lớp 1 — Tiền kiểm đường dẫn & ổ đĩa:** Từ chối ngay nếu đường dẫn tương đối, UNC (kể cả `\\?\UNC\...`), device namespace, ADS (`:`), không phải tệp thường (P0 từ chối thư mục), là reparse point/symlink/junction hoặc cloud placeholder, hoặc `GetDriveTypeW(volume_root) != DRIVE_FIXED` (chặn ổ mạng ánh xạ `Z:\` và ổ rời không bảo đảm). Chuẩn hóa bỏ tiền tố `\\?\` trước khi gọi `SHCreateItemFromParsingName` (vì `\\?\` gây lỗi `0x80070057`).
2. **Lớp 2 — Tiền kiểm hạn mức Thùng rác:** Đọc `NukeOnDelete` và `MaxCapacity` (MB) tại `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{VolumeGUID}`. Nếu `NukeOnDelete != 0` -> `Refused(RecycleBinDisabled)`; nếu không đọc được -> `Refused(CapacityUnknown)`; nếu kích thước tệp `>= MaxCapacity` -> `Refused(ExceedsRecycleBinQuota)`.
3. **Lớp 3 — Bộ cờ an toàn cho `IFileOperation::SetOperationFlags`:**
   `FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD | FOF_ALLOWUNDO | FOF_NO_CONNECTED_ELEMENTS | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI | FOFX_EARLYFAILURE`
   *(Cố ý **KHÔNG** bật `FOF_NOCONFIRMATION` để lưới `FOF_WANTNUKEWARNING` không bị trả lời "Yes" tự động; `FOF_NO_CONNECTED_ELEMENTS` ngăn xóa `page.htm` kéo theo `page_files/`.)*
4. **Lớp 4 — `IFileOperationProgressSink::PreDeleteItem`:** Kiểm tra `dwflags & (TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32) != 0` (`0x80`). Thiếu bit -> ghi lý do `PreDeleteVetoed` và trả `E_ABORT`.
5. **Lớp 5 — `IFileOperationProgressSink::PostDeleteItem` + `GetAnyOperationsAborted()`:**
   - Chỉ trả `TrashItemOutcome::Recycled` khi `hrDelete.is_ok()` **VÀ** `psiNewlyCreated.is_some()`.
   - Nếu `hrDelete.is_ok()` nhưng `psiNewlyCreated.is_none()` -> trả `PermanentlyDeleted`, log mức `error`, **dừng ngay phần còn lại của lô** (`Cancelled` cho các tệp sau).
   - Luôn gọi `GetAnyOperationsAborted()` (không dùng tên sai `GetFileOperationsAborted`).
   - Struct cài `#[windows_core::implement(IFileOperationProgressSink)]` dùng `Arc<Mutex<_>>` để thỏa `Send + Sync`.

#### D. Siêu dữ liệu tệp (`fs_meta.rs`)
- Nếu `hint.known_attributes` có bit `FILE_ATTRIBUTE_RECALL_ON_OPEN` (`0x00040000`), `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` (`0x00400000`) hoặc `FILE_ATTRIBUTE_OFFLINE` (`0x00001000`) -> trả về ngay với `RecallRisk::Possible`, **TUYỆT ĐỐI KHÔNG gọi `CreateFileW`**.
- Chuyển đường dẫn dài (`>= 248` ký tự) sang dạng extended `\\?\` trước khi gọi `CreateFileW`.
- Mở bằng `CreateFileW(access = 0, share = READ | WRITE | DELETE, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)`. Nếu gặp `ERROR_SHARING_VIOLATION` (ví dụ `swapfile.sys`) -> fallback sang `FindFirstFileExW` (trả `allocated_size: None, identity: None`).
- Lấy `FileAttributeTagInfo`: đặt `is_name_surrogate = (reparse_tag & 0x2000_0000) != 0` để phân biệt junction/symlink với reparse point của OneDrive.
- Lấy `FileStandardInfo`: đọc `AllocationSize` làm `allocated_size: Some(u64)` (bỏ hẳn `GetCompressedFileSizeW`).
- Lấy `FileIdInfo`: tạo `FileUniqueId { volume_serial, file_id: u128 }` (tương thích cả NTFS và ReFS/Dev Drive), tách `link_count` ra ngoài khóa `Eq`/`Hash`.

#### E. Mạng LAN & Mobile Hotspot (`network.rs`)
- Gọi `GetAdaptersAddresses(AF_INET.0 as u32, GAA_FLAG_INCLUDE_GATEWAYS, ...)` với buffer căn 8 byte (`Vec<u64>`, khởi đầu 16 KiB, retry tối đa 3 lần khi `ERROR_BUFFER_OVERFLOW`).
- Duyệt từng địa chỉ unicast IPv4 ở trạng thái `IpDadStatePreferred` trên adapter `IfOperStatusUp`; loại bỏ `127.0.0.0/8`, `0.0.0.0`, multicast, broadcast.
- Thứ tự phân loại (kiểm tra từ trên xuống):
  1. `169.254.0.0/16` -> `AdapterKind::LinkLocalOnly` (không bao giờ chọn mặc định).
  2. Mô tả khớp `Microsoft Wi-Fi Direct Virtual Adapter` (đang Up có IPv4) -> **`AdapterKind::MobileHotspot`** *(xét TRƯỚC danh sách từ khóa ảo!)*.
  3. Từ khóa VPN/Tunnel/Ảo (`WSL`, `Tailscale`, `WireGuard`, `TAP-Windows`, `Wintun`, `ZeroTier`, `VMware`, `VirtualBox`, `Docker`, `Radmin`, `Bluetooth`) hoặc `IfType == IF_TYPE_TUNNEL` -> `AdapterKind::VirtualOrTunnel`.
  4. `vEthernet` **có default gateway** -> `AdapterKind::LanWithGateway` (Hyper-V External Switch); `vEthernet` không có gateway -> `AdapterKind::VirtualOrTunnel`.
  5. Còn lại có default gateway -> `LanWithGateway`, ngược lại -> `LanNoGateway`.
- Sắp xếp trả về theo `(kind ASC, metric ASC, if_index ASC)`.

#### F. Cấu hình Popup (`window_util.rs`) & Sự kiện Power (`power.rs`)
- `configure_popup(window: WindowHandle<'_>)`: kiểm tra biến thể `RawWindowHandle::Win32(h)`, xác minh `IsWindow`, PID và thread hiện tại trước khi giữ nguyên style cũ + thêm `WS_EX_TOOLWINDOW` bằng `GetWindowLongPtrW`/`SetWindowLongPtrW` (xử lý chuẩn trường hợp trả về `0` hợp lệ qua `GetLastError`).
- `PowerMonitor`: đăng ký `PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK, ...)` (không phụ thuộc `WM_POWERBROADCAST` vì `HWND_MESSAGE` không nhận broadcast), phát `PowerEvent::Suspended` / `PowerEvent::Resumed` qua kênh để `quick-hub` đối soát lại chỉ mục khi máy tỉnh giấc.

---

## 6. Testing Strategy

- **Unit tests (`cargo test -p winkit-win --all-targets`):**
  - Validate `HotkeySpec` (từ chối tổ hợp rỗng / thiếu modifier / phím `F12` dành cho debugger).
  - Phân loại `AdapterKind` trên fixture giả lập đầy đủ: `Microsoft Wi-Fi Direct Virtual Adapter` (Mobile Hotspot), `vEthernet` có gateway vs không gateway, Wi-Fi/Ethernet, VPN có gateway, WSL, Bluetooth PAN, APIPA `169.254.x.x`.
  - Xử lý logic format loại trừ clipboard (`ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory = 0/1/corrupt`, `WinKit.ClipboardOrigin`, biên `262_144` byte UTF-8).
  - Tiền kiểm đường dẫn `SafeTrash` (từ chối UNC, `\\?\UNC\`, đường dẫn tương đối, ADS `:`, thư mục).
- **Integration tests trên Windows thật (`cargo test -p winkit-win --tests -- --ignored --test-threads=1`):**
  - `fs_meta_windows.rs`: hardlink trong `%TEMP%` (cùng `FileUniqueId`, `link_count == 2`), junction (`is_name_surrogate == true`), file NTFS nén & sparse (`AllocationSize`), đường dẫn dài `> 260` ký tự, file đang bị mở với `share_mode = 0`.
  - `trash_windows.rs`:
    - Ca dương: chuyển file tạm vào Thùng rác -> xác minh `TrashItemOutcome::Recycled`, tìm đúng mục vừa tạo trong Thùng rác và **khôi phục đối chiếu nguyên bytes** (chỉ dọn đúng mục do test tạo, tuyệt đối không làm trống Thùng rác máy).
    - Ca âm: từ chối UNC, từ chối file sparse vượt `MaxCapacity` (`ExceedsRecycleBinQuota`) và **xác minh file nguồn còn nguyên**; xóa `page.htm` xác minh thư mục `page_files/` **vẫn còn nguyên**; trộn `[local, UNC]` không làm mất file local; file bị khóa trả `Failed`.
  - `hotkey_net_clip.rs`: `list_lan_interfaces()` không trả `127.0.0.1`; đăng ký `Ctrl+Alt+Shift+F24` (hoặc `F8`), đăng ký trùng với ID khác -> `HotkeyAlreadyRegistered`, rebind lỗi vẫn giữ phím cũ, shutdown join sạch không treo.

---

## 7. Boundaries

- **Always:**
  - Mọi khối `unsafe` đều có comment `// SAFETY:`.
  - Chỉ RAII `Drop` cho handle mình sở hữu; tuyệt đối không giải phóng handle mượn.
  - Luôn bọc `catch_unwind` tại WndProc và COM callback.
  - Giữ mọi build output trong `G:\Workspace\test` và xóa bản build cũ khi đóng gói.
- **Ask first:**
  - Nâng phiên bản `windows`/`windows-core` hoặc thêm crate ngoài mới.
  - Thay đổi signature của `SafeTrash`, `TrashItemOutcome`, `WinPathMeta`, `LanInterface`, `HotkeyManager`.
- **Never:**
  - Import `winkit-core`, `slint`, hoặc `tokio` vào `winkit-win`.
  - Bật `FOF_NOCONFIRMATION` chung với luồng xóa an toàn hoặc gọi `std::fs::remove_file` làm fallback.
  - Trả `Recycled` khi `PostDeleteItem` nhận `psiNewlyCreated == null`.
  - Mở `CreateFileW` khi `EntryHint` đã có `FILE_ATTRIBUTE_RECALL_ON_OPEN`.
  - Yêu cầu quyền Administrator (UAC) cho bất kỳ API P0 nào.

---

## 8. Success Criteria

- [ ] `cargo build -p winkit-win`, `cargo test -p winkit-win --all-targets`, `cargo clippy -p winkit-win --all-targets -- -D warnings`, `cargo fmt --all -- --check` pass sạch.
- [ ] Integration tests (`--ignored`) pass trên Windows 10/11 (khôi phục đúng bytes từ Thùng rác, chặn mất dữ liệu ở ca vượt quota/UNC/`page.htm`, hardlink/junction/long path, hotkey rebind & shutdown sạch).
- [ ] `cargo metadata` xác nhận `winkit-win` **không có dependency trực tiếp** tới `winkit-core`, `slint` hay `tokio`.
- [ ] Cổng an toàn trước khi bật xóa thật ở `disk-radar`: mọi ca dương/âm của `SafeTrash` được xác minh trên tài khoản thường (Windows 10 & Windows 11).
