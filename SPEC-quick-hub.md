# Spec: quick-hub (`crates/winkit-quick-hub`)

> **v2.** Hợp đồng nền: [CONTRACTS-M1](./docs/CONTRACTS-M1.md) (ưu tiên khi lệch), [platform-core](./SPEC-platform-core.md), [win-bridge](./SPEC-win-bridge.md). Ranh giới module: [CAPABILITY-MAP](./CAPABILITY-MAP.md).

## 1. Phạm vi

Plugin `quick-hub` gồm: tìm tệp theo tên tiếng Việt trên chỉ mục RAM tự cập nhật; lịch sử clipboard văn bản trên SQLite, tắt mặc định; và `HubSession`, trạng thái của popup (tìm, `Tab` nối hành động, xác nhận), chỉ biết `PluginRegistry`.

| Chỉ tiêu, 500.000 mục | Ngưỡng |
|---|---|
| `submit` tới `Completed` | p95 < 25 ms; đo riêng truy vấn 1 ký tự và từ 2 ký tự, lúc rảnh và lúc đang đối soát |
| Heap chỉ mục lúc nghỉ / đỉnh khi quét, đối soát, nén | ≤ 50 MB / ≤ 65 MB |
| Private working set toàn app, kể cả lúc đối soát | < 100 MB |

Ngoài P0: clipboard ảnh/tệp, tìm trong nội dung, lưu chỉ mục xuống đĩa (mở app thì quét lại, kết quả hiện dần), portable, root UNC.

Bất biến: `#![forbid(unsafe_code)]`, không `unwrap`/`expect` ngoài test, không phụ thuộc `slint`, `windows` hay crate tính năng khác.

## 2. Dependency

```toml
winkit-core, winkit-win, serde, thiserror, tokio-util, tracing   # .workspace = true
notify = { version = "9.0.1", default-features = false }
rayon = "1.12"                                                   # cùng bản với winkit-core
rusqlite = { version = "0.44.0", default-features = false, features = ["bundled"] }
# dev: tempfile = "3"; tokio (workspace) features rt-multi-thread, time
```

`bundled` cần trình biên dịch C: `.cargo/config.toml` đã trỏ llvm-mingw, CI dùng MSVC.

## 3. API cho `winkit-app`

Kiểu dữ liệu đều có `Debug, Clone` (kiểu so sánh được thêm `PartialEq, Eq`); enum trạng thái, sự kiện, lỗi và `HubEffect` có `#[non_exhaustive]`.

### 3.1 Cấu hình và cổng

```rust
/// App lưu xuống tệp cài đặt sau mỗi SettingsChanged. Serialize, Deserialize, #[serde(default)]
pub struct QuickHubSettings {
    pub roots: Option<Vec<PathBuf>>,           // None = mặc định (mục 4.5)
    pub excluded_dir_names: Vec<String>,       // thêm vào danh sách có sẵn
    pub excluded_paths: Vec<PathBuf>,
    pub clipboard_enabled: bool,               // false
    pub clipboard_max_entries: usize,          // 200; kẹp 1..=500
    pub clipboard_retention_days: Option<u32>, // Some(30)
}
pub struct QuickHubOptions { pub settings: QuickHubSettings, pub clipboard_db: PathBuf, pub tuning: IndexTuning }
impl QuickHubOptions {
    /// clipboard_db = known_folder(LocalAppData)\WinKit\clipboard.db
    pub fn new(settings: QuickHubSettings) -> Result<Self, QuickHubError>;
}
pub struct IndexTuning {            // Default
    pub max_entries: usize,         // 600_000 (1 triệu mục sẽ vượt trần RAM)
    pub max_depth: usize,           // 64
    pub debounce: Duration,         // 250 ms
    pub resume_delay: Duration,     // 2 s
    pub full_scan_min_gap: Duration,// 30 s, chỉ cho lượt tự động
    pub compact_idle: Duration,     // 5 s
    pub scan_parallelism: usize,    // 4, kẹp theo cpu_pool
}

pub trait ShellPort: Send + Sync {
    fn open(&self, path: &Path) -> Result<(), WinBridgeError>;
    fn reveal(&self, path: &Path) -> Result<(), WinBridgeError>;
    fn write_text(&self, text: &str) -> Result<(), WinBridgeError>;
}
pub trait DirLister: Send + Sync { fn list(&self, dir: &Path) -> Result<Vec<DirEntryInfo>, WinBridgeError>; }
pub trait ClipboardControl: Send + Sync { fn set_paused(&self, paused: bool); }
pub struct ClipboardFeed { pub control: Box<dyn ClipboardControl>, pub events: Receiver<ClipboardEvent> }
pub struct PowerFeed { pub guard: Box<dyn Send>, pub events: Receiver<PowerEvent> }  // guard giữ PowerMonitor
pub struct SystemPorts {
    pub shell: Arc<dyn ShellPort>, pub lister: Arc<dyn DirLister>,
    pub clipboard: Option<ClipboardFeed>, pub power: Option<PowerFeed>,
}
impl SystemPorts { pub fn windows(msg: &Arc<MessageLoop>) -> Self; }  // monitor lỗi: log, để None
```

