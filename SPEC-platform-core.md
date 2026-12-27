# Spec: platform-core (`crates/winkit-core`)

> **Trạng thái:** Bản chuẩn v2 (đã qua phản biện chéo & kiểm chứng biên dịch bởi **Codex `gpt-6.3-astra`** và **Claude Opus 5.6 `high`**)
> **Tham chiếu bản đồ:** [CAPABILITY-MAP.md](./CAPABILITY-MAP.md) (`module id: platform-core`)
> **Chữ ký công khai đầy đủ:** [docs/CONTRACTS-M1.md](./docs/CONTRACTS-M1.md)

---

## 1. Objective

Xây dựng crate lõi **`winkit-core`** đóng vai trò lớp hợp đồng (*in-process plug-in architecture* theo mẫu microkernel) cho toàn bộ nền tảng `WinKit`:
- Định nghĩa đầy đủ các kiểu dữ liệu trao đổi (`ActionPayload`, `ActionOutcome`, `ActionError`, `JobError`, `ViewId`, `CommandItem`) để mọi module tính năng (`quick-hub`, `disk-radar`, `lan-drop`, `sample-plugins`) liên thông qua **Action Chaining** mà **không import lẫn nhau**.
- Chuẩn hóa vòng đời plug-in (`WinKitPlugin`), cơ chế đăng ký tĩnh (`PluginRegistryBuilder` -> `Arc<PluginRegistry>` với `start_all`/`stop_all` có rollback), giao diện tìm kiếm đồng bộ trên pool riêng (`CommandProvider` + `ResultSink`), và giao diện hành động không chặn UI (`ActionHandler`).
- Cung cấp **`JobManager`** dùng kho snapshot có `revision` làm nguồn sự thật + kênh `broadcast<JobSnapshot>` thông báo cập nhật, giới hạn đồng thời, hủy hợp tác, bọc `catch_unwind` tránh abort tiến trình, và lưu báo cáo lỗi từng tệp.
- Cung cấp bộ chuẩn hóa và chấm điểm tìm kiếm **tiếng Việt** (`fold_into`, `accent_key`, `PreparedQuery`) tối ưu cho 500.000 mục, xử lý đúng `đ/Đ/Ð/Ɖ` và `NFC`/`NFD`.

**Yêu cầu bất biến:** `winkit-core` **không có dependency trực tiếp** tới `slint`, `windows`, `windows-core` hay bất kỳ crate tính năng nào; 100% kiểm thử được ở chế độ headless.

---

## 2. Tech Stack

- **Ngôn ngữ:** Rust `edition = "2024"`, toolchain workspace **`>= 1.95`** (đồng bộ yêu cầu của `Slint 1.19.1`; riêng `winkit-core` giữ tương thích cú pháp 2024 chuẩn).
- **Dependencies trực tiếp (`crates/winkit-core/Cargo.toml`):**
  - `tokio = { version = "1", features = ["rt", "sync", "time"] }` *(chỉ bật `rt-multi-thread`, `macros`, `test-util` trong `[dev-dependencies]`)*
  - `tokio-util = { version = "0.7", features = ["rt"] }` (`CancellationToken`, `TaskTracker`)
  - `rayon = "1"` (thread pool CPU chuyên biệt, giới hạn luồng bằng `std::thread::available_parallelism()`)
  - `unicode-normalization = "0.1"` (`NFC` / `NFD`)
  - `memchr = "2"` (`memmem::Finder` tăng tốc lọc chuỗi con trên 500k mục)
  - `thiserror = "2"`
  - `tracing = "0.1"`
  - `serde = { version = "1", features = ["derive", "rc"], optional = true }`

---

## 3. Commands

```powershell
# Biên dịch crate lõi
cargo build -p winkit-core

# Chạy toàn bộ unit test, integration test và doc-test (cả có và không có feature serde)
cargo test -p winkit-core --all-targets
cargo test -p winkit-core --doc
cargo test -p winkit-core --features serde --all-targets

# Kiểm tra lint nghiêm ngặt
cargo clippy -p winkit-core --all-targets -- -D warnings

# Kiểm tra định dạng
cargo fmt --all -- --check

# Sau khi hoàn tất build phát hành app, dùng scripts/build.ps1 để xuất vào dist\ và dọn target\
```

