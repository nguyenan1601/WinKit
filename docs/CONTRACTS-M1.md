# Hợp đồng tích hợp Milestone 1

Bổ sung cho [SPEC-platform-core.md](../SPEC-platform-core.md) và [SPEC-win-bridge.md](../SPEC-win-bridge.md): chốt các chữ ký mà hai spec chưa ghi rõ, để bốn crate được viết song song. Tệp này chốt sau hai spec và đã gộp kết quả phản biện 3 trụ cột, nên khi hai nơi khác nhau thì theo tệp này. Mọi kiểu công khai được re-export ở gốc crate.

## winkit-core

```rust
#[derive(Debug, Clone)]
pub struct JobManagerConfig {
    pub max_bg_workers: usize,        // (available_parallelism / 2).clamp(1, 4)
    pub cpu_threads: usize,           // số luồng của cpu_pool, cùng mặc định
    pub max_active_jobs: usize,       // 256; vượt -> SpawnError::QueueFull
    pub progress_throttle: Duration,  // 100 ms
}
impl Default for JobManagerConfig { .. }

impl JobManager {
    pub fn new(handle: tokio::runtime::Handle, config: JobManagerConfig) -> Self;
    pub fn spawn_blocking<F>(&self, label: impl Into<Arc<str>>, f: F) -> Result<JobId, SpawnError>
    where F: FnOnce(JobContext) -> Result<JobReport, JobError> + Send + 'static;
    pub fn spawn_async<F, Fut>(&self, label: impl Into<Arc<str>>, f: F) -> Result<JobId, SpawnError>
    where F: FnOnce(JobContext) -> Fut + Send + 'static,
          Fut: Future<Output = Result<JobReport, JobError>> + Send + 'static;
    pub fn cancel(&self, id: JobId) -> bool;
    pub fn snapshot(&self, id: JobId) -> Option<JobSnapshot>;
    pub fn snapshots(&self) -> Vec<JobSnapshot>;            // theo JobId tăng dần
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<JobSnapshot>;
    pub fn ack_terminal(&self, id: JobId, rev: u64) -> bool;
    /// Ngừng nhận job, hủy tất cả, chờ tối đa `grace`. `true` nếu mọi job đã kết thúc.
    pub async fn shutdown(&self, grace: Duration) -> bool;
}

impl JobContext {  // Clone
    pub fn id(&self) -> JobId;
    pub fn progress(&self, progress: JobProgress);
    pub fn is_cancelled(&self) -> bool;
    pub fn cancel_token(&self) -> &CancellationToken;
    pub fn cpu_pool(&self) -> &rayon::ThreadPool;
    pub fn set_partial_report(&self, report: JobReport);    // dùng khi job bị hủy / lỗi
}
impl JobReport { pub fn push_failure(&mut self, item: JobFailedItem); } // đếm đủ, giữ 100 mục gần nhất
impl JobStatus { pub fn is_terminal(&self) -> bool; }

impl PluginContext { pub fn new(jobs: Arc<JobManager>, shutdown: CancellationToken) -> Self; }

impl PluginRegistryBuilder {
    pub fn new() -> Self;
    pub fn register(self, plugin: Arc<dyn WinKitPlugin>) -> Self;
    pub fn build(self) -> Result<Arc<PluginRegistry>, RegistryError>;
}
impl PluginRegistry {
    pub fn manifests(&self) -> &[PluginManifest];
    pub fn command_providers(&self) -> &[Arc<dyn CommandProvider>];
    pub fn start_all(&self, ctx: &PluginContext) -> Result<(), PluginError>;
    pub fn stop_all(&self);
    pub fn actions_for(&self, payload: &ActionPayload) -> Vec<ActionDescriptor>;
    pub fn execute_action(&self, id: &str, ctx: &PluginContext, payload: ActionPayload)
        -> Result<ActionOutcome, ActionError>;
}

#[non_exhaustive]
#[derive(Debug, Clone)]
pub enum QueryEvent {
    /// Ảnh chụp top-K hiện tại (thay toàn bộ danh sách cũ của cùng `id`).
    Results { id: QueryId, items: Vec<CommandItem> },
    Completed(QueryId),
}
pub type QueryEventSink = Arc<dyn Fn(QueryEvent) + Send + Sync>;

impl QueryCoordinator {
    /// `threads`: 2..=4. `on_event` được gọi từ luồng nền; UI tự chuyển về event loop.
    pub fn new(providers: Vec<Arc<dyn CommandProvider>>, threads: usize, on_event: QueryEventSink) -> Self;
    pub fn submit(&self, raw: &str, limit: usize) -> QueryId;
    pub fn cancel_active(&self);
}
```

`ActionPayload` có thêm biến thể `Empty` cho lệnh không kèm dữ liệu ("Mở Thùng rác", "Mở Disk Radar"). UI chạy `item.payload.unwrap_or(ActionPayload::Empty)`; action kiểu này chỉ `describe` ra `Some` với `Empty`, nên không lẫn vào menu `Tab` của tệp.

