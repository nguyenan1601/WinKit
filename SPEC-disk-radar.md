# Spec: disk-radar (`crates/winkit-disk-radar`)

> **Trạng thái:** Bản chuẩn v2
> **Hợp đồng phụ thuộc:** [docs/CONTRACTS-M1.md](./docs/CONTRACTS-M1.md), [SPEC-platform-core.md](./SPEC-platform-core.md), [SPEC-win-bridge.md](./SPEC-win-bridge.md)
> **Bản đồ module:** [CAPABILITY-MAP.md](./CAPABILITY-MAP.md) (`disk-radar`)

## 1. Mục tiêu và phạm vi

Trụ cột 2 của WinKit gồm bốn việc:

1. Quét dung lượng thư mục, xem bằng danh sách thanh phân cấp và Treemap tối đa 2.000 ô.
2. Tìm tệp trùng qua ba tầng: kích thước, băm đầu/cuối, BLAKE3 toàn bộ.
3. Chuyển bản thừa vào Thùng rác qua `SafeTrash`. **Mất dữ liệu người dùng là hậu quả tệ nhất**, nên khi nghi ngờ thì luôn bỏ qua tệp đó.
4. Phân tích chỉ đọc Zalo PC và Downloads.

**Ngoài P0:** xóa thư mục, xóa vĩnh viễn, ảnh gần trùng, dọn dữ liệu Zalo, lọc trùng trong OneDrive.

Crate có `#![forbid(unsafe_code)]`, cấm `unwrap`/`expect` ngoài test, không phụ thuộc trực tiếp `slint`, `windows` hay crate tính năng khác.

## 2. Dependency

Rust 2024, `rust-version = 1.95`. Phiên bản đã đối chiếu trên crates.io.

| Crate | Khai báo | Dùng cho |
|---|---|---|
| `winkit-core`, `winkit-win` | workspace | Hợp đồng plugin, job, Win32 |
| `rayon` | `"1.12"` | `ThreadPoolBuilder`, `ThreadPool::scope`, `install` |
| `blake3` | `{ version = "1.8.9", features = ["pure"] }` | `Hasher::{new, update, finalize, reset}` |
| `tokio-util` | workspace (0.7) | `CancellationToken` trong chữ ký `CommandProvider::query` |
| `thiserror` (2), `tracing` (0.1) | workspace | Lỗi, log |
| *dev:* `tempfile` | `"3.27"` | Thư mục test |
| *dev:* `tokio` | workspace, `rt-multi-thread` | Dựng `JobManager` trong test |

`pure` bỏ phần assembly/C của BLAKE3 nên không cần trình biên dịch C cho cả `gnullvm` lẫn `msvc`; vẫn dùng SSE/AVX2 qua intrinsics. Bộ duyệt thư mục tự viết.

## 3. Cấu trúc

`src/`: `access`, `walk`, `tree`, `treemap`, `duplicates`, `cleanup`, `presets`, `controller`, `plugin`. `tests/`: `scan`, `treemap`, `duplicates`, `cleanup`, `plugin`, `windows_real` (`--ignored`). Mọi kiểu công khai được re-export ở gốc crate. Các enum lỗi bên dưới lược bỏ `#[error]`; thông báo viết bằng tiếng Việt.

## 4. API công khai

### 4.1 Cổng hệ thống (để test headless)

```rust
pub trait DiskAccess: Send + Sync {
    fn read_dir(&self, dir: &Path) -> Result<Vec<DirEntryInfo>, WinBridgeError>;
    fn entry_hint(&self, path: &Path) -> Result<EntryHint, WinBridgeError>;
    fn inspect_path(&self, path: &Path, hint: EntryHint) -> Result<WinPathMeta, WinBridgeError>;
    fn inspect_file(&self, file: &File) -> Result<WinPathMeta, WinBridgeError>;
    fn recycle_bin_status(&self, path: &Path) -> Result<RecycleBinStatus, WinBridgeError>; // xem mục 10
}
pub trait ShellOps: Send + Sync {
    fn open_folder(&self, dir: &Path) -> Result<(), WinBridgeError>;
    fn reveal(&self, path: &Path) -> Result<(), WinBridgeError>;
    fn open_recycle_bin(&self) -> Result<(), WinBridgeError>;
}
#[derive(Debug, Clone, Default)]
pub struct Places {
    pub downloads: Option<PathBuf>, pub documents: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>, pub roaming_app_data: Option<PathBuf>,
    pub system_roots: Vec<PathBuf>,   // SystemRoot, ProgramFiles, ProgramFiles(x86), ProgramData
}
pub struct DiskRadarDeps {
    pub disk: Arc<dyn DiskAccess>, pub trash: Arc<dyn SafeTrash>,
    pub shell: Arc<dyn ShellOps>, pub places: Places,
}
impl DiskRadarDeps { pub fn windows(trash: Arc<dyn SafeTrash>) -> Self; }  // dùng known_folder()
```

### 4.2 Controller