### 3.2 Plugin và controller

```rust
pub enum QuickHubEvent { IndexChanged, ClipboardChanged, SettingsChanged, Notice(String) }

impl QuickHubPlugin {                                   // impl WinKitPlugin
    pub fn new(options: QuickHubOptions, ports: SystemPorts,
               on_event: Arc<dyn Fn(QuickHubEvent) + Send + Sync>) -> Result<Self, QuickHubError>;
    pub fn controller(&self) -> QuickHubController;
}
impl QuickHubController {                               // Clone; mọi hàm trả về ngay
    pub fn settings(&self) -> QuickHubSettings;
    pub fn index_view(&self) -> IndexView;
    pub fn set_roots(&self, roots: Option<Vec<PathBuf>>) -> Result<(), QuickHubError>;
    pub fn set_exclusions(&self, dir_names: Vec<String>, paths: Vec<PathBuf>) -> Result<(), QuickHubError>;
    pub fn rescan(&self);
    pub fn clipboard_view(&self) -> ClipboardView;
    pub fn set_clipboard_enabled(&self, enabled: bool);
    pub fn set_clipboard_paused(&self, paused: bool);   // không lưu qua phiên
    pub fn set_clipboard_limits(&self, max_entries: usize, retention_days: Option<u32>);
    pub fn pin_clip(&self, id: i64, pinned: bool);
    pub fn delete_clip(&self, id: i64);
    pub fn clear_clips(&self);
    pub fn wait_idle(&self, timeout: Duration) -> bool; // chỉ cho test/bench
}

pub struct IndexView {
    pub state: IndexState, pub entries: usize,
    pub job: Option<JobId>,       // lượt quét toàn bộ; tiến độ và hủy qua JobManager
    pub roots: Vec<RootView>, pub truncated: bool, pub skipped_names: u64,
}
pub enum IndexState { Stopped, Scanning, Ready, Incomplete }        // Incomplete: bị hủy hoặc job lỗi
pub struct RootView { pub path: PathBuf, pub status: RootStatus }
pub enum RootStatus { Watching, NotWatched, Unavailable }
pub struct ClipboardView { pub state: ClipboardState, pub items: Vec<ClipRow>, pub total_bytes: usize }
pub enum ClipboardState { Off, On, Paused, Unsupported, Error(String) }
pub struct ClipRow { pub id: i64, pub preview: String, pub char_count: usize, pub pinned: bool, pub copied_at_ms: i64 }
pub enum QuickHubError { InvalidRoot { path: PathBuf, reason: String }, Stopped, Bridge(WinBridgeError) }
```

Sự kiện là tín hiệu từ luồng nền, UI đọc lại snapshot. `IndexChanged` tối đa 4 lần/giây và không bỏ lần cuối.

### 3.3 `HubSession`