`ActionOutcome` có thêm `CopyText(String)`: app chép chuỗi vào clipboard rồi hiện toast "Đã sao chép". `Done { message }` chỉ hiện toast, không đụng clipboard.

Cam kết cho provider: `CommandProvider::query` luôn chạy trên một worker của `rayon::ThreadPool` tìm kiếm, nên provider được dùng `rayon::join` để chia việc. Không giữ khóa nào khi gọi `join`/`scope`/`install`. `PreparedQuery: Send + Sync`. `fold_into`, `accent_key`, `score_vietnamese_match`, `PreparedQuery` có ở gốc crate.

Closure của job trả về sau khi token đã hủy thì kết quả là `Cancelled { partial_report }`, với báo cáo lấy từ giá trị trả về nếu là `Ok`, nếu không thì từ `set_partial_report`. `Failed` cũng mang `partial_report` đã đặt.

`PreparedQuery` có thêm `folded(&self) -> &str`.

`Query::raw` giữ nguyên văn người dùng gõ. `VietText` cần chuỗi thô, kể cả khi `prepared` là `None`.

## winkit-win

```rust
bitflags thủ công: pub struct Modifiers(u32)  // CTRL, ALT, SHIFT, WIN; BitOr, contains(), is_empty()
pub struct VirtualKey(pub u16);
pub struct HotkeySpec { pub modifiers: Modifiers, pub key: VirtualKey }   // Copy, Eq, Hash
impl HotkeySpec { pub fn new(..) -> Result<Self, WinBridgeError>; }
impl FromStr for HotkeySpec   // "Ctrl+Alt+K", "Alt+Space", "Ctrl+Shift+F8" (không phân biệt hoa thường)
impl Display for HotkeySpec   // dạng chuẩn "Ctrl+Alt+K", parse lại được

pub struct MessageLoop;       // luồng "winkit-win-msg"; Drop tự shutdown
impl MessageLoop { pub fn start() -> Result<Arc<Self>, WinBridgeError>; pub fn shutdown(&self); /* idempotent */ }

pub struct HotkeyManager;
impl HotkeyManager {
    pub fn new(msg: &Arc<MessageLoop>) -> Result<(Self, Receiver<HotkeyEvent>), WinBridgeError>;
    pub fn rebind(&self, spec: HotkeySpec) -> Result<(), WinBridgeError>;   // lần đầu = đăng ký
    pub fn unregister(&self) -> Result<(), WinBridgeError>;
    pub fn current(&self) -> Option<HotkeySpec>;
}

pub struct ClipboardMonitor;  // khởi tạo ở trạng thái paused
impl ClipboardMonitor {
    pub fn new(msg: &Arc<MessageLoop>) -> Result<(Self, Receiver<ClipboardEvent>), WinBridgeError>;
    pub fn set_paused(&self, paused: bool);
}
pub fn write_clipboard_text(msg: &MessageLoop, text: &str) -> Result<(), WinBridgeError>;

pub struct PowerMonitor;
impl PowerMonitor { pub fn new() -> Result<(Self, Receiver<PowerEvent>), WinBridgeError>; }

pub struct WinFileOperationTrash;  // Default / new(); impl SafeTrash
// Một luồng STA sống suốt vòng đời đối tượng, Drop thì join. Mỗi tệp dùng IFileOperation và sink mới.
// Worker chết giữa chừng -> Indeterminate (không biết tệp đã bị chuyển hay chưa), không phải Failed.

// window_util: WindowHandle<'_> luôn là handle mượn, gọi trên luồng UI sở hữu cửa sổ
pub fn configure_popup(w: WindowHandle<'_>) -> Result<(), WinBridgeError>;
pub fn activate_window(w: WindowHandle<'_>) -> Result<(), WinBridgeError>;   // hiện + SetForegroundWindow
pub struct WindowChrome { pub dark: bool, pub rounded: bool }
pub fn apply_chrome(w: WindowHandle<'_>, c: WindowChrome) -> Result<(), WinBridgeError>;
    // DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE; Windows 10 không hỗ trợ thì bỏ qua êm
pub struct ScreenRect { pub x: i32, pub y: i32, pub width: i32, pub height: i32 }   // pixel vật lý
pub fn work_area_at_cursor() -> Result<ScreenRect, WinBridgeError>;

// SafeTrash chỉ so từng tệp với hạn mức; caller dùng hàm này để chặn cả lô vượt phần còn trống của Thùng rác.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecycleBinStatus { pub used_bytes: u64, pub item_count: u64, pub max_bytes: Option<u64> }
pub fn recycle_bin_status(path: &Path) -> Result<RecycleBinStatus, WinBridgeError>; // SHQueryRecycleBinW + MaxCapacity

// Mọi hàm nhận path (read_dir_entries, entry_hint, inspect_path…) phải chạy được với path dài hơn 260 ký tự.
// fs_meta: WinPathMeta có thêm `file_attributes: u32` và `last_write_100ns: u64` (FileBasicInfo, cùng handle)
pub fn inspect_file(file: &std::fs::File) -> Result<WinPathMeta, WinBridgeError>; // kiểm tra đúng handle đang đọc
/// Đọc hint bằng FindFirstFileExW, không mở tệp. Mọi path không đến từ listing phải qua đây trước inspect_path.
pub fn entry_hint(path: &Path) -> Result<EntryHint, WinBridgeError>;
pub struct DirEntryInfo {
    pub name: OsString, pub attributes: u32,
    pub reparse_tag: u32,             // 0 nếu không phải reparse point
    pub logical_size: u64,
    pub allocated_size: Option<u64>,  // None khi phải fallback
    pub last_write_100ns: u64,
    pub file_id: Option<u128>,        // None khi phải fallback
}
impl DirEntryInfo { pub fn is_dir(&self) -> bool; pub fn is_name_surrogate(&self) -> bool; pub fn recall_risk(&self) -> RecallRisk; }
/// GetFileInformationByHandleEx(FileIdExtdDirectoryInfo), fallback FindFirstFileExW. Bỏ "." và "..".
pub fn read_dir_entries(dir: &Path) -> Result<Vec<DirEntryInfo>, WinBridgeError>;

// known_folders: SHGetKnownFolderPath (đúng cả khi OneDrive chuyển hướng Documents/Desktop)
pub enum KnownFolder { Desktop, Documents, Downloads, Pictures, Music, Videos, LocalAppData, RoamingAppData }
pub fn known_folder(id: KnownFolder) -> Result<PathBuf, WinBridgeError>;

// shell: một luồng STA riêng "winkit-win-shell", không dùng chung với SafeTrash; trả về ngay sau khi gửi lệnh.
// Lỗi thấy trước được (không tồn tại, không phải thư mục) trả về cho caller; lỗi shell về sau chỉ ghi log.
pub fn open_path(path: &Path) -> Result<(), WinBridgeError>;
pub fn open_folder(dir: &Path) -> Result<(), WinBridgeError>;
pub fn reveal_in_explorer(path: &Path) -> Result<(), WinBridgeError>;
// open_recycle_bin() cũng chạy trên luồng này.

// dialogs: IFileOpenDialog trên luồng STA riêng, trả về ngay. `owner` là handle mượn, chỉ dùng làm cửa sổ cha.
// Người dùng bấm Hủy -> nhận Vec rỗng / None. Chỉ trả mục có đường dẫn hệ tệp thật.
pub fn pick_files(owner: WindowHandle<'_>, title: &str) -> Result<Receiver<Vec<PathBuf>>, WinBridgeError>;
pub fn pick_folder(owner: WindowHandle<'_>, title: &str) -> Result<Receiver<Option<PathBuf>>, WinBridgeError>;
/// (ngày, giờ) dạng DOS theo giờ địa phương, cho mốc thời gian trong ZIP. None nếu ngoài 1980–2107.
pub fn filetime_to_local_dos(last_write_100ns: u64) -> Option<(u16, u16)>;

pub struct SingleInstance;
impl SingleInstance {
    /// `None` nếu đã có bản khác chạy; khi đó bản đang chạy nhận `on_second_launch` (gọi từ luồng nền).
    pub fn acquire(name: &str, on_second_launch: impl Fn() + Send + 'static)
        -> Result<Option<Self>, WinBridgeError>;
}
```