---

## 4. Project Structure

```text
crates/winkit-core/
├── Cargo.toml
├── src/
│   ├── lib.rs          # Public API exports & tài liệu kiến trúc crate
│   ├── payload.rs      # ViewId, ActionPayload, ImageData, ActionDescriptor, ActionRisk
│   ├── error.rs        # ActionError, PluginError, RegistryError, JobError, SpawnError
│   ├── query.rs        # Query, QueryId, CommandItem, ResultSink, QueryCoordinator
│   ├── jobs.rs         # JobId, JobStatus, JobProgress, JobReport, JobSnapshot, JobContext, JobManager
│   ├── plugin.rs       # PluginManifest, PluginContext, CommandProvider, ActionHandler, WinKitPlugin
│   ├── registry.rs     # PluginRegistryBuilder, PluginRegistry, ActionRegistry
│   └── vietnamese.rs   # fold_vietnamese(), fold_into(), accent_key(), PreparedQuery, score_vietnamese_match()
└── tests/
    ├── registry_and_lifecycle.rs
    ├── job_manager.rs
    ├── query_coordinator.rs
    └── vietnamese_search.rs
```

---

## 5. Core API Contract & Behavioral Specification

### Quy ước mã nguồn & xử lý panic
- Workspace **bắt buộc dùng `panic = "unwind"`** (không dùng `panic = "abort"` ở cấu hình release, vì `JobManager`, `QueryCoordinator` và `ActionRegistry::execute` cần bọc `std::panic::catch_unwind` để lỗi ở một plugin/tác vụ không làm sập cả ứng dụng).
- Kích hoạt lint `#![deny(clippy::unwrap_used, clippy::expect_used)]` ở cấp crate (`#[cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]`).
- **Quy tắc định danh (ID):**
  - `plugin_id`: khớp regex `^[a-z][a-z0-9_-]*$` (không chứa dấu `.`).
  - `command_id` & `action_id`: khớp regex `^[a-z][a-z0-9_-]*\.[a-z][a-z0-9_-]*$` và phần tiền tố trước dấu `.` **bắt buộc trùng `manifest().id`**.
  - Mọi `plugin_id`, `command_id`, `action_id` phải **duy nhất toàn cục** trong `PluginRegistry`.

### 5.1 Kiểu dữ liệu & Lỗi (`payload.rs`, `error.rs`)