```rust
impl HubSession {                                       // Send + Sync, tự tạo QueryCoordinator
    /// search_threads: available_parallelism().clamp(2, 4)
    pub fn new(registry: Arc<PluginRegistry>, ctx: PluginContext, search_threads: usize,
               on_view: Arc<dyn Fn(HubView) + Send + Sync>) -> Arc<Self>;
    pub fn view(&self) -> HubView;
    pub fn set_text(&self, text: &str);                 // Search: truy vấn; Actions: lọc
    pub fn select(&self, key: &str);
    pub fn move_selection(&self, delta: i32);
    pub fn activate(&self, key: &str) -> HubEffect;     // Enter, nhấp chuột
    pub fn open_actions(&self, key: &str) -> HubEffect; // Tab
    pub fn confirm(&self, accept: bool) -> HubEffect;
    pub fn back(&self) -> HubEffect;                    // Esc; ở Search trả Close
    pub fn reset(&self);                                // khi popup ẩn
}
pub struct HubView {
    pub rev: u64,                       // UI bỏ view có rev nhỏ hơn
    pub mode: HubMode,
    pub text: String,                   // chỉ ghi lại ô nhập khi mode đổi, tránh phá IME
    pub source_title: Option<String>,   // mục đang nối hành động
    pub rows: Arc<[HubRow]>, pub selected: Option<usize>,
    pub status: HubStatus, pub confirm: Option<ConfirmPrompt>,
}
pub enum HubMode { Search, Actions, Confirm }
pub enum HubStatus { Empty, Searching, Ready, NoResults }
pub struct HubRow { pub key: String, pub title: String, pub subtitle: Option<String>,
                    pub icon_key: &'static str, pub has_actions: bool, pub destructive: bool }
pub struct ConfirmPrompt { pub action_label: String, pub target: String }
pub enum HubEffect {
    None, Close, JobStarted(JobId),
    Done { action_id: &'static str, message: Option<String> },
    Navigate { view: ViewId, payload: Option<ActionPayload> },
    Error { message: String, hint: Option<String> },
}
```

- `activate` chỉ chạy `key` đang có trong `rows`, tức dòng người dùng nhìn thấy. Payload là `unwrap_or(Empty)`. Có payload mà không có action mặc định thì mở danh sách hành động.
- Descriptor lấy từ `registry.actions_for`; không thấy thì trả `Error`, không chạy. `Destructive` luôn qua `Confirm`, kể cả action mặc định. Id và payload được chụp tại đó nên kết quả đến sau không đổi được đích.
- `open_actions` cần payload khác `Empty` và hủy truy vấn đang chạy. Lọc bằng `score_vietnamese_match`; ô trống thì hiện hết theo thứ tự đăng ký.
- `back` từ `Actions` khôi phục chữ, dòng và lựa chọn cũ, không truy vấn lại.
- Giữ dòng cũ tới `Results` đầu tiên của truy vấn mới. `NoResults` chỉ sau `Completed` mới nhất. Người dùng đã di chuyển thì lựa chọn bám theo `key`.
- `on_event` có thể đến **trước khi** `submit` trả `QueryId`: bỏ `id < latest`, nhận `id > latest` làm mới nhất. Closure giữ `Weak`. Không giữ mutex khi gọi `submit`, `execute_action`, `on_view`.
- `Done { message }` chỉ là chữ cho toast; app chỉ chép vào clipboard khi nhận `CopyText`.

## 4. Chỉ mục tệp

### 4.1 Cấu trúc

Một `Index` duy nhất trong `RwLock<Index>`, sửa tại chỗ.

```rust
struct Index {
    epoch: u64,                           // tăng khi đánh số lại hoặc làm trống
    folded: String, folded_off: Vec<u32>, // vùng nóng liền khối, N + 1 offset
    text: String, text_off: Vec<u32>,     // name rồi accent, chỉ phần không suy ra được
    name_len: Vec<u16>, parent: Vec<u32>,
    flags: Vec<u8>,                       // DIR, RECALL, DEAD, NAME_IS_FOLDED, ACCENT_IS_FOLDED, ACCENT_IS_NAME
    dirs: HashMap<(u32, Box<str>), u32>,  // chỉ thư mục, khóa là tên nguyên văn
    roots: Vec<RootSlot>, dead: u32,
}
```

- Chuỗi trùng không lưu lại: `readme.md` chỉ ở `folded`; `Report.PDF` thêm name; `Hợp đồng.pdf` thêm name và accent. `String` cho phép cắt `&str` mà không kiểm UTF-8 lại từng mục.
- **`parent[i] < i`**: con nối sau cha, nén giữ thứ tự. Nhờ đó lan `DEAD` chỉ cần một lượt duyệt tiến.
- `dirs` trỏ tới id chết thì coi như không có. Khóa không gộp hoa thường hay NFC/NFD vì NTFS cho hai tên như vậy cùng tồn tại.
- Tên có surrogate lẻ không dựng lại được đường dẫn: bỏ qua và đếm.
- Nới mảng bằng `reserve_exact(max(cần, len / 10))`.