```rust
pub struct DiskRadarPlugin;       // impl WinKitPlugin, manifest id "disk-radar"
impl DiskRadarPlugin {
    pub fn new(deps: DiskRadarDeps) -> Self;
    pub fn controller(&self) -> Arc<DiskRadarController>;
}

impl DiskRadarController {
    pub fn start_scan(&self, root: PathBuf, opts: ScanOptions) -> Result<JobId, StartError>;
    pub fn start_duplicate_scan(&self, roots: Vec<PathBuf>, opts: DuplicateOptions) -> Result<JobId, StartError>;
    pub fn start_preset(&self, kind: PresetKind, custom_root: Option<PathBuf>) -> Result<JobId, StartError>;

    pub fn current(&self) -> RadarState;                       // rẻ, gọi được mỗi khung hình
    pub fn scan_result(&self, job: JobId) -> Option<Arc<SizeTree>>;
    pub fn duplicate_result(&self, session: JobId) -> Option<Arc<DuplicateResult>>;
    pub fn preset_report(&self, job: JobId) -> Option<Arc<PresetReport>>;
    pub fn cleanup_report(&self, job: JobId) -> Option<CleanupReport>;

    /// Gợi ý "chọn các bản thừa". Chỉ chạy khi người dùng bấm nút; không có gì được chọn sẵn.
    pub fn suggested_selection(&self, session: JobId) -> Vec<MemberRef>;
    /// Thuần bộ nhớ, gọi được mỗi khi người dùng đổi lựa chọn.
    pub fn plan_deletion(&self, session: JobId, selected: &[MemberRef])
        -> Result<DuplicateDeletePlan, CleanupPlanError>;
    pub fn execute_plan(&self, plan: DuplicateDeletePlan) -> Result<JobId, CleanupPlanError>;

    pub fn open_folder(&self, dir: &Path) -> Result<(), WinBridgeError>;
    pub fn reveal(&self, path: &Path) -> Result<(), WinBridgeError>;
    pub fn open_recycle_bin(&self) -> Result<(), WinBridgeError>;

    pub fn release_scan(&self);         // rời màn hình dung lượng: trả RAM của cây
    pub fn release_duplicates(&self);   // kết thúc phiên trùng; plan cũ thành StaleSession
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RadarTab { Sizes, Duplicates, Presets }
#[derive(Debug, Clone)]
pub struct RadarState {
    pub tab: RadarTab,                  // theo job khởi động gần nhất
    pub scan: Option<JobId>, pub duplicates: Option<JobId>,
    pub preset: Option<JobId>, pub cleanup: Option<JobId>,
    pub cleanup_running: bool, pub cleanup_locked: bool,
}
#[non_exhaustive] #[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartError { NotStarted, NoRoot, CleanupRunning, Spawn(SpawnError) }
```

- Tiến độ, hủy và trạng thái cuối đi qua `JobManager` (`subscribe`, `cancel`, `snapshot`). Crate không có kênh sự kiện riêng.
- Kết quả được ghi vào controller **trước khi** closure trả về, nên UI thấy trạng thái cuối là đọc được ngay.
- `start_*` giữ mutex trạng thái qua lúc spawn và ghi `JobId` vào ô trước khi nhả. Job chỉ ghi được kết quả nếu `ctx.id()` còn khớp ô; kết quả của lượt cũ bị bỏ.
- Lượt quét mới cùng loại: hủy job cũ và giải phóng kết quả cũ trước. `start_duplicate_scan` làm phiên cũ hết hiệu lực ngay, và bị từ chối bằng `CleanupRunning` khi đang dọn.
- `start()` chỉ giữ `Arc<JobManager>`. `stop()` idempotent: hủy job của mình, bỏ kết quả và `Arc`. Trước `start()` hoặc sau `stop()` mọi lệnh khởi chạy trả `NotStarted`.

### 4.3 Hàm thuần cho bench

```rust
pub struct RunControl { pub cancel: CancellationToken, pub on_progress: Box<dyn Fn(JobProgress) + Send + Sync> }
pub fn scan_tree(disk: &dyn DiskAccess, root: &Path, opts: &ScanOptions, ctl: &RunControl) -> Result<SizeTree, RadarError>;
pub fn find_duplicates(disk: &dyn DiskAccess, places: &Places, roots: &[PathBuf], opts: &DuplicateOptions,
                       ctl: &RunControl) -> Result<DuplicateResult, RadarError>;
#[non_exhaustive] #[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RadarError {
    RootUnreadable { path: PathBuf, detail: String }, ProtectedRoot { path: PathBuf }, Cancelled, Internal(String),
}
```

Trong job, `RootUnreadable` và `ProtectedRoot` thành `JobError::UserRecoverable`; `Internal` thành `JobError::Internal`. Khi bị hủy hoặc lỗi, job gọi `ctx.set_partial_report()` trước rồi mới trả `Err`; cây dở dang bị bỏ.