Cam kết chung: `ClipboardMonitor: Send + Sync`, `PowerMonitor: Send`; drop thì `Receiver` ngắt kết nối. `WinBridgeError::Os { code }` mang mã Win32 gốc (2, 3, 5, 267…) khi lỗi đến từ Win32, và HRESULT chỉ khi lỗi đến từ COM. `DirEntryInfo` không `#[non_exhaustive]`.

## winkit-plugins

```rust
pub struct VietTextPlugin;  // Default; manifest id "viet-text"
pub fn read_vnd_amount(amount: u128) -> String;          // "một triệu hai trăm nghìn đồng"
pub fn parse_amount(input: &str) -> Option<u128>;        // "1.200.000", "1,200,000đ", "1200000 vnd"
pub fn convert_vni_to_unicode(input: &str) -> String;    // kết quả NFC
pub fn convert_tcvn3_to_unicode(input: &str) -> String;
pub enum LegacyEncoding { Vni, Tcvn3 }
pub fn detect_legacy_encoding(input: &str) -> Option<LegacyEncoding>;  // thận trọng: nghi ngờ -> None
```

Provider `viet-text.convert`. Action, theo đúng thứ tự: `viet-text.read-money`, `viet-text.from-vni`, `viet-text.from-tcvn3`. Mỗi action trả `CopyText(kết quả)`, nên plugin không cần `winkit-win`.

Mọi ID dùng kebab-case.

Với chuỗi số tiền, `CommandItem.title` là kết quả đọc thành chữ, `payload = Text(chuỗi gốc)` và `default_action_id = Some("viet-text.read-money")`.

## ViewId

`"quick-hub"`, `"disk-radar"`, `"lan-drop"`, `"settings"`; app hiện toast khi gặp giá trị lạ.