RAM ước tính cho 500.000 mục, 60.000 thư mục, tên 28 byte (phép tính; nghiệm thu bằng `scale_500k`): `folded` 16 MB, `text` 17 MB, `parent`+`flags` 2,5 MB, `dirs` 5 MB, phần dư tối đa 3,5 MB, **tổng ≈ 44 MB**. Nếu 100% là tên Việt có hoa: ≈ 66 MB, chỉ báo số, không áp ngưỡng. Đỉnh xảy ra lúc nới mảng lớn nhất (bản cũ và mới cùng sống vài ms): khoảng +16 MB. Đối soát không phải nới thì chỉ thêm 2 MB bảng id và vài listing.

### 4.2 Luồng và quyền ghi

- Luồng của `notify`: lọc sự kiện, ghi `DirtySet`. Không I/O, không chạm `Index`.
- `winkit-qh-index`: **chủ quyền ghi duy nhất** của `Index`.
- Job `"Lập chỉ mục tệp"`: mượn quyền ghi khi quét toàn bộ. `winkit-qh-index` gọi `spawn_blocking` rồi **chặn** trên kênh trả lời. Closure giữ `Sender`, nên job xong, panic hay bị hủy lúc `Queued` đều trả quyền ghi về.
- `winkit-qh-clip`: chủ SQLite. `winkit-qh-feed-power`, `winkit-qh-feed-clip`: chuyển tiếp từ `Receiver`.

Vì chỉ có một người ghi, kết quả so sánh tính dưới khóa đọc vẫn đúng khi áp dưới khóa ghi.

### 4.3 Thư mục bẩn: cơ chế cập nhật duy nhất

`DirtySet` (sau `Mutex`) giữ tối đa 4.096 thư mục và tập root cần quét đệ quy. Vượt trần thì đổi thành root đệ quy, nên bộ nhớ luôn hữu hạn.

| Nguồn | Hệ quả |
|---|---|
| `Create`, `Remove`, `Modify(Name)` tại P | cha của P bẩn |
| `Modify(Any)` và loại khác | bỏ qua, vì ghi nội dung không đổi tên |
| `need_rescan()` | root theo `user_data` bẩn đệ quy |
| `Err(_)`, hoặc `Remove` đúng root (notify đã tự gỡ watch) | gắn lại watch, root bẩn đệ quy |
| Khởi động, đổi root/loại trừ, `rescan()`; `Resumed` sau `resume_delay` | root liên quan bẩn đệ quy |

Xử lý một lô:

1. Gom `debounce` từ sự kiện đầu. Lô sau cách ít nhất `10 × thời gian lô trước`, nên thư mục thay đổi liên tục chỉ tốn khoảng 10% một nhân.
2. Tra path thành id. Trượt (thư mục mới, tên 8.3) thì dùng **tổ tiên gần nhất có trong chỉ mục**.
3. Liệt kê, lọc loại trừ, tính `folded`/`accent`. Không giữ khóa.
4. So với các con còn sống theo tên nguyên văn và loại. Tìm con bằng quét tuyến tính `parent` (~0,13 ms); lô trên 64 thư mục thì dựng bảng id sắp theo `(parent, id)`, 2 MB.
5. Mới thì nối cuối, mất thì bật `DEAD`, cờ `RECALL` đổi thì cập nhật. **Thư mục mới luôn quét đệ quy**; thư mục đã có chỉ đi vào ở lượt đệ quy.
6. Cuối lô lan `DEAD`. Đổi tên thư mục là xóa cây cũ và quét cây mới.

Lỗi liệt kê: mã 2, 3, 267 thì cây con chết và cha bẩn; nếu là root thì `Unavailable`, thử lại mỗi 60 s. Lỗi khác (ví dụ 5) **giữ dữ liệu cũ** và ghi `push_failure`.

**Quét toàn bộ** là thuật toán trên ở dạng đệ quy, trong job:

- Thân job chạy `ctx.cpu_pool().in_place_scope(..)` **trên luồng của job**: lấy thư mục từ stack, `s.spawn` task liệt kê, nhận kết quả qua `mpsc`, so và áp. Số task đang bay ≤ `scan_parallelism` nên bộ nhớ listing bị chặn và task không bao giờ kẹt khi gửi.
- Task chỉ làm bước 3: không khóa, không gọi pool khác. Guard `Drop` báo "task hỏng" khi panic để thân job không chờ mãi.
- Kiểm tra hủy giữa các thư mục. Hủy thì giữ phần đã có, trạng thái `Incomplete`, chờ lần tràn, Resumed hoặc `rescan()` kế tiếp.
- Mọi watch gắn **trước** lần liệt kê đầu. Sự kiện trong lúc quét nằm ở `DirtySet`, xử lý ngay sau đó.
- Yêu cầu trùng được gộp, không mất. `QueueFull` thì thử lại sau 5 s. Chạm `max_entries` thì ngừng thêm, đặt `truncated`, phát một `Notice`.

**Watcher:** một `RecommendedWatcher` cho mọi root, `watch_with` kèm `user_data = root_id` (sự kiện `Rescan` không có đường dẫn). Bật `with_windows_extended_information(true)`: nếu không, notify gọi `std::fs::metadata` cho từng tệp mới, kể cả tệp OneDrive. Chế độ này cần NTFS và có thể báo lỗi ngay ở `watch` hoặc về sau qua handler; root lỗi thì chuyển sang watcher thứ hai ở chế độ thường, vẫn lỗi thì `NotWatched`. Mặt nạ sự kiện không chặn được `Modify(Any)` trên Windows nên callback tự lọc. Callback không được panic: nó chạy dưới mutex của notify, poison là mất mọi sự kiện về sau trong im lặng.

### 4.4 Kỷ luật khóa (bắt buộc)

1. **Không giữ guard nào khi gọi `rayon::join`, `scope`, `install`.** Lúc chờ, rayon cho luồng chạy việc khác cùng pool, có thể là một `query` khác cũng `read()`. `RwLock` của std 1.95 trên Windows ưu tiên writer đang chờ, nên đọc lồng nhau sẽ **deadlock**. Mượn `RefCell` trong `thread_local` qua `join` cũng bị cấm.
2. **Mọi khóa là khóa lá**, không lồng nhau. Không giữ khóa khi gọi `lister`, `ResultSink::push`, `on_event`, `JobManager`.
3. **Tìm kiếm giữ khóa đọc tối đa một khối 4.096 mục**, mỗi khối kiểm tra hủy một lần. Writer chờ tối đa một khối, và writer đang chờ không biến 4 phần thành tuần tự.
4. **Khóa ghi chỉ để áp dữ liệu đã chuẩn bị**, tối đa 2.048 mục mỗi lần; listing nhỏ đã sẵn sàng thì gộp chung. Mục tiêu ≤ 2 ms, khi nới mảng ≤ 10 ms.
5. Poison: phía đọc trả rỗng; `winkit-qh-index` làm trống `Index`, tăng `epoch`, `clear_poison()`, đánh dấu mọi root bẩn.

**Nén tại chỗ** là ngoại lệ duy nhất của quy tắc 4: khi `dead` > 20% và ≥ 10.000, không có truy vấn trong `compact_idle`, cách lần trước ≥ 60 s. Bảng đánh số lại và `dirs` mới tính trước dưới khóa đọc. Dưới khóa ghi chỉ dồn mảng, tráo `dirs`, tăng `epoch`; mục tiêu ≤ 50 ms. Không dựng `Index` thứ hai.

### 4.5 Root, loại trừ, OneDrive

- Root mặc định: `known_folder` của Desktop, Documents, Downloads, Pictures, Music, Videos. `set_roots` từ chối đường dẫn tương đối và UNC; root nằm trong root khác bị gộp.
- Tên loại trừ có sẵn: `AppData`, `node_modules`, `.git`, `.hg`, `.svn`, `$RECYCLE.BIN`, `System Volume Information`, `__pycache__`, `.venv`, `.vs`, `.gradle`. Áp cho con cháu, không áp cho root người dùng tự chọn. Bộ quét và watcher dùng chung một hàm.
- Thư mục chứa `CACHEDIR.TAG` (như `target` của Cargo): không lập chỉ mục bên trong. Không loại theo tên `target` vì đó cũng là tên thường.
- Bỏ mục `HIDDEN`. Không bỏ theo riêng `SYSTEM`, vì thư mục có biểu tượng tùy chỉnh cũng mang cờ này.
- `is_name_surrogate()`: bỏ hẳn, không đi vào.
- Thư mục có `RECALL_ON_OPEN` (`0x0004_0000`): giữ tên, không đi vào. Chỉ có `RECALL_ON_DATA_ACCESS`: vẫn liệt kê. Giống disk-radar.
- `recall_risk() == Possible` bật cờ `RECALL`, chỉ để hiện nhãn và có thể cũ tới lần đối soát sau. Crate không tự mở tệp nào để đọc.