## 5. Quét thư mục

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScanProfile { #[default] Auto, Ssd, HddSafe, Custom { walk: usize, hash: usize } }
#[derive(Debug, Clone, Default)]
pub struct ScanOptions { pub profile: ScanProfile }
```

| Profile | Luồng duyệt | Luồng băm |
|---|---:|---:|
| `Auto` | `(cpu/2).clamp(2, 4)` | 2 |
| `Ssd` | 4 | 4 |
| `HddSafe` | 2 | 1 |

`Auto` là mức mặc định thận trọng, **không** phát hiện loại ổ đĩa. Mỗi job tạo pool riêng `winkit-disk-walk` và hủy khi xong. Chỉ dùng `ThreadPool::scope`/`install`, không dùng `rayon::spawn`: panic phải quay về luồng job để `JobManager` bắt.

**Mỗi thư mục là một tác vụ:** gọi `read_dir` một lần, chuẩn bị lô ngoài khóa, ghi cả lô dưới một mutex ngắn, rồi spawn thư mục con. Kiểm tra hủy ở đầu mỗi tác vụ và mỗi 1.024 mục.

**Quy tắc cho từng mục của listing:**

| Mục | Xử lý |
|---|---|
| `is_name_surrogate()` (junction, symlink, mount point) | Không đi vào, không tính; `skipped_links += 1` |
| Thư mục có `RECALL_ON_OPEN` (`0x0004_0000`) | Không đi vào; `skipped_cloud_dirs += 1` |
| Thư mục chỉ có `RECALL_ON_DATA_ACCESS` (`0x0040_0000`) hoặc `OFFLINE` | Vẫn liệt kê tên |
| Tệp có `recall_risk() != NoneKnown` | Không mở. Cộng `allocated_size` (thường bằng 0), không cộng logical; ghi riêng `cloud_only_bytes` |
| `file_id` đã gặp trong lượt quét | Đóng góp 0 byte, gắn cờ `HARDLINK` |
| `allocated_size` hoặc `file_id` là `None` | `inspect_path` với hint từ listing; lỗi thì dùng `logical_size` |

- **Khử hardlink và vòng lặp** dùng chung một `HashSet<u128>` cho mỗi volume, chứa `file_id` của mọi tệp và thư mục. Volume lấy từ định danh của thư mục gốc; không có thì mỗi gốc dùng set riêng. `file_id` bằng `0` hoặc `u128::MAX` nghĩa là không có định danh, coi như `None`. Set được giải phóng ngay khi duyệt xong.
- Số của listing có thể cũ với hardlink và tệp sparse vừa ghi; đủ để vẽ biểu đồ, **không bao giờ đủ để xóa**.
- Thư mục con không đọc được: gắn cờ `INCOMPLETE`, tăng `unreadable`, ghi vào `failed_items`, quét tiếp. Gốc không đọc được: `RootUnreadable`. Đường dẫn trỏ tới tệp thì quét thư mục cha, xác định trong job.

## 6. Cây dung lượng và danh sách thanh

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeId { Dir(u32), File(u32) }

struct FileNode {      // đúng 40 byte, có test size_of
    size: u64, allocated: u64, mtime_100ns: u64,
    parent: u32, name_off: u32, name_len: u16, category: u8, flags: u8,
}
```

- Tên nằm trong một buffer UTF-8 chung. Tên không phải Unicode hợp lệ lưu thêm bản `OsString` trong một map phụ, để `full_path` luôn dựng lại đúng đường dẫn gốc.
- Bảng thư mục giữ tổng cộng dồn, số tệp, cờ và hai khoảng liền nhau trỏ tới tệp con, thư mục con. Khoảng liền nhau có sẵn vì mỗi thư mục được ghi thành một lô. Cha luôn có chỉ số nhỏ hơn con nên cộng dồn bằng một vòng lặp ngược.
- **Trần RAM:** sau 400.000 nút tệp, tệp dưới 1 MiB chỉ được cộng vào phần "tệp khác" của thư mục chứa nó. Tổng dung lượng vẫn đúng. Ước tính 13–15 MB cho 200.000 tệp (phép tính, chưa đo). Gọi `shrink_to_fit` khi xong.

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum SizeMetric { Allocated, Logical }   // UI mặc định Allocated
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileCategory { Video, Audio, Image, Archive, Document, Installer, Code, Other }

impl SizeTree {
    pub fn root(&self) -> NodeId;
    pub fn stats(&self) -> &ScanStats;
    pub fn full_path(&self, id: NodeId) -> Option<PathBuf>;
    pub fn view(&self, focus: NodeId, metric: SizeMetric, limit: usize) -> HierarchyView;
}
pub struct ScanStats { pub files: u64, pub dirs: u64, pub hardlinks_deduped: u64, pub skipped_links: u64,
    pub skipped_cloud_dirs: u64, pub cloud_only_files: u64, pub cloud_only_bytes: u64, pub unreadable: u64,
    pub failed_items: Vec<JobFailedItem> }    // tối đa 100, chép vào JobReport
pub struct HierarchyView { pub breadcrumbs: Vec<(NodeId, String)>, pub total_bytes: u64, pub total_text: String,
    pub incomplete: bool, pub rows: Vec<BarRow> }
pub struct BarRow { pub node: Option<NodeId>, pub name: String, pub is_dir: bool, pub category: Option<FileCategory>,
    pub bytes: u64, pub size_text: String, pub fraction_of_focus: f32, pub file_count: u64, pub is_hardlink: bool }
pub fn format_bytes(bytes: u64) -> String;   // "1,5 GB": cơ số 1024, dấu phẩy thập phân
```

Sắp xếp `(bytes giảm dần, thư mục trước, tên)`. Vượt `limit` hoặc có "tệp khác" thì gộp vào **một** dòng cuối `node = None`, tên "Khác (N mục)". Tổng các dòng luôn bằng `total_bytes`.

## 7. Treemap

```rust
pub const MAX_TREEMAP_CELLS: usize = 2_000;
pub const MAX_TREEMAP_LABELS: usize = 80;
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum TreemapTheme { Light, Dark }
pub struct TreemapRequest { pub tree: Arc<SizeTree>, pub focus: NodeId, pub width: u32, pub height: u32,
    pub metric: SizeMetric, pub theme: TreemapTheme, pub seq: u64 }      // kích thước là pixel vật lý
pub enum CellTarget { Node(NodeId), Other { parent: NodeId, hidden_count: u64 } }
pub struct TreemapCell { pub x: f32, pub y: f32, pub w: f32, pub h: f32, pub target: CellTarget,
    pub label: String, pub size_text: String, pub bytes: u64, pub fill: [u8; 4], pub dark_text: bool }
pub struct TreemapLayout { pub seq: u64, pub width: u32, pub height: u32, pub total_bytes: u64, pub cells: Vec<TreemapCell> }

pub fn layout_treemap(req: &TreemapRequest) -> TreemapLayout;
/// `out` phải dài đúng width * height * 4; ghi thẳng vào SharedPixelBuffer::make_mut_bytes().
pub fn paint_treemap(layout: &TreemapLayout, out: &mut [u8]) -> Result<(), PaintError>;
impl TreemapLayout {
    pub fn hit_test(&self, px: f32, py: f32) -> Option<usize>;
    pub fn label_cells(&self, min_w: f32, min_h: f32) -> Vec<usize>;   // lớn nhất trước, tối đa 80
}
```

1. Bắt đầu từ các con của `focus`. Lặp: mở thư mục **lớn nhất** chưa mở, thay ô của nó bằng các con, cho tới khi đủ 2.000 ô hoặc ô lớn nhất còn lại nhỏ hơn 48×48 px.
2. Trong mỗi thư mục được mở, phần không đủ chỗ, "tệp khác" và ô có diện tích dự kiến dưới 9 px² gộp thành **tối đa một** ô "Khác" của riêng thư mục đó. Ô "Khác" cũng tính vào 2.000.
3. Squarify đệ quy (Bruls–Huizing–van Wijk). Viền vẽ bên trong ô nên diện tích tỷ lệ với `bytes`. Mục 0 byte không có ô; tiêu điểm 0 byte cho bố cục rỗng.

**Chia việc với `winkit-app`:**
- App gọi `layout_treemap` và `paint_treemap` trên worker, chỉ dựng `slint::Image` trong `invoke_from_event_loop`. Khung có `seq` nhỏ hơn yêu cầu mới nhất thì bỏ.
- Ảnh chỉ có màu và viền. App đặt `Text` của Slint cho các ô từ `label_cells`.
- Tọa độ chuột nhân scale factor trước `hit_test`. Hover là một phần tử Slint đè lên, không tô lại ảnh. Ngân sách p95 < 16,7 ms áp dụng cho hover, không cho lần dựng lại.

## 8. Tìm tệp trùng

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum DuplicateStrategy { ThreeTier, TwoTier }  // TwoTier: mốc so sánh RQ2
pub struct DuplicateOptions { pub strategy: DuplicateStrategy, pub profile: ScanProfile,
    pub min_file_size: u64 }           // mặc định ThreeTier, Auto, 4 KiB; giá trị 0 được nâng lên 1

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MemberRef { pub group_id: u32, pub member_index: u32 }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileFingerprint { pub unique_id: FileUniqueId, pub size: u64, pub mtime_100ns: u64 }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberStatus { Present, Recycled, Changed, Lost }      // chỉ Present được chọn hoặc được giữ
pub struct DuplicateMember { pub path: PathBuf, pub fingerprint: FileFingerprint, pub link_count: u32,
    pub suggested_keep: bool, pub status: MemberStatus }
pub struct DuplicateGroup { pub group_id: u32, pub file_size: u64, pub blake3: [u8; 32],
    pub reclaimable_bytes: u64, pub members: Vec<DuplicateMember> }
pub struct DuplicateResult { pub session: JobId, pub groups: Vec<DuplicateGroup>,
    pub reclaimable_bytes: u64, pub metrics: DuplicateMetrics }
pub struct DuplicateMetrics { pub files_seen: u64, pub skipped_small: u64, pub skipped_cloud_or_reparse: u64,
    pub skipped_protected_dirs: u64, pub skipped_no_identity: u64, pub skipped_over_limit: u64,
    pub hardlinks_collapsed: u64, pub changed_while_reading: u64, pub tier1_candidates: u64,
    pub tier2_files: u64, pub tier2_bytes_read: u64, pub tier3_files: u64, pub tier3_bytes_read: u64 }
```

`find_duplicates` gọi ngoài job đặt `session = JobId(0)`; controller thay bằng id thật.

**Không bao giờ vào danh sách:**
- Thư mục `$Recycle.Bin` và `System Volume Information`. Nếu một bản trong Thùng rác được coi là "bản giữ", lần làm trống Thùng rác sau đó sẽ xóa bản cuối cùng.
- `system_roots`, AppData (Local và Roaming), mọi thư mục tên `ZaloData`, `ZaloPC`, `.git`, `.hg`, `.svn`, `node_modules` (không phân biệt hoa thường). Tệp giống nhau ở đây là chủ ý của ứng dụng. Người dùng chọn gốc nằm trong vùng này thì trả `ProtectedRoot`.
- Tệp có cờ `SYSTEM`, tệp có reparse tag bất kỳ (gồm cả tệp OneDrive đã tải về) và tệp có `recall_risk() != NoneKnown`. `SafeTrash` cũng từ chối chúng, và xóa trong OneDrive sẽ xóa trên mọi thiết bị.
- Tệp không lấy được `FileUniqueId`: không chứng minh được hai đường dẫn là hai tệp khác nhau.

**Đường ống** (dùng lại bộ duyệt và bảng nút của mục 5–6; gốc trùng hoặc lồng nhau được bỏ bớt trước):

1. **Tầng 1:** nhóm theo size của listing, bỏ nhóm một tệp. Không đọc nội dung.
2. **Tầng 2:** mở tệp, `inspect_file` trên chính handle đó **trước khi đọc byte nào**. Từ đây size, mtime và định danh chỉ lấy từ handle; lệch size với listing thì loại. Tệp ≤ 32 KiB đọc hết một lần và có luôn hash toàn bộ; tệp lớn hơn băm 16 KiB đầu và 16 KiB cuối.
3. **Tầng 3:** BLAKE3 toàn bộ, buffer 128 KiB mỗi luồng, kiểm tra hủy mỗi 1 MiB. Fingerprint trước và sau khi băm phải bằng nhau và số byte đọc phải bằng size; sai thì loại tệp, tăng `changed_while_reading`.
4. Gộp các đường dẫn cùng `FileUniqueId`. Nhóm phải còn ít nhất hai `FileUniqueId` khác nhau.

Mở tệp khi quét: `share_mode(READ | WRITE | DELETE)` để không cản ứng dụng khác, `custom_flags(OPEN_REPARSE_POINT | OPEN_NO_RECALL | SEQUENTIAL_SCAN)`. Băm theo thứ tự đường dẫn để giảm seek.

- `reclaimable_bytes = file_size × min(s, n − 1)`, với `n` là số thành viên và `s` là số thành viên có `link_count == 1`. Xóa một hardlink không giải phóng dung lượng.
- `suggested_keep`, xét lần lượt: không nằm trong Downloads hoặc thư mục tên `Temp`/`Tmp`; mtime cũ nhất; đường dẫn ngắn nhất; thứ tự chữ cái. Mỗi nhóm có đúng một gợi ý.
- ADS (ví dụ `Zone.Identifier`) không được so sánh.

## 9. Xóa bản trùng

### 9.1 Plan gắn phiên, dùng một lần

```rust
/// Không Clone, không Default, không có constructor công khai.
pub struct DuplicateDeletePlan { /* private: session, revision, các nhóm */ }
impl DuplicateDeletePlan { pub fn summary(&self) -> &PlanSummary; }
pub struct PlanSummary { pub file_count: usize, pub group_count: usize, pub total_bytes: u64,
    pub reclaimable_bytes: u64, pub targets: Vec<PathBuf>, pub confirm_text: String }

#[non_exhaustive] #[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CleanupPlanError {
    NotStarted, StaleSession, EmptySelection, UnknownMember(MemberRef), MemberUnavailable(MemberRef),
    NoCopyLeft { group_id: u32 }, CleanupRunning, CleanupLocked, Spawn(SpawnError),
}

#[non_exhaustive] #[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupOutcome {
    Recycled { bytes: u64 }, Changed, InUse, KeptCopyUnverified, BinFull, Refused(TrashRefuseReason),
    Failed { detail: String }, NotAttempted, PermanentlyDeleted, Indeterminate { detail: String },
}
impl CleanupOutcome { pub fn message(&self) -> String; }    // câu tiếng Việt cho UI
pub struct CleanupItem { pub member: MemberRef, pub path: PathBuf, pub kept_path: Option<PathBuf>, pub outcome: CleanupOutcome }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum EmergencyStop { PermanentlyDeleted, Indeterminate }
pub struct CleanupReport { pub session: JobId, pub items: Vec<CleanupItem>, pub recycled_count: u64,
    pub recycled_bytes: u64, pub stop: Option<EmergencyStop>, pub notice: Option<String> }  // Clone
```

- UI chỉ gửi `MemberRef`; không có đường nào để đưa path tự do vào luồng xóa. Lựa chọn lặp lại được gộp.
- Xóa trùng **không phải** `ActionHandler`, nên không hiện trong menu `Tab`. App bắt buộc hiện hộp xác nhận từ `summary()` rồi mới gọi `execute_plan`.
- Phiên có `revision`. `execute_plan` nhận plan theo giá trị, kiểm tra lại `(session, revision)`, tăng `revision` rồi mới spawn. Plan đã dùng không chạy lại được; plan khác lập trước đó thành `StaleSession`. Spawn lỗi thì phải lập plan mới.
- Mỗi lúc chỉ có một job dọn. Cờ "đang dọn" là guard nằm trong closure, tự nhả khi job xong, panic, hoặc bị hủy lúc còn `Queued`.
- Sau khi dọn, `MemberStatus` được cập nhật; lần lập plan sau chỉ tính các bản `Present`.

### 9.2 Trình tự cho mỗi tệp

Mỗi nhóm lấy một **bản giữ** trước khi đụng tới tệp nào, thử `suggested_keep` rồi tới các bản không được chọn khác:

- **K1.** Mở để đọc với `share_mode(READ)`. Windows sẽ từ chối nếu ai đó đang mở để ghi hoặc xóa, và chặn mọi lượt ghi, xóa, đổi tên cho tới khi đóng handle.
- **K2.** `inspect_file` khớp fingerprint, không phải reparse point, `recall_risk == NoneKnown`.
- **K3.** Băm lại toàn bộ và khớp `blake3` của nhóm.
- Giữ handle mở **tới khi xong cả nhóm**. Không bản nào đạt thì cả nhóm nhận `KeptCopyUnverified`, không gọi `SafeTrash`.

Với mỗi tệp đích, theo đúng thứ tự:

- **T1.** Đã hủy hoặc đã dừng khẩn cấp: `NotAttempted`.
- **T2.** Thùng rác của ổ còn đủ chỗ (mục 9.4).
- **T3.** `entry_hint`, rồi mở với `share_mode(READ)`; `inspect_file` khớp fingerprint; băm lại khớp `blake3`; đóng handle. `ERROR_SHARING_VIOLATION` cho `InUse`; sai lệch khác cho `Changed`.
- **T4.** Ngay trước khi chuyển, `inspect_path` cả hai đường dẫn: đích và bản giữ đều khớp fingerprint, và `FileUniqueId` của chúng **khác nhau**.
- **T5.** Ghi mục này là `Indeterminate` vào báo cáo, gọi `move_to_trash(&[path])`, rồi thay bằng kết quả thật. Nếu panic giữa chừng, báo cáo vẫn đúng sự thật.

Băm lại là cần thiết vì size và mtime có thể giữ nguyên dù nội dung đã đổi; tệp chứa của VeraCrypt mặc định giữ nguyên mtime. Khe hở còn lại nằm giữa T4 và lúc Windows chuyển tệp: một thay đổi trong khoảng này sẽ theo tệp vào Thùng rác và còn khôi phục được, bản giữ vẫn bị khóa.

### 9.3 Xử lý từng kết quả của `SafeTrash`

| Kết quả | Hành động | Tiếp tục? |
|---|---|---|
| `Recycled` | Cộng số tệp, dung lượng; `MemberStatus::Recycled` | Có |
| `Refused(reason)` | Ghi lý do. `RecycleBinDisabled`, `CapacityUnknown`, `UnsupportedDriveOrUnc`: các tệp còn lại cùng volume nhận cùng lý do mà không đọc đĩa | Có |
| `Failed` | Ghi lỗi, không thử lại | Có |
| `Cancelled` | Ghi `NotAttempted` | Có |
| `PermanentlyDeleted` | **Dừng khẩn cấp.** Log `error`, `MemberStatus::Lost`, kết thúc phiên, **khóa chức năng dọn** (`CleanupLocked`) tới khi khởi động lại WinKit | Không |
| `Indeterminate` | **Dừng khẩn cấp**, không thử lại. `MemberStatus::Lost`, kết thúc phiên; phải quét lại mới dọn tiếp được | Không |
| Biến thể lạ, `items.len() != 1`, hoặc `path` không khớp | Coi là `Indeterminate` | Không |

- Sau `Refused`, `Failed`, `Cancelled`: `entry_hint` xác nhận tệp nguồn còn đó. Không còn thì nâng thành `Indeterminate`.
- Dừng khẩn cấp: mọi tệp chưa xử lý thành `NotAttempted`, không gọi `SafeTrash` thêm lần nào. Job gọi `set_partial_report` rồi trả `JobError::UserRecoverable`. Thông báo nêu tên tệp và đường dẫn bản giữ vừa được kiểm chứng.
- **UI đọc `cleanup_report(job).stop` trước `JobStatus`.** Nếu người dùng bấm hủy đúng lúc xảy ra sự cố, `JobManager` báo `Cancelled`, và chỉ báo cáo dọn mới giữ cảnh báo.
- Hủy có hiệu lực giữa hai tệp hoặc trong lúc băm, không ngắt lệnh chuyển đang chạy.
- `recycled_count > 0` thì `notice` là: "Đã chuyển {N} tệp ({X}) vào Thùng rác. Ổ đĩa chỉ có thêm chỗ trống sau khi bạn làm trống Thùng rác." UI đặt nút "Mở Thùng rác" bên cạnh.

### 9.4 Thùng rác sắp đầy

`SafeTrash` chỉ so kích thước **từng tệp** với hạn mức. Khi tổng dung lượng vượt hạn mức, Windows có thể tự xóa vĩnh viễn các mục cũ nhất, kể cả tệp WinKit vừa chuyển hoặc tệp người dùng đã bỏ vào từ trước. Vì vậy chỉ chuyển khi `used_bytes + size <= max_bytes`; thiếu chỗ thì `BinFull` kèm lời nhắc làm trống Thùng rác. Đọc `recycle_bin_status` một lần cho mỗi volume, tự cộng dồn, đọc lại sau mỗi 32 tệp. `max_bytes = None` hoặc đọc lỗi thì `Refused(CapacityUnknown)`.

### 9.5 Bất biến

| # | Bất biến | Test (`tests/cleanup.rs`) |
|---|---|---|
| I1 | Mỗi nhóm luôn còn ít nhất một bản đã băm lại và đang bị khóa suốt lúc chuyển | `keeps_verified_copy`: trong `move_to_trash` giả, mở bản giữ để ghi, xóa, đổi tên đều thất bại; nội dung khớp hash |
| I2 | Không lập được plan nếu nhóm không còn bản `Present` nào ngoài lựa chọn | `plan_rejects_all_copies`; lặp lại sau khi một bản đã `Recycled` |
| I3 | Bản giữ bị xóa, sửa, đang mở để ghi, hoặc đổi nội dung nhưng giữ size và mtime: dùng bản khác, hết thì không xóa | `kept_deleted`, `kept_modified`, `kept_open_for_write`, `kept_same_mtime`, `kept_falls_back` |
| I4 | Đích đổi theo bất kỳ cách nào ở I3 thì không chuyển | `target_*` tương ứng; đếm số lần gọi `SafeTrash` bằng 0 |
| I5 | T4 chạy cho **từng** tệp, sát lệnh chuyển | `reverify_before_each_move`: nhật ký gọi là `inspect(đích), inspect(giữ), move` cho mỗi tệp |
| I6 | Đích và bản giữ không bao giờ là cùng một tệp vật lý | `target_path_becomes_junction_to_kept`, `overlapping_roots`, `hardlinks_are_not_duplicates` |
| I7 | Sau `PermanentlyDeleted` hoặc `Indeterminate` không có lệnh chuyển nào nữa | `stop_on_permanent`, `stop_on_indeterminate`: 5 tệp, sự cố ở tệp 2, `SafeTrash` được gọi đúng 2 lần |
| I8 | Sự cố không bị che bởi lệnh hủy, panic hay kết quả lạ | `stop_visible_when_cancelled`, `panic_in_trash_is_indeterminate`, `malformed_batch_is_indeterminate`, `failed_but_source_missing` |
| I9 | Plan chỉ chạy một lần, đúng phiên | `stale_after_new_scan`, `second_plan_is_stale`, doctest `compile_fail` cho việc dùng plan hai lần |
| I10 | Không đẩy mục cũ ra khỏi Thùng rác | `bin_full_blocks_move`, `bin_capacity_unknown_blocks_move` |
| I11 | Bản trong `$Recycle.Bin` và vùng bảo vệ không thành thành viên | `recycle_bin_excluded`, `zalo_and_system_excluded` |
| I12 | Crate không gọi `remove_file`, `remove_dir*`, `rename`, không mở tệp để ghi | Test quét mã nguồn `src/` |

## 10. Cần thêm ở `winkit-win`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecycleBinStatus { pub used_bytes: u64, pub item_count: u64, pub max_bytes: Option<u64> }
/// SHQueryRecycleBinW cho ổ chứa `path`, cộng MaxCapacity mà SafeTrash đã đọc.
/// `max_bytes = None` khi không đọc được hạn mức.
pub fn recycle_bin_status(path: &Path) -> Result<RecycleBinStatus, WinBridgeError>;
```

Đây là điều kiện để bật xóa thật. Ngoài ra `read_dir_entries`, `entry_hint` và `inspect_path` phải nhận đường dẫn dài hơn 260 ký tự. Không cần thêm gì ở `winkit-core`.

## 11. Preset chỉ đọc

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum PresetKind { ZaloPc, Downloads }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum FolderAdvice { ReviewInExplorer, UseAppManager }
pub struct PresetFolder { pub path: PathBuf, pub title: String, pub explanation: String, pub advice: FolderAdvice,
    pub bytes: u64, pub size_text: String, pub file_count: u64 }
pub struct PresetReport { pub kind: PresetKind, pub found_roots: Vec<PathBuf>, pub total_bytes: u64,
    pub folders: Vec<PresetFolder>, pub categories: Vec<(FileCategory, u64, u64)>,   // byte, số tệp
    pub largest_files: Vec<(PathBuf, u64)>, pub guidance: String }                    // tối đa 20 tệp
```

- Chỉ đọc theo cấu trúc: báo cáo không chứa `MemberRef`, nên không có cách nào biến nó thành plan xóa.
- **Zalo PC:** dò `RoamingAppData\ZaloData`, `LocalAppData\ZaloPC`, `Documents\Zalo Received Files`, `Downloads\Zalo Received Files` và `custom_root`. Chỉ báo cáo nơi thật sự tồn tại. "Zalo Received Files" có lời khuyên `ReviewInExplorer`; mọi nơi khác là `UseAppManager` với hướng dẫn dùng mục quản lý dữ liệu trong Zalo. Thư mục con lạ được ghi "Dữ liệu nội bộ của Zalo", không đoán công dụng. `custom_root` của Zalo được controller thêm vào vùng bảo vệ của mục 8 tới khi thoát, vì thư mục đã chuyển chỗ có thể mang tên khác.
- **Downloads:** lấy từ `Places::downloads` hoặc `custom_root`; hiện nhóm loại tệp, thư mục con và tệp lớn nhất.
- Không tìm thấy thư mục nào là kết quả thành công với `found_roots` rỗng và lời giải thích.

## 12. Plugin

`ViewId` duy nhất là `"disk-radar"`; tab lấy từ `RadarState::tab`. Action khởi động job qua controller rồi trả `Navigate { view: "disk-radar", payload: None }`, để màn hình tự đọc `current()`.

| Action ID | Payload nhận | Kết quả |
|---|---|---|
| `disk-radar.open` | `Empty` | `Navigate` |
| `disk-radar.scan-folder` | `Files`, đúng 1 | `start_scan`, `Navigate` |
| `disk-radar.find-duplicates` | `Files`, từ 1 | `start_duplicate_scan`, `Navigate` |
| `disk-radar.analyze-zalo` | `Empty` | `start_preset`, `Navigate` |
| `disk-radar.analyze-downloads` | `Empty` | `start_preset`, `Navigate` |
| `disk-radar.open-recycle-bin` | `Empty` | `Done { message: None }` |

- Tất cả có `ActionRisk::Safe`. `describe` thuần bộ nhớ, không đoán path là tệp hay thư mục.
- Provider `disk-radar.commands` đưa ra bốn lệnh `Empty` ở trên (`payload: None`, `default_action_id` tương ứng), chấm điểm bằng `PreparedQuery::score` trên tiêu đề và từ khóa: "dung lượng", "ổ đĩa", "tệp trùng", "zalo", "downloads", "thùng rác". Khóa dạng `disk-radar.commands:open`.
- `StartError::CleanupRunning` thành `ActionError::UserRecoverable` "Đang dọn tệp trùng, hãy đợi xong rồi quét lại".

## 13. Kiểm thử

Chạy `cargo test -p winkit-disk-radar`. Test dùng tệp thật trong `CARGO_TARGET_TMPDIR` với `DiskAccess` bọc ngoài để tiêm lỗi, và `SafeTrash` giả. Ngoài mục 9.5:

- **Quét:** hardlink tính một lần; `file_id` 0 và `u128::MAX` không bị gộp nhầm; cùng `file_id` trên hai volume không bị gộp; junction không đi vào; ba quy tắc thư mục OneDrive; tệp cloud không bao giờ bị mở; `inspect_path` được gọi 0 lần khi listing đủ dữ liệu; thư mục bị từ chối không dừng lượt quét; hủy trả `Cancelled` kèm báo cáo.
- **Cây:** `size_of::<FileNode>() == 40`; tổng dòng khớp tổng; vượt trần 400.000 vẫn đúng tổng; tên surrogate lẻ dựng lại đúng path.
- **Treemap:** 50.000 tệp cho ≤ 2.000 ô; mỗi thư mục mở có ≤ 1 ô "Khác"; tổng byte khớp; diện tích tỷ lệ, không chồng lấn, không NaN; `hit_test` đúng ở tâm ô; khung 0×0 và 1×1; buffer sai độ dài trả lỗi.
- **RQ2:** hai chiến lược cho cùng tập nhóm. Dữ liệu A (cùng size, khác đầu/cuối): ba tầng đọc **ít hơn**. Dữ liệu B (mọi tệp trên 32 KiB đều trùng thật): ba tầng đọc **nhiều hơn** đúng 32 KiB mỗi tệp. Bench báo cáo cả hai.
- **Tệp trùng:** khác ở giữa, 0 byte, đúng 32 KiB và 32 KiB + 1, sửa trong lúc băm; `reclaimable_bytes` với hardlink.
- **Controller, plugin:** kết quả của lượt cũ không ghi đè lượt mới; job dọn bị hủy khi `Queued` nhả cờ; `stop` hai lần; `describe` với mọi loại payload.

**`windows_real.rs` (`--ignored --test-threads=1`):** vòng junction; hardlink; `page.htm` cùng `page_files/` còn nguyên; đường dẫn dài; `WinFileOperationTrash` chuyển rồi khôi phục khớp từng byte trong khi bản giữ đang bị khóa; tệp vượt hạn mức bị từ chối. Test chỉ dọn đúng mục do nó tạo, không làm trống Thùng rác.

## 14. Cần kiểm chứng tay

1. **OneDrive thật:** liệt kê thư mục chưa tải không kéo nội dung về; tệp đã tải có xuất hiện dưới dạng reparse point hay không.
2. **Thùng rác gần đầy** trên Windows 10 và 11: hành vi tự xóa mục cũ, và số từ `recycle_bin_status`. Thử với hạn mức nhỏ trên ổ phụ.
3. **Zalo PC:** vị trí dữ liệu trên nhiều máy và khi người dùng đổi thư mục lưu trữ. Mới thấy `RoamingAppData\ZaloData` trên một máy phát triển.
4. **HDD:** thời gian với `Auto` so với `HddSafe`.
5. **RAM và tốc độ thật** với 200.000 tệp, và độ mượt khi hover ở 1920×1080.

## 15. Tiêu chí hoàn thành

- [ ] `cargo fmt --check`, `clippy -D warnings` và `cargo test` của crate đều sạch.
- [ ] Mọi bất biến I1–I12 có test chạy thật và đạt.
- [ ] `windows_real.rs` đạt trên Windows 10 và 11 bằng tài khoản thường **trước khi** app bật nút xóa.