```rust
use std::path::PathBuf;
use std::sync::Arc;

pub type ViewId = &'static str;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageData {
    width: u32,
    height: u32,
    rgba8: Arc<[u8]>,
}

impl ImageData {
    pub const MAX_BYTES: usize = 32 * 1024 * 1024; // 32 MiB

    /// Kiểm tra `width * height * 4` bằng checked arithmetic và giới hạn `MAX_BYTES`.
    pub fn new(width: u32, height: u32, rgba8: Arc<[u8]>) -> Result<Self, ActionError>;
    pub fn width(&self) -> u32;
    pub fn height(&self) -> u32;
    pub fn rgba8(&self) -> &[u8];
}

#[non_exhaustive]
#[derive(Debug, Clone)]
pub enum ActionPayload {
    /// Lệnh không kèm dữ liệu, ví dụ "Mở Thùng rác".
    Empty,
    Files(Arc<[PathBuf]>),
    Text(Arc<str>),
    Image(Arc<ImageData>),
    /// `started_at`: Windows FILETIME UTC (đơn vị 100 ns kể từ 1601-01-01) để tránh nhầm PID tái sử dụng.
    Process { pid: u32, started_at: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionRisk {
    Safe,
    ModifiesState,
    Destructive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionDescriptor {
    pub id: &'static str,
    pub label: String,
    pub subtitle: Option<String>,
    pub icon_key: &'static str,
    pub risk: ActionRisk,
}

#[non_exhaustive]
#[derive(Debug, Clone)]
pub enum ActionOutcome {
    Done { message: Option<String> },
    /// App chép chuỗi vào clipboard rồi báo "Đã sao chép".
    CopyText(String),
    Navigate { view: ViewId, payload: Option<ActionPayload> },
    Started(JobId),
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ActionError {
    #[error("hành động không hỗ trợ dữ liệu đầu vào: {0}")]
    UnsupportedPayload(String),
    #[error("{message}")]
    UserRecoverable {
        message: String,
        hint: Option<String>,
    },
    #[error("lỗi nội bộ khi thực thi hành động: {0}")]
    Internal(String),
    #[error("hành động gặp sự cố bất ngờ (panic): {0}")]
    Panicked(String),
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    #[error("{message}")]
    UserRecoverable {
        message: String,
        hint: Option<String>,
    },
    #[error("lỗi hạ tầng khi chạy tác vụ: {0}")]
    Internal(String),
    #[error("tác vụ gặp sự cố bất ngờ (panic): {0}")]
    Panicked(String),
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpawnError {
    #[error("hàng đợi tác vụ đã đầy")]
    QueueFull,
    #[error("hệ thống đang tắt, không nhận thêm tác vụ")]
    ShuttingDown,
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PluginError {
    #[error("khởi động plugin '{plugin_id}' thất bại: {reason}")]
    StartFailed { plugin_id: String, reason: String },
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegistryError {
    #[error("định danh không hợp lệ '{id}': {reason}")]
    InvalidId { id: String, reason: String },
    #[error("trùng định danh '{id}'")]
    DuplicateId { id: String },
    #[error("định danh '{member_id}' không khớp tiền tố plugin '{plugin_id}'")]
    NamespaceMismatch { plugin_id: String, member_id: String },
    #[error("không tìm thấy hành động '{id}'")]
    ActionNotFound { id: String },
}
```

### 5.2 Hợp đồng Plugin & Registry (`plugin.rs`, `registry.rs`)

```rust
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginManifest {
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub description: &'static str,
}

/// Clone rẻ (ruột là Arc). KHÔNG ĐƯỢC chứa `Arc<PluginRegistry>` để tránh chu trình Arc.
/// KHÔNG ĐƯỢC chứa Slint, HWND hay COM object.
#[derive(Clone)]
pub struct PluginContext {
    jobs: Arc<JobManager>,
    shutdown: CancellationToken,
}

impl PluginContext {
    pub fn jobs(&self) -> &Arc<JobManager>;
    pub fn shutdown_token(&self) -> &CancellationToken;
}

pub trait ActionHandler: Send + Sync {
    fn id(&self) -> &'static str;

    /// Thuần bộ nhớ, CẤM I/O đĩa hoặc mạng. Trả về `None` nếu không hỗ trợ `payload`.
    /// `ActionDescriptor.id` phải khớp `self.id()`.
    fn describe(&self, payload: &ActionPayload) -> Option<ActionDescriptor>;

    /// Trả về nhanh (non-blocking). Tác vụ nặng clone `ctx.jobs()` và gọi
    /// `spawn_blocking` / `spawn_async` để trả `ActionOutcome::Started(job_id)`.
    fn execute(
        &self,
        ctx: &PluginContext,
        payload: ActionPayload,
    ) -> Result<ActionOutcome, ActionError>;
}

pub trait CommandProvider: Send + Sync {
    fn id(&self) -> &'static str;

    /// Chạy đồng bộ trên pool tìm kiếm riêng (chỉ tra cấu trúc bộ nhớ).
    /// Kiểm tra `cancel.is_cancelled()` ít nhất mỗi 4.096 mục, tự giữ top-K cục bộ (khuyến nghị 200).
    /// Provider bất đồng bộ trong tương lai có thể clone `sink` + `cancel` và tự spawn.
    fn query(&self, q: &Query, sink: &ResultSink, cancel: &CancellationToken);
}

pub trait WinKitPlugin: Send + Sync {
    /// Phải chạy được TRƯỚC `start()` và không có side effect.
    fn manifest(&self) -> &PluginManifest;
    fn start(&self, ctx: &PluginContext) -> Result<(), PluginError>;
    /// Phải idempotent (gọi nhiều lần không lỗi), ngừng producer & giải phóng tài nguyên nội bộ.
    fn stop(&self);
    /// Phải chạy được TRƯỚC `start()` và không có side effect.
    fn commands(&self) -> Vec<Arc<dyn CommandProvider>>;
    /// Phải chạy được TRƯỚC `start()` và không có side effect.
    fn actions(&self) -> Vec<Arc<dyn ActionHandler>>;
}
```