## 5. Tìm kiếm

### 5.1 Quét 4 phần trong pool tìm kiếm

```rust
// FileSearchProvider::query, đang chạy trên một worker của pool tìm kiếm. BLOCK = 4_096
let (epoch, n) = { let g = read(&index); (g.epoch, g.len()) };   // guard thả ngay
let lane = |i| scan_lane(&index, epoch, lane_range(i, n), prepared, k, cancel);
let lanes = if n >= 4 * BLOCK && rayon::current_thread_index().is_some() {
    let ((a, b), (c, d)) = rayon::join(|| rayon::join(|| lane(0), || lane(1)),
                                       || rayon::join(|| lane(2), || lane(3)));
    [a, b, c, d]
} else { [lane(0), lane(1), lane(2), lane(3)] };
// scan_lane, mỗi khối: hủy? -> dừng; read(); epoch khác? -> Stale; chấm điểm; thả guard
```

- Mỗi phần là dải id liền nhau với min-heap riêng `K = limit.clamp(1, 200)`, thứ tự `(score giảm, id tăng)`; gộp rồi lấy K. Bỏ `DEAD`, gọi `prepared.score(accent, folded)`, không cấp phát trong vòng lặp.
- Gộp xong lấy một khóa đọc, kiểm `epoch`, dựng tối đa K đường dẫn, loại mục có tổ tiên `DEAD`. Thả khóa rồi mới `push`; `push` trả `false` thì dừng.
- `Stale`: quét lại đúng một lần, vẫn `Stale` thì trả rỗng.

**Không deadlock:** `join` đẩy nửa kia vào deque của chính worker. Không ai lấy thì worker tự chạy, nên pool một luồng vẫn hoàn tất. Nửa bị lấy là vòng lặp hữu hạn, chỉ chờ khóa trong thời gian áp một lô, và người ghi không bao giờ chờ pool tìm kiếm. Không có chu trình chờ.

**Không bỏ đói:** mỗi phần dừng trong ≤ 4.096 mục khi có phím mới; worker chờ `join` vẫn chạy được provider khác; coordinator chỉ giữ truy vấn mới nhất nên độ lồng do lấy việc bị chặn; quét đĩa dùng `cpu_pool` riêng.

**Cấm:** `rayon::spawn`; gọi `cpu_pool` từ provider; đưa `ResultSink` vào các phần (nó không hứa `Sync`). Gọi ngoài rayon phải đi nhánh tuần tự, nếu không `join` dựng pool toàn cục.

Không đạt p95 thì bước kế tiếp đã chốt: tìm `PreparedQuery::folded()` bằng `memchr::memmem` trên cả đoạn `folded` của khối, suy id qua `folded_off`, chỉ `score` mục trúng. Không tăng số luồng.

### 5.2 Kết quả

| | `quick-hub.files` | `quick-hub.clipboard` |
|---|---|---|
| Bỏ qua khi | `raw` bắt đầu bằng `:`, `prepared` là `None` | lịch sử tắt; tiền tố `:` khác `:clip` |
| `key` | `quick-hub.files:<đường dẫn>` | `quick-hub.clipboard:<id>` |
| `subtitle` | thư mục cha tính từ root, thêm ` • OneDrive trực tuyến` nếu có cờ | `Clipboard • Đã ghim • 248 ký tự` |
| `icon_key` | `folder`, `file`, `file-` + `pdf`/`doc`/`sheet`/`image`/`archive`/`code` | `clipboard-pin`, `clipboard-text` |
| Payload, mặc định | `Files([path])`, `quick-hub.open-file` | `Text(content)`, `quick-hub.copy-text` |

Tệp giữ điểm gốc. Clipboard:

- **Tìm chung:** từ 3 ký tự, `score = gốc − 200`, ≤ 0 thì bỏ, tối đa 3 dòng. Clipboard vì thế đứng dưới tệp cùng bậc và bậc kế dưới (tiền tố tối đa 200, tệp đầu từ tối thiểu 201).
- **`:clip từ khóa`** (không phân biệt hoa thường): `PreparedQuery` riêng cho phần còn lại, giữ điểm gốc. **`:clip`** trống: ghim trước, mới trước, điểm `850 − thứ hạng`.

### 5.3 Hành động

| id | Nhận | Nhãn |
|---|---|---|
| `quick-hub.open-file` | `Files`, đúng 1 | Mở |
| `quick-hub.reveal-in-explorer` | `Files`, đúng 1 | Mở vị trí tệp |
| `quick-hub.copy-path` | `Files`, ≥ 1 (nối bằng `\r\n`) | Sao chép đường dẫn |
| `quick-hub.copy-text` | `Text` | Sao chép văn bản |

Tất cả `Safe`; `describe` không I/O. Lỗi thành `UserRecoverable`, ví dụ "Không tìm thấy tệp. Có thể tệp vừa bị di chuyển hoặc xóa."; khi đó cha của tệp được đánh dấu bẩn. Ghi clipboard có thể chờ khoảng 150 ms nếu ứng dụng khác đang giữ, chấp nhận ở P0.

## 6. Lịch sử clipboard

- **Tắt mặc định**: không tạo DB, monitor luôn paused. Bật: mở DB, dọn, nạp, rồi mới bỏ paused.
- Tắt hoặc tạm dừng chặn thu thập **ngay trong lời gọi** (cờ atomic, rồi `control.set_paused(true)`); sự kiện còn trong hàng đợi bị bỏ. Tắt còn xóa bộ đệm RAM, đóng DB nhưng giữ tệp; UI hỏi riêng việc xóa lịch sử.
- Không đưa nội dung clipboard vào log hay thông báo lỗi. UI nói rõ: "Lưu không mã hóa trên máy này."

```sql
PRAGMA journal_mode = TRUNCATE;  PRAGMA secure_delete = ON;  PRAGMA user_version = 1;
CREATE TABLE IF NOT EXISTS clips (
    id INTEGER PRIMARY KEY AUTOINCREMENT, content TEXT NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0, copied_at INTEGER NOT NULL);  -- Unix ms UTC
```

- Chỉ `winkit-qh-clip` chạm DB. Provider đọc bản chụp `Arc<[ClipEntry]>`; khóa tìm kiếm tính lại khi nạp, từ 4.096 byte đầu (cắt ở biên ký tự). RAM chỉ đổi sau khi commit. `preview` một dòng, ≤ 120 ký tự.
- Bỏ chuỗi trắng và mục trên 64 KiB. Trùng nội dung (so trong RAM) thì chỉ cập nhật `copied_at`.
- Dọn khi mở, mỗi lần ghi (cùng transaction) và mỗi giờ: quá hạn, quá số mục, quá 4 MiB; cũ nhất trước, không đụng mục ghim. Tối đa 20 mục ghim.
- **Xóa hết** (gồm mục ghim): làm trống RAM, đóng kết nối, xóa tệp DB và `-journal`, tạo lại. Không xóa được tệp thì `DELETE` + `VACUUM`; vẫn lỗi thì báo người dùng. Không quảng cáo là không thể khôi phục.
- `NotADatabase`/`DatabaseCorrupt`: xóa, tạo lại, phát `Notice`. `user_version` lớn hơn 1 hoặc lỗi khác: `Error`, **không** xóa tệp.

## 7. Vòng đời

- `start` tạo luồng rồi trả về ngay. Lỗi DB hay root không làm hỏng `start`; chỉ không tạo được luồng hoặc gọi lần hai mới trả `StartFailed`, sau khi dọn phần đã tạo.
- `stop` idempotent: đặt cờ dừng, hủy job, drop watcher, `control` và `guard` (làm `Receiver` ngắt), rồi join. Luồng chưa thoát sau 2 s thì ghi log và bỏ lại. Provider sau đó trả rỗng.

## 8. Kiểm thử

Chờ bằng sự kiện hoặc `wait_idle`, không `sleep` để đồng bộ. `DirLister` giả chặn bằng barrier, tiêm lỗi, đếm lời gọi.

- **Chỉ mục:** chuỗi thao tác ngẫu nhiên có seed (nối, xóa, nén) khớp mô hình `BTreeSet<PathBuf>`, luôn giữ `parent[i] < i`; ba kiểu bỏ chuỗi trùng; NFC, NFD, `đ/Đ/Ð/Ɖ`; lỗi 5 giữ dữ liệu, lỗi 3 xóa cây; root mất rồi có lại.
- **Sự kiện:** `DirtySet` vượt trần; `Modify(Any)` bị bỏ; `Rescan` đúng root; `Err` gắn lại watch; yêu cầu trùng gộp thành một lượt.
- **Khóa:** pool 1, 2, 4 luồng với 4 truy vấn đồng thời và một luồng ghi liên tục phải xong trong thời hạn. Kết quả 4 phần bằng quét tuần tự. Sau khi hủy, mỗi phần chấm không quá một khối. `epoch` đổi giữa chừng không trả đường dẫn sai. Khóa poison thì chỉ mục tự dựng lại.
- **Quyền ghi:** task liệt kê panic, hoặc job bị hủy lúc `Queued`: lượt sau vẫn chạy.
- **Thư mục thật:** tệp tạo trong lúc lượt quét đầu bị chặn vẫn xuất hiện; tạo, xóa, đổi tên tệp và cây; `Resumed` bắt thay đổi bị lỡ; vòng junction, `node_modules`, `CACHEDIR.TAG`, mục ẩn, đường dẫn trên 260 ký tự.
- **Clipboard:** tắt thì không có tệp DB; sự kiện xếp hàng khi tạm dừng không được ghi; trùng, giới hạn, ghim, mở lại; sau `clear_clips` chuỗi mẫu không còn trong DB lẫn `-journal`; DB hỏng và `user_version` lạ; bảng điểm mục 5.2.
- **`HubSession`** (registry có plugin giả): `dong` ra `Hợp đồng.pdf`; `đồng` xếp nó trên `Dòng sông.txt`; tìm, `Tab`, lọc, chạy đủ `Done`/`Navigate`/`Started`/`Empty`; `Destructive` luôn hỏi và không đổi đích; sự kiện đến trước khi `submit` trả về.
- **`scale_500k`** (`--release -- --ignored --test-threads=1`): `DirLister` giả sinh 500.000 mục từ seed mà không lưu cây. Bộ cấp phát đếm byte trong tệp test ghi mức nghỉ và **đỉnh từng pha**: quét đầu, đối soát không đổi (≤ mức nghỉ + 5 MB), đối soát với 5% thay đổi, nén. Chạy ≥ 200 truy vấn qua `QueryCoordinator` 4 luồng, báo p50/p95 theo độ dài truy vấn, lúc rảnh và **trong lúc đối soát**, kèm thời gian giữ khóa ghi lớn nhất. Ngưỡng mục 1 là assert.

## 9. Cần core và win ghi rõ trong hợp đồng

Không cần hàm mới.

- **core:** `CommandProvider::query` luôn chạy trên worker của `rayon::ThreadPool` tìm kiếm; `PreparedQuery: Send + Sync`; re-export ở gốc `fold_into`, `accent_key`, `score_vietnamese_match`, `PreparedQuery`.
- **win:** `ClipboardMonitor: Send + Sync`, `PowerMonitor: Send`, drop thì `Receiver` ngắt kết nối; `read_dir_entries` tự xử lý đường dẫn dài và trả `Os { code }` là mã Win32 thô (2, 3, 5, 267), không phải `HRESULT`; `DirEntryInfo` không gắn `#[non_exhaustive]` để test dựng được.

## 10. Cần kiểm chứng tay

- OneDrive thật: liệt kê thư mục `RECALL_ON_DATA_ACCESS` không kích hoạt tải; Documents/Desktop chuyển hướng được lập chỉ mục đúng chỗ.
- Private working set của `winkit.exe` lúc nghỉ **và trong lúc đối soát**, trên thư mục người dùng thật.
- Ngủ/tỉnh thật; rút USB đang là root; root exFAT (watcher dự phòng).
- HDD: thời gian quét đầu và độ mượt với `scan_parallelism` 4 so với 1.
- Mật khẩu chép từ trình quản lý mật khẩu không lọt vào lịch sử (lọc ở winkit-win).