**Quy tắc vòng đời & thực thi trong `PluginRegistry`:**
1. `PluginRegistryBuilder::register(plugin: Arc<dyn WinKitPlugin>)` thu thập plugin; `.build()` gọi `manifest()`, `commands()`, `actions()` đúng 1 lần, kiểm tra regex + namespace + trùng ID và trả về `Arc<PluginRegistry>` bất biến.
2. `PluginRegistry::start_all(&self, ctx: &PluginContext) -> Result<(), PluginError>` gọi `start()` tuần tự theo thứ tự đăng ký. Nếu plugin thứ `k` lỗi -> hủy các job vừa tạo, gọi `stop()` ngược từ `k-1` về `0` rồi trả `Err`.
3. Trình tự thoát ứng dụng (do `winkit-app` điều phối ngoài UI thread): đóng nhận query mới -> `JobManager::shutdown(grace)` -> `registry.stop_all()` ngược thứ tự -> tắt `tokio` runtime bằng `shutdown_timeout`.
4. `PluginRegistry::actions_for(&self, payload: &ActionPayload) -> Vec<ActionDescriptor>` giữ thứ tự đăng ký xác định, bỏ qua handler trả `None`, và xác minh `descriptor.id == handler.id()`.
5. `PluginRegistry::execute_action(&self, action_id: &str, ctx: &PluginContext, payload: ActionPayload) -> Result<ActionOutcome, ActionError>`:
   - Tìm `handler` theo `action_id` (không thấy -> `ActionError::Internal`).
   - Gọi lại `handler.describe(&payload)` trước khi chạy (nếu `None` -> trả `ActionError::UnsupportedPayload`).
   - Bọc `handler.execute(ctx, payload)` trong `std::panic::catch_unwind(AssertUnwindSafe(...))` -> ánh xạ panic sang `ActionError::Panicked`.
   - Tầng UI chịu trách nhiệm hiển thị xác nhận người dùng khi `ActionDescriptor.risk == ActionRisk::Destructive` (kể cả khi đó là `default_action_id`).

### 5.3 Truy vấn & Điều phối tìm kiếm (`query.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct QueryId(pub u64);

#[derive(Debug, Clone)]
pub struct Query {
    pub id: QueryId,
    pub raw: Arc<str>,
    pub prepared: Option<PreparedQuery>,
    pub limit: usize, // mặc định 50 cho UI
}

#[derive(Debug, Clone)]
pub struct CommandItem {
    /// Khóa ổn định (ví dụ "<provider_id>:<unique_item_id>") để UI giữ dòng đang chọn khi danh sách cập nhật.
    pub key: String,
    pub provider_id: &'static str,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon_key: &'static str,
    pub score: u32,
    pub payload: Option<ActionPayload>,
    pub default_action_id: Option<&'static str>,
}
```

- **`ResultSink` (`Clone + Send + 'static`):**
  - Gắn cứng `QueryId` khi tạo; không tin `QueryId` do provider truyền.
  - `sink.push(item: CommandItem) -> bool`: kiểm tra `query_id == active_query_id && !cancel.is_cancelled()` trong bước commit; trả `false` nếu đã cũ/hủy/đóng.
  - **Tín hiệu hoàn tất truy vấn:** Khi bản clone cuối cùng của `ResultSink` cho một `QueryId` bị drop, bộ điều phối phát sự kiện `QueryCompleted(QueryId)` để UI biết thời điểm chính xác hiển thị *"Không có kết quả"*.
- **`QueryCoordinator`:**
  - Chạy trên **pool tìm kiếm riêng** (ví dụ `rayon::ThreadPool` chuyên dụng 2–4 luồng, hoàn toàn tách biệt với pool quét đĩa của `JobManager` và không dùng `tokio::spawn_blocking`).
  - Mỗi lần người dùng gõ phím mới: tăng `QueryId`, hủy `CancellationToken` của truy vấn trước, thay thế truy vấn đang chờ (không xếp FIFO vô hạn).
  - Bọc `catch_unwind` quanh từng `provider.query(...)`.
  - Hợp nhất top-K có thứ tự tie-break xác định: `(score DESC, provider_order ASC, key ASC)`.

### 5.4 Quản lý tác vụ nền (`jobs.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JobId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobProgress {
    pub done: u64,
    pub total: Option<u64>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobFailedItem {
    pub target: String, // Đường dẫn / tên mục (giới hạn độ dài chuỗi)
    pub code: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobReport {
    pub summary: String,
    pub succeeded_count: u64,
    pub skipped_count: u64,
    pub failed_count: u64,
    /// Vòng đệm lưu tối đa 100 lỗi gần nhất để tránh phình RAM.
    pub failed_items: Vec<JobFailedItem>,
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobStatus {
    Queued,
    Running(JobProgress),
    Succeeded(JobReport),
    Failed { error: JobError, partial_report: Option<JobReport> },
    Cancelled { partial_report: Option<JobReport> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSnapshot {
    pub id: JobId,
    pub rev: u64,
    pub label: Arc<str>,
    pub status: JobStatus,
}
```

**Chốt kiến trúc `JobManager` (đã giải quyết dứt điểm Open Question 1):**
- **Khởi tạo:** `JobManager::new(tokio_handle: tokio::runtime::Handle, config: JobManagerConfig)` — nhận `Handle` tường minh để gọi từ UI thread không bao giờ panic *"there is no reactor running"*.
- **Nguồn sự thật & Thông báo cập nhật:**
  - `JobManager` duy trì kho snapshot trong bộ nhớ có `rev: u64` tăng đơn điệu (giữ tối đa 64 job đã kết thúc chưa/đã ACK gần nhất; admission control giới hạn tổng job chưa hoàn tất).
  - Kênh thông báo: `tokio::sync::broadcast<JobSnapshot>` (dung lượng `256`).
  - **Quy tắc cho consumer (UI/bench):** gọi `subscribe()` trước -> đọc `snapshots()`. Bỏ mọi event có `rev <= last_seen_rev` của cùng `JobId`. Nếu nhận `RecvError::Lagged` -> gọi lại `snapshots()` đồng bộ toàn bộ. UI gọi `ack_terminal(id, rev)` sau khi đã hiển thị kết quả cuối.
  - **Cam kết chính xác:** *Trạng thái cuối luôn đọc được từ `snapshot(id)` / `snapshots()`; bộ throttle `100 ms` không bao giờ bỏ qua sự kiện chuyển sang trạng thái cuối.*
- **Phân loại tác vụ & chống abort:**
  - `spawn_blocking<F>(label, f)` *(với `F: FnOnce(JobContext) -> Result<JobReport, JobError> + Send + 'static`)*: chờ semaphore `max_bg_workers` (mặc định `(available_parallelism / 2).clamp(1, 4)`), thực thi trên `tokio_handle.spawn_blocking` bọc `catch_unwind`. Khi cần song song dữ liệu, worker dùng `job_ctx.cpu_pool().install(...)` (pool `rayon` riêng có panic handler dự phòng, **tuyệt đối không** dùng `rayon::spawn` làm hàng đợi job để tránh `Rayon: detected unexpected panic; aborting`).
  - `spawn_async<F, Fut>(label, f)`: chạy trên `tokio_handle.spawn` (bọc `AssertUnwindSafe` / giám sát `JoinHandle::await` để bắt panic thành `JobError::Panicked`), **không chiếm slot** `max_bg_workers` để dịch vụ chạy dài như server HTTP `lan-drop` không chặn tác vụ quét đĩa.
- **Chuyển trạng thái nguyên tử:** `Queued -> Running -> Terminal` hoặc `Queued -> Cancelled` (hủy job đang `Queued` chuyển sang `Cancelled` ngay lập tức). Trạng thái terminal đầu tiên thắng và bất biến; mọi progress đến muộn đều bị bỏ qua. Lỗi từng file là dữ liệu trong `JobReport` (thành công một phần -> `Succeeded(report)` có `failed_count > 0`; lỗi toàn cục/hạ tầng -> `Failed`).

### 5.5 Chuẩn hóa & Chấm điểm tiếng Việt (`vietnamese.rs`)

- **Quy tắc gập dấu (`fold_into(input: &str, out: &mut String)` & `fold_vietnamese(input: &str) -> String`):**
  1. `out.clear()`.
  2. Chuẩn hóa sang `NFD`.
  3. Loại bỏ các ký tự dấu tổ hợp Latin trong khoảng `'\u{0300}'..='\u{036F}'` *(không dùng `char::is_combining` không tồn tại, và giới hạn chuẩn Latin mark để không phá hỏng hệ chữ/emoji ngoài phạm vi)*.
  4. Ánh xạ tường minh **`'đ' | 'Đ' | 'Ð' (U+00D0) | 'ð' (U+00F0) | 'Ɖ' (U+0189) | 'ɖ' (U+0256)` -> `'d'`**.
  5. Chuyển thường bằng `char::to_lowercase()`.
- **Khóa đúng dấu (`accent_key(input: &str) -> String`):** Chuẩn hóa sang `NFC` rồi chuyển thường (`to_lowercase()`). *(Ghi nhận cho P0: `hoà` và `hòa` khác vị trí dấu sau NFC nên khớp ở tầng không dấu; được ghi rõ trong test.)*
- **API hiệu năng cao cho 500k mục:**
  - `PreparedQuery::new(raw: &str) -> Option<Self>`: tạo 1 lần mỗi truy vấn (lưu `accent_key`, `folded_key`, cờ `has_diacritics: bool`, `memchr::memmem::Finder` cho lọc nhanh). Trả `None` nếu `folded_key` rỗng sau khi `trim()` (kể cả chuỗi toàn dấu rời).
  - `PreparedQuery::score(&self, target_accent: &str, target_folded: &str) -> Option<u32>`: không cấp phát heap trong vòng lặp 500k mục.
  - `score_vietnamese_match(query: &str, target: &str) -> Option<u32>`: hàm tiện ích cho test và chuỗi lẻ.
- **Thang điểm thống nhất cho mọi `CommandProvider`:**

| Vị trí khớp | Khớp không dấu (`folded`) | Khớp đúng dấu (`accent`, khi query có dấu) |
|---|---:|---:|
| Trùng toàn bộ | `400` | `800` |
| Tiền tố (prefix) | `300` | `700` |
| Đầu từ (ký tự trước không phải `alphanumeric`, gồm khoảng trắng, `_`, `-`, `.`) | `200` | `600` |
| Chuỗi con (substring) | `100` | `500` |

  - Cộng thưởng độ gọn: `+ (50 - min(49, extra_chars))`.
  - Nếu query **không có dấu** nhưng khớp nguyên dạng với `target_accent` -> cộng thêm `+50`.
  - Lấy hạng cao nhất đạt được.

---

## 6. Testing Strategy

- **Unit & Integration tests (`cargo test -p winkit-core --all-targets`):**
  - `vietnamese_search.rs`:
    - `Hợp đồng` <-> `dong` (cả `NFC`, `NFD`, và bán tổ hợp `ê` + `\u{0323}`).
    - `Ðà Nẵng` (`U+00D0`) và `Ɖà Nẵng` (`U+0189`) -> `da nang`.
    - `đồng` khớp `Hợp đồng` (600+ bonus) **cao hơn hẳn** `Dòng sông` (200+ bonus).
    - Ghi nhận rõ hành vi `hoà` vs `hòa` (khớp tầng không dấu).
    - Query rỗng, chỉ có khoảng trắng, chỉ có dấu tổ hợp rời -> `None`.
    - `fold_into` tái sử dụng buffer không rò rỉ dữ liệu lần gọi trước.
  - `registry_and_lifecycle.rs`:
    - Đăng ký hợp lệ, từ chối trùng `plugin_id`/`command_id`/`action_id`, từ chối sai regex/namespace, từ chối `descriptor.id != handler.id()`.
    - Plugin thứ 2 lỗi khi `start_all` -> xác minh plugin thứ 1 được gọi `stop()` đúng thứ tự ngược.
    - `stop_all` idempotent; `execute_action` bắt panic thành `ActionError::Panicked` và từ chối payload không hỗ trợ.
  - `job_manager.rs` *(dùng `tokio::time::pause()` / clock giả, không sleep thật gây flaky CI)*:
    - Chạy `spawn_blocking` (kể cả có `cpu_pool().install`) và `spawn_async` từ luồng ngoài `tokio`.
    - Panic trong blocking closure, trong `cpu_pool().install`, và trong async future -> đều ra `JobStatus::Failed { error: JobError::Panicked(_), .. }`, process không abort.
    - Hủy job đang `Queued` -> ra `Cancelled` ngay; hủy job đang chạy -> ra `Cancelled` kèm `partial_report`; đua cancel vs hoàn tất -> trạng thái đầu tiên thắng, progress muộn bị bỏ qua.
    - Bắn 5.000 progress update trong cùng cửa sổ < 100 ms -> throttle đúng tần suất, terminal luôn đọc được qua `snapshot(id)`; consumer bị `Lagged` đồng bộ lại đủ qua `snapshots()`.
    - Vượt cap 100 `failed_items` -> `failed_count` vẫn đếm chính xác tổng lỗi, `failed_items.len() == 100`.
  - `query_coordinator.rs`:
    - `ResultSink` bỏ toàn bộ kết quả của `QueryId` cũ; khi provider xong (drop sink) phát đúng `QueryCompleted`; provider panic không làm mất kết quả của provider khác.

---

## 7. Boundaries

- **Always:**
  - Chạy `cargo test -p winkit-core --all-targets`, `cargo test -p winkit-core --doc`, `cargo clippy -p winkit-core --all-targets -- -D warnings`, `cargo fmt --all -- --check` trước khi coi là hoàn tất.
  - Giữ `ActionHandler::describe` thuần bộ nhớ, không I/O.
  - Bọc `catch_unwind` ở mọi biên gọi plugin/job/provider.
  - Giữ toàn bộ build/cache trong `G:\Workspace\test` và xóa bản build cũ khi đóng gói bằng `scripts/build.ps1`.
- **Ask first:**
  - Thêm dependency crate ngoài mới vào `crates/winkit-core/Cargo.toml`.
  - Thay đổi chữ ký công khai của các trait/struct ở mục 5.
- **Never:**
  - Thêm dependency trực tiếp từ `winkit-core` tới `slint`, `windows`, `windows-core` hoặc các crate feature (`winkit-quick-hub`, `winkit-disk-radar`, `winkit-lan-drop`, `winkit-plugins`).
  - Đặt `Arc<PluginRegistry>` vào `PluginContext`.
  - Dùng `rayon::spawn` làm hàng đợi job hoặc chuyển workspace sang `panic = "abort"`.

---

## 8. Success Criteria

- [ ] Toàn bộ lệnh ở mục 3 pass 0 lỗi, 0 cảnh báo (kể cả `--features serde` và `--doc`).
- [ ] `cargo metadata` xác nhận `winkit-core` **không có dependency trực tiếp** tới `slint`, `windows`, `windows-core` hay `winkit-win`.
- [ ] Một plugin giả (fixture test) chạy thông suốt cả 3 nhánh `Done`, `Navigate`, `Started(JobId)` kèm progress, cancel và bắt panic mà không sập test runner.
- [ ] `PreparedQuery::score` pass toàn bộ ma trận test tiếng Việt (bao gồm `đ/Đ/Ð/Ɖ`, `NFC`/`NFD`, và thứ hạng `Hợp đồng` > `Dòng sông`).
