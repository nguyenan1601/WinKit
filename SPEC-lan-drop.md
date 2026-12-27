# Spec: lan-drop (`crates/winkit-lan-drop`)

> **Trạng thái:** Bản chuẩn v2. Bản đồ: [CAPABILITY-MAP.md](./CAPABILITY-MAP.md) (Trụ cột 3). Chữ ký lõi: [docs/CONTRACTS-M1.md](./docs/CONTRACTS-M1.md).

## 1. Mục tiêu và phạm vi

Gửi tệp hoặc văn bản từ PC sang điện thoại trong cùng mạng: PC mở một máy chủ HTTP/1.1 cục bộ và hiện mã QR, điện thoại quét rồi tải bằng trình duyệt. Không cần cài app, Internet hay quyền Administrator.

**P0:** tải từng tệp gốc có `Range`, đúng tên tiếng Việt; tải nhiều tệp trong một ZIP `Stored` tạo ngay trên đường truyền, có `Content-Length` chính xác, không ghi tệp tạm; chia sẻ văn bản; tự chọn mạng, đổi mạng thủ công, gợi ý khi điện thoại không vào được. Chiều điện thoại → PC nằm sau Cargo feature `upload`, **mặc định tắt**.

**Không làm:** chia sẻ thư mục, ZIP64, TLS tự ký, QUIC, mDNS, tự sửa Windows Firewall, tuyên bố "mã hóa đầu cuối".

**Bất biến**
- Chỉ phụ thuộc nội bộ vào `winkit-core` và `winkit-win`; không dùng trực tiếp `slint`, `windows`, `windows-core` hay crate tính năng khác.
- Không mở cổng khi app khởi động. Cổng chỉ mở sau thao tác chia sẻ của người dùng, và mỗi lúc chỉ có một phiên phục vụ.
- Không nhận đường dẫn từ mạng: client chỉ gửi được token và chỉ số tệp.
- Không gửi byte nào từ tệp khác với tệp đã kiểm tra lúc mở phiên.

## 2. Dependency

| Crate | Khai báo | Dùng cho |
|---|---|---|
| `winkit-core`, `winkit-win` | `workspace = true` | Hợp đồng lõi, metadata tệp, danh sách mạng |
| `hyper` 1.13 | `default-features = false, features = ["http1", "server"]` | `http1::Builder`, kiểu `http`, trait `Body`, `Bytes` |
| `hyper-util` 0.1.22 | `default-features = false, features = ["tokio"]` | `TokioIo`, `TokioTimer` |
| `tokio` 1.55 | `workspace = true, features = ["rt", "net", "sync", "time", "macros"]` | Listener, `JoinSet`, kênh, `watch` |
| `tokio-util` 0.7 | `workspace = true` | `CancellationToken` |
| `blake3` 1.8 | `"1"` (chung với `disk-radar`) | So token, ETag, mã kiểm chứng |
| `crc32fast` 1.5 | `"1"` | CRC của ZIP |
| `getrandom` 0.4 | `"0.4"` | Token, khóa ETag, nonce CSP |
| `qrcode` 0.15 | `default-features = false` | Ma trận QR |
| `thiserror`, `tracing` | `workspace = true` | Lỗi, log |

- Dev: `tempfile = "3"`, `zip = { version = "9", default-features = false }` (đọc lại gói), `tokio` thêm `rt-multi-thread`. Test HTTP dùng `TcpStream` thô để gửi được cả yêu cầu sai chuẩn.
- **Không dùng `axum`:** đã tự chạy accept loop thì bốn route chỉ cần `hyper`. Không bật feature `tracing` của `hyper`, để URL chứa token không lọt vào log.

## 3. Cấu trúc và kiểm tra

`src/`: `plugin`, `controller`, `view` (kiểu cho UI), `platform`, `preflight`, `session` (thân job), `server` (accept loop, `ProgressIo`), `http` (Host, token, route, header, Range), `body`, `zip`, `page` + `page.html`, `qr`, `network`, `checksum`, `upload` (chỉ khi bật feature). `examples/hash_sink.rs` là công cụ đo mục 10.2. `tests/`: năm tệp ở mục 10.1.

`cargo test -p winkit-lan-drop` (ca tệp lớn thêm `-- --ignored`) và `cargo clippy -p winkit-lan-drop --all-targets -- -D warnings`, cả hai chạy thêm với `--features upload`; `cargo fmt -p winkit-lan-drop -- --check`.

## 4. API công khai

### 4.1 Plugin và action

```rust
pub const VIEW_LAN_DROP: ViewId = "lan-drop";

pub struct LanDropPlugin { /* .. */ }              // impl WinKitPlugin, Default
impl LanDropPlugin {
    pub fn new() -> Self;                          // SystemPlatform + LanDropLimits::default()
    pub fn with_platform(platform: Arc<dyn LanDropPlatform>, limits: LanDropLimits) -> Self;
    pub fn controller(&self) -> &Arc<LanDropController>;
}

/// Cổng test. Mọi hàm có thể chặn nên chỉ được gọi trong `tokio::task::spawn_blocking`.
pub trait LanDropPlatform: Send + Sync {
    fn interfaces(&self) -> Result<Vec<LanInterface>, WinBridgeError>;
    fn entry_hint(&self, path: &Path) -> Result<EntryHint, WinBridgeError>;
    fn inspect_path(&self, path: &Path, hint: EntryHint) -> Result<WinPathMeta, WinBridgeError>;
    fn inspect_file(&self, file: &std::fs::File) -> Result<WinPathMeta, WinBridgeError>;
}
pub struct SystemPlatform;                         // gọi thẳng winkit-win

#[derive(Debug, Clone)]
pub struct LanDropLimits {                         // mặc định và ý nghĩa: mục 6.1
    pub max_files: usize,
    pub max_connections: usize, pub max_connections_per_ip: usize,
    pub max_transfers: usize, pub max_transfers_per_ip: usize,
    pub max_bad_tokens_per_minute: u32,
    pub header_timeout: Duration, pub stall_timeout: Duration, pub drain_grace: Duration,
    pub network_poll: Duration,
    pub ttl_override: Option<Duration>,            // chỉ dùng cho test
}
```

| ID | Loại | Hành vi |
|---|---|---|
| `lan-drop` | plugin | `start` chỉ lưu `PluginContext`. `stop` ngắt phiên, xóa context, gọi nhiều lần được. |
| `lan-drop.open` | `CommandProvider` | Khớp "LAN Drop", "Gửi sang điện thoại", "Chia sẻ qua mã QR" bằng `PreparedQuery::score`; `:drop` và `:qr` khớp theo `q.raw`. `payload: None`, `default_action_id: Some("lan-drop.open-view")`. |
| `lan-drop.open-view` | action, `Safe` | `describe` chỉ trả `Some` với `Empty`. Trả `Navigate { view: VIEW_LAN_DROP, payload: None }`. |
| `lan-drop.share-qr` | action, `ModifiesState` | `describe` nhận `Files` không rỗng và `Text` có ký tự khác khoảng trắng, không I/O. Nhãn "Gửi sang điện thoại bằng mã QR". Trả `Navigate { view: VIEW_LAN_DROP, payload: Some(payload) }`. |

`Navigate` không mở cổng. Khi màn hình LAN Drop nhận payload, app gọi `controller.start(payload, options)`; đây là chỗ duy nhất khởi động phiên.

### 4.2 Controller

Mọi hàm trả về ngay và gọi được từ luồng UI.

```rust
impl LanDropController {
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<Arc<LanDropSnapshot>>;
    pub fn snapshot(&self) -> Arc<LanDropSnapshot>;

    /// Tạo job bằng `JobManager::spawn_async`; tiền kiểm và bind chạy trong job.
    pub fn start(&self, payload: ActionPayload, options: ShareOptions) -> Result<JobId, StartError>;
    /// Mở phiên mới cùng nguồn, token mới. Phiên cũ chỉ đóng khi phiên mới đã bind xong.
    pub fn switch_network(&self, ip: Ipv4Addr, on_active: OnActive) -> Result<JobId, StartError>;
    /// "Thu hồi ngay": ngắt cả lượt tải đang chạy.
    pub fn stop_sharing(&self);
    /// Đọc lại danh sách mạng và kiểm tra máy chủ. Không có phiên thì bỏ qua.
    pub fn recheck(&self);
    /// Nút "Tính mã kiểm chứng": băm BLAKE3 bằng `spawn_blocking`, hủy được, kết quả chỉ hiện trên PC.
    pub fn compute_checksums(&self) -> Result<JobId, StartError>;
}

#[derive(Default)]
pub struct ShareOptions { pub ttl: ShareTtl, pub network: Option<Ipv4Addr>, pub on_active: OnActive }
#[derive(Copy, Default, PartialEq, Eq)]
pub enum ShareTtl { #[default] Min10, Min30, Min60 }
#[derive(Copy, Default, PartialEq, Eq)]
pub enum OnActive { #[default] AskIfTransferring, Replace }

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    #[error("LAN Drop chưa sẵn sàng")] NotRunning,
    #[error("không có gì để chia sẻ")] NothingToShare,
    #[error("LAN Drop chỉ gửi được tệp và văn bản")] UnsupportedPayload,
    #[error("văn bản dài hơn 256 KiB, hãy lưu thành tệp rồi gửi")] TextTooLong,
    #[error("mỗi lần gửi được tối đa {max} tệp")] TooManyFiles { max: usize },
    /// UI hỏi lại, đồng ý thì gọi lại với `OnActive::Replace`.
    #[error("đang có {count} lượt tải dở")] TransferInProgress { count: usize },
    #[error("chưa có phiên chia sẻ nào")] NoActiveShare,
    #[error(transparent)] Spawn(#[from] SpawnError),
}
```

Chọn mạng bằng `Ipv4Addr` vì một card có nhiều địa chỉ thì `if_index` bị lặp. Trần văn bản 262.144 byte bằng trần clipboard của `winkit-win`.

### 4.3 Dữ liệu cho UI

Mọi kiểu là `Debug + Clone`.

```rust
#[derive(Default)]
pub struct LanDropSnapshot {
    pub rev: u64,
    pub active: Option<ActiveShare>,         // có thì hiện mã QR
    pub preparing: Option<PreparingShare>,   // có thể song song với `active` khi đang thay phiên
    pub last_closed: Option<ClosedShare>,
}
pub struct PreparingShare { pub job: JobId, pub label: String }

pub struct ActiveShare {
    pub job: JobId,
    pub url: ShareUrl,                       // Debug che token; as_str() để sao chép liên kết
    pub qr: QrMatrix,
    pub networks: Arc<[NetworkView]>,
    pub expires_at: SystemTime,
    pub draining: bool,                      // hết hạn, chỉ chờ các lượt tải dở
    pub network_lost: bool,
    pub content: SharedContent,
    pub skipped: Arc<[SkippedFile]>,
    pub zip_available: bool,
    pub stats: TransferStats,
    pub suggest_help: bool,                  // 20 giây chưa có thiết bị nào vào
    pub hints: Arc<[ConnectionHint]>,
}
impl ActiveShare { pub fn remaining(&self, now: SystemTime) -> Duration; }

pub struct NetworkView { pub ip: Ipv4Addr, pub label: String, pub kind: &'static str, pub selected: bool, pub selectable: bool }
pub enum SharedContent { Files(Arc<[FileView]>), Text { preview: String, bytes: usize } }
pub struct FileView { pub name: String, pub size: u64, pub size_label: String, pub source_changed: bool, pub checksum: ChecksumState }
pub enum ChecksumState { NotComputed, Computing, Ready(String), Failed(String) }
pub struct SkippedFile { pub name: String, pub reason: String }
pub struct TransferStats { pub active: usize, pub completed: u64, pub bytes_sent: u64, pub last_client_at: Option<SystemTime> }
pub struct ConnectionHint { pub code: &'static str, pub title: &'static str, pub steps: &'static [&'static str] }
pub struct ClosedShare { pub reason: CloseReason, pub message: String, pub hint: Option<String>, pub stats: TransferStats }
#[non_exhaustive]
pub enum CloseReason { Expired, Stopped, SwitchedNetwork, Replaced, NetworkLost, Cancelled, Failed }

pub struct QrMatrix { pub width: usize, pub modules: Arc<[bool]> }  // gồm viền trắng 4 ô; true = ô đen
impl QrMatrix { pub fn to_rgba8(&self, module_px: u32) -> (u32, Vec<u8>); }  // luôn đen trên trắng
pub fn format_bytes(bytes: u64) -> String;          // "1,02 GB" (hệ 1024, dấu phẩy thập phân)
pub const UNENCRYPTED_NOTICE: &str = "Đường truyền trong mạng nội bộ không được mã hóa. Với tệp riêng tư, hãy dùng Wi-Fi tin cậy hoặc điểm phát sóng của máy tính này.";
```

`UNENCRYPTED_NOTICE` luôn hiện cạnh mã QR. Bộ đếm lượt tải phát tối đa 4 lần/giây, chuyển trạng thái thì phát ngay. UI tự chạy đồng hồ mỗi giây bằng `remaining`.

## 5. Vòng đời phiên

### 5.1 Trong job
1. **Tiền kiểm** từng tệp trên luồng blocking, kiểm tra hủy giữa các tệp (mục 5.2).
2. **Chọn mạng**: IP người dùng chỉ định, nếu không thì mục đầu tiên theo thứ tự `MobileHotspot`, `LanWithGateway`, `LanNoGateway`. Không tự chọn `VirtualOrTunnel`. `LinkLocalOnly` luôn `selectable: false`.
3. **Bind** `TcpListener` vào đúng `(ip, 0)`, không bao giờ `0.0.0.0`. Cổng do hệ điều hành cấp.
4. **Sinh token**, URL, QR rồi mới công bố `active`. Nếu đang có phiên cũ, tới đây mới ngắt phiên cũ.
5. **Phục vụ** tới khi hết hạn, bị dừng, bị thay hoặc mất mạng.

Hai lệnh `start` liên tiếp: lệnh sau hủy phiên đang chuẩn bị của lệnh trước. Bước nào từ 1 đến 4 lỗi thì phiên đang chạy giữ nguyên; lỗi ra `JobError::UserRecoverable` và `last_closed`.

Phiên mới luôn có token, cổng và khóa ETag mới; máy chủ đang chạy không bao giờ bị sửa địa chỉ hay token.

### 5.2 Tiền kiểm tệp
Với mỗi path: `entry_hint(path)`, rồi `inspect_path(path, hint)`. Tệp không đạt vào `skipped`, các tệp còn lại vẫn chia sẻ. Không còn tệp nào thì job lỗi với lý do của tệp đầu tiên.

| Tình huống | Lý do hiện cho người dùng |
|---|---|
| Thư mục | "Đây là thư mục. Hãy mở thư mục và chọn các tệp cần gửi." |
| `is_name_surrogate` | "Đây là liên kết tới nơi khác. Hãy chọn tệp gốc." |
| `RecallRisk::Possible` | "Tệp mới chỉ có trên đám mây. Hãy chọn Luôn giữ trên thiết bị này rồi thử lại." |
| Không thấy / không có quyền | "Không tìm thấy tệp." / "Không có quyền đọc tệp." |

Path tương đối và path thiết bị (`\\.\`) bị từ chối; path trùng nhau chỉ giữ một. Lưu lại `FileUniqueId`, kích thước và `last_write_100ns` làm **dấu vết** của tệp.

**Mỗi lần mở để gửi:** `entry_hint` lại (tệp có thể vừa bị đẩy lên đám mây), mở bằng `std::fs::File` với `FILE_FLAG_SEQUENTIAL_SCAN`, rồi `inspect_file` trên chính handle đó và so dấu vết. Lệch thì không gửi byte nào. So `FileUniqueId` chặn được cả việc tráo path hoặc thư mục cha thành symlink. Hệ tệp không có định danh thì chỉ so kích thước và mtime.

**Trước khối cuối:** gọi lại `inspect_file`; tệp đã đổi thì không gửi khối cuối mà ngắt kết nối. Điện thoại nhận thiếu byte so với `Content-Length` nên không lưu nhầm bản trộn hai phiên bản. Không phát hiện được chương trình sửa tệp mà giữ nguyên cả kích thước lẫn mtime.

### 5.3 Kết thúc

| Nguyên nhân | Listener | Lượt tải dở | Kết quả job |
|---|---|---|---|
| Hết TTL | Đóng ngay | Chạy tiếp tối đa 5 phút | `Ok`, "Phiên chia sẻ đã hết hạn" |
| `stop_sharing` | Đóng ngay | Ngắt ngay | `Ok`, "Đã ngừng chia sẻ" |
| Đổi mạng | Đóng ngay | Ngắt ngay | `Ok`, "Đã chuyển sang mạng khác" |
| Phiên mới thay | Đóng ngay | Ngắt ngay | `Ok`, "Đã thay bằng lượt chia sẻ mới" |
| Hủy job, tắt app, `stop()` (gọi `jobs().cancel`) | Đóng ngay | Ngắt ngay | `Cancelled` kèm `partial_report` |
| Mất mạng | Đóng | Ngắt | `Err(UserRecoverable)`, gợi ý tạo mã mới |

- **Ngắt ngay:** mỗi kết nối chạy trong `JoinSet` và chờ chung một `CancellationToken`. Khi token hủy, gọi `http1::Connection::into_parts`, `TcpStream::set_zero_linger` rồi drop, nên dữ liệu còn trong bộ đệm hệ điều hành cũng bị bỏ.
- **TTL** tính bằng `Instant`, kiểm tra lại ở từng yêu cầu; đổi giờ hệ thống hay ngủ máy không kéo dài được phiên.
- **Mất mạng:** cứ 5 giây đọc lại danh sách mạng. IP biến mất thì bật `network_lost`; vắng ba lần liên tiếp thì đóng phiên. **Không tự mở phiên trên mạng mới**, vì đó có thể là Wi-Fi công cộng. UI hiện nút "Tạo mã mới trên mạng hiện tại".
- `JobReport.succeeded_count` là số lượt tải xong, `skipped_count` là số tệp bị bỏ qua. Tiến độ job: `done` là số byte đã gửi, `total: None`.

## 6. Máy chủ HTTP

### 6.1 Giới hạn (`LanDropLimits`, test có thể thu nhỏ)

| Giới hạn | Mặc định | Khi vượt |
|---|---:|---|
| `max_files` mỗi phiên | 1.000 | `StartError::TooManyFiles` |
| Kết nối đồng thời, tổng / mỗi IP | 64 / 8 | Đầy tổng thì ngắt kết nối **chưa có token đúng** lâu nhất; không có thì từ chối kết nối mới. Quá mức mỗi IP thì từ chối |
| Lượt tải đồng thời, tổng / mỗi IP | 8 / 4 | `503`, `Retry-After: 5` |
| `header_read_timeout` | 10 s | Đóng; áp dụng cả lúc chờ yêu cầu kế tiếp |
| Không đọc/ghi được byte nào | 60 s | Ngắt |
| Header | 64 dòng, 16 KiB | `431` |
| Token sai (`max_bad_tokens_per_minute`) | 10 lần/phút mỗi IP | Từ chối IP đó 60 s ngay khi accept; bảng giữ tối đa 256 IP |

- `http1::Builder` đặt `timer(TokioTimer::new())` (thiếu thì `header_read_timeout` panic), `header_read_timeout`, `max_headers`, `max_header_size`, `max_buf_size(64 KiB)`.
- `hyper` không có timeout ghi, nên `ProgressIo<TcpStream>` ghi lại lúc có byte đi qua gần nhất và tác vụ kết nối tự ngắt sau 60 s. Client mở tệp lớn rồi không đọc sẽ không giữ chỗ mãi.
- Trình duyệt tự xin `/favicon.ico`, `/apple-touch-icon*.png`, `/robots.txt`: trả 404 nhưng không tính là token sai.
- `accept` lỗi thì chờ 50 ms rồi thử lại. Panic trong một kết nối chỉ làm hỏng kết nối đó.
- **Lọc IP nguồn khi accept:** chỉ nhận client cùng subnet với card đã chọn, hoặc thuộc `10/8`, `172.16/12`, `192.168/16`, `100.64/10`. Nhờ vậy máy có IP công khai không phục vụ Internet, còn mạng trường học chia nhiều subnet vẫn dùng được.

### 6.2 Thứ tự kiểm tra mỗi yêu cầu
1. **Host:** đúng một header `Host`, bằng từng byte `ip:port` đã bind; dạng `GET http://...` thì authority cũng phải khớp. Sai hoặc thiếu: `421`, thân rỗng. Chặn DNS rebinding, và kết quả không phụ thuộc token.
2. **Token:** đoạn path đầu. So bằng `blake3::hash(nhận) == blake3::hash(thật)`; `PartialEq` của `blake3::Hash` chạy trong thời gian hằng và che cả độ dài.
3. **Còn hạn**, 4. **Phương thức** chỉ `GET`/`HEAD` (khác: `405`, `Allow: GET, HEAD`), 5. **Route.**

Ở bước 4, yêu cầu có thân cũng bị từ chối (`400`). Phản hồi lỗi ở bước 1–3 đều kèm `Connection: close`.

**Token sai hoặc hết hạn lộ gì:** token sai, token hết hạn, path lạ và chỉ số tệp ngoài phạm vi đều trả **cùng một `404`, cùng từng byte thân và cùng header**: "Liên kết không dùng được. Hãy quét lại mã QR trên máy tính." Trang không nêu WinKit, tên tệp hay lý do; kẻ quét mạng chỉ biết có một máy chủ HTTP. Hết hạn thì cổng đã đóng, kết nối mới bị từ chối ngay ở TCP.

### 6.3 Token và URL
- 16 byte từ `getrandom::fill`, viết thành 32 ký tự hex thường. URL `http://<ip>:<port>/<token>` dài tối đa 61 byte, vừa mã QR phiên bản 4 mức sửa lỗi M (62 byte), nên mã ít ô và dễ quét.
- Log chỉ ghi số job và IP client, không ghi token, URL, tên tệp hay nội dung.

### 6.4 Route

| Path | Trả về |
|---|---|
| `/{token}` | Trang điện thoại |
| `/{token}/f/{index}` | Tệp thứ `index` (thập phân, không số 0 thừa), hỗ trợ `Range` |
| `/{token}/all.zip` | Gói ZIP khi `zip_available`; `Accept-Ranges: none` |
| `/{token}/text.txt` | Văn bản, `text/plain; charset=utf-8` |

`HEAD` trả đúng header của `GET` (tự đặt `Content-Length`, thân rỗng), không mở luồng đọc và không chiếm suất tải.

**Header mọi phản hồi:** `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cross-Origin-Resource-Policy: same-origin`, CSP. Không có `Server` hay header CORS. CSP của trang: `default-src 'none'; style-src 'nonce-X'; script-src 'nonce-X'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`, nonce mới mỗi phản hồi. CSP của tệp: `default-src 'none'; sandbox`.

**Tệp luôn là `attachment`.** `Content-Type` lấy từ bảng ngắn theo đuôi (ảnh, video, âm thanh, PDF, Office, ZIP, TXT, APK). HTML, SVG, XML, JS và đuôi lạ là `application/octet-stream`.

**`Content-Disposition`:** `attachment; filename="<ascii>"; filename*=UTF-8''<pct>`.
- `filename*` giữ nguyên tên, mã hóa phần trăm mọi byte ngoài `attr-char` của RFC 5987.
- `<ascii>` là `fold_vietnamese(tên)`, thay ký tự ngoài ASCII, ký tự điều khiển, `"`, `\`, `%` bằng `_`.
- Trước đó bỏ ký tự đảo chiều U+202A–202E, U+2066–2069 khỏi tên để không giả được đuôi tệp.

### 6.5 Range và ETag
- ETag mạnh là 32 ký tự hex đầu của `blake3::keyed_hash(khóa phiên, dấu vết)`. Khóa ngẫu nhiên theo phiên nên không lộ số sê-ri ổ hay file ID.
- Hỗ trợ một dải: `a-b`, `a-`, `-n`. `b` vượt cuối thì cắt lại. Nhiều dải hoặc sai cú pháp: bỏ qua `Range`, trả `200`.
- `a >= size`, `-0`, hoặc tệp 0 byte: `416` kèm `Content-Range: bytes */<size>`. Số tràn `u64` xử lý như vượt cuối, không panic.
- `If-Range` chỉ khớp ETag mạnh giống hệt; khác, hoặc là ngày tháng, thì trả `200` cả tệp.
- `If-Match` không khớp: `412`. Android DownloadManager gửi header này khi tải tiếp.
- Tệp nguồn đã đổi hoặc mất: `409` với trang "Tệp đã thay đổi trên máy tính. Hãy tạo mã mới.", và UI bật `source_changed`.

### 6.6 Luồng dữ liệu
`ShareBody` cài `hyper::body::Body`, `size_hint` chính xác. Một luồng `spawn_blocking` cho mỗi lượt tải đọc khối 256 KiB vào `mpsc` dung lượng 2; client chậm thì luồng đọc tự chờ. Drop thân sẽ đóng kênh và dừng đọc. RAM tối đa khoảng 1 MiB mỗi lượt.

`ShareBody` tự đếm byte và trả lỗi khi thiếu hoặc thừa, vì `hyper` âm thầm cắt phần thừa. "Xong" nghĩa là đã giao đủ byte cho kết nối; UI ghi "Đã gửi", không khẳng định điện thoại đã lưu.

## 7. Gói ZIP

Tự viết, chỉ dùng `crc32fast`. Mọi mục là `Stored`, cờ `0x0808` (data descriptor + tên UTF-8), phiên bản 20. CRC và hai trường size trong local header bằng 0; data descriptor có chữ ký, size 4 byte.

```rust
pub(crate) struct ZipPlan { /* entries, offset, total_len */ }
impl ZipPlan {
    /// `None` nếu cần ZIP64: một tệp, một offset hoặc cả gói >= 0xFFFF_FFFF byte, hay quá 65.534 mục.
    pub(crate) fn new(files: &[SharedFile]) -> Option<Self>;
    pub(crate) fn content_length(&self) -> u64;   // 22 + Σ (110 + 2·len(tên UTF-8) + size)
}
```

- 110 byte mỗi mục = local header 30 + descriptor 16 + central header 46 + extra "UT" `0x5455` 9 byte × 2. Extra này giữ mtime theo UTC; mtime ngoài khoảng `i32` thì kẹp về biên để công thức không đổi. Đã dựng mẫu có tên tiếng Việt và tệp 0 byte: độ dài khớp, Python `zipfile`, Info-ZIP `unzip` và `Expand-Archive` đều đọc được.
- Trường giờ DOS ghi theo UTC. Công cụ bỏ qua "UT", như Windows Explorer, sẽ hiện lệch 7 giờ cho tới khi có helper ở mục 11.
- Tên mục chỉ là tên tệp, không có thư mục. Trùng tên (không phân biệt hoa thường) thì thêm ` (2)`, ` (3)` trước phần mở rộng, kiểm tra cả trùng với tên có sẵn.
- Đọc đúng số byte đã khai. Nguồn ngắn hơn, dài hơn hoặc đổi dấu vết thì ngắt kết nối và không ghi central directory.
- `zip_available == false` thì ẩn nút tải tất cả, trang ghi: "Gói từ 4 GB trở lên không tải chung được. Hãy tải từng tệp."
- Gói không tải tiếp được; trang ghi điều này cạnh nút khi gói trên 500 MB.
- `ZipInputStream` của Java từ chối `Stored` kèm descriptor; đây là giới hạn đã biết.

## 8. Trang điện thoại và gợi ý kết nối

### 8.1 Trang điện thoại
Một phản hồi HTML dưới 12 KB chưa tính dữ liệu, không tải thêm gì. Tải tệp là liên kết `<a>` thường nên chạy được cả khi JS tắt. Mọi chuỗi động được escape `& < > " '` và bọc `<bdi>`.

| Biến | Sáng | Tối |
|---|---|---|
| `--canvas` | `#F3F5F8` | `#141922` |
| `--surface` | `#FFFFFF` | `#1C2330` |
| `--border` | `#DDE3EC` | `#303A4C` |
| `--text` | `#18202E` | `#E8ECF4` |
| `--secondary` | `#586377` | `#9DA9BD` |
| `--accent` | `#2C4FA3` | `#8FACF2` |
| `--on-accent` | `#FFFFFF` | `#141922` |

Mọi cặp chữ/nền đạt từ 5,5:1. `--border` quá nhạt để tự nó báo hiệu, nên nút phụ dùng chữ và viền `--accent`.

Một cột rộng tối đa 560 px, lề 16 px cộng `env(safe-area-inset-*)`, theo `prefers-color-scheme`, `<html lang="vi">`, font hệ thống 17 px, không chặn phóng to, bo góc 12 px, không đổ bóng.
1. **Tiêu đề** là thứ đang nhận: tên tệp, "12 tệp · 340 MB", hoặc "Văn bản từ máy tính". Tên dài xuống dòng, không cắt đuôi tệp.
2. **Một nút chính** cao 52 px: "Tải xuống · 1,02 GB", "Tải tất cả (.zip) · 340 MB", hoặc "Sao chép".
3. **Danh sách** khi có từ hai tệp: cả hàng (từ 56 px) là vùng bấm. **Văn bản** nằm trong `<pre>` tự xuống dòng, chọn được bằng tay, kèm nút phụ "Tải về (.txt)".
4. **Thời hạn** "Còn 9:41"; còn một phút thì báo một lần qua `aria-live="polite"`.
5. **Chân trang:** "Tệp đi thẳng từ máy tính sang máy này, không qua Internet. Đường truyền không mã hóa." và `<details>` "Không tải được?": mở bằng Safari hoặc Chrome thay vì trình duyệt trong ứng dụng quét mã (có nút "Sao chép liên kết"); trên iPhone, tệp nằm trong ứng dụng Tệp, mục Tải về.

JS dưới 2 KB:
- **Đồng hồ:** server gửi số giây còn lại, trang cộng vào `Date.now()` lúc tải nên đồng hồ điện thoại lệch cũng không sao. Hết giờ thì thay nút bằng "Liên kết đã hết hạn. Hãy tạo mã mới trên máy tính." Nhờ đó server không cần tiết lộ lý do hết hạn.
- **Sao chép:** `navigator.clipboard` nếu `isSecureContext`, nếu không thì `textarea` ẩn + `execCommand('copy')`. Thất bại thì bôi chọn sẵn văn bản và hiện "Hãy giữ vào phần đã chọn để sao chép".

Trang lỗi 404, 409, 503 dùng chung khung, một câu, không JS. Câu của 503: "Máy tính đang gửi nhiều tệp cùng lúc. Hãy thử lại sau vài giây."

### 8.2 Khi điện thoại không vào được
Job tính sẵn `hints`, UI chỉ hiển thị. Sau 20 giây chưa có client nào khác chính máy này thì bật `suggest_help`.

| `code` | Khi nào | Nội dung chính |
|---|---|---|
| `server-not-responding` | Tự kết nối tới `ip:port` thất bại trong 500 ms | Tạo mã mới |
| `virtual-network` | Đang chọn `VirtualOrTunnel` | Chọn Wi-Fi/LAN |
| `several-networks` | Có từ hai mạng chọn được | Thử mạng khác trong danh sách |
| `same-wifi` | Luôn có | Cùng Wi-Fi; tạm tắt dữ liệu di động và VPN trên điện thoại |
| `firewall` | Luôn có | Windows có thể đang chặn WinKit; tài khoản thường cần nhờ người quản trị cho phép |
| `client-isolation` | Chưa bật Mobile Hotspot | Wi-Fi công cộng hay chặn các máy thấy nhau. Bật Điểm phát sóng di động, nối điện thoại vào, bấm "Làm mới mạng" |

Tự kết nối thành công **không** được hiện thành dấu hiệu tốt, vì nó không chứng minh điện thoại vào được. `recheck()` chỉ cập nhật `networks` và `hints`; đổi mạng luôn do người dùng chọn.

## 9. Điện thoại → PC (feature `upload`, mặc định tắt)

Tắt feature thì không có route, kiểu công khai hay dependency nào của phần này. Chỉ làm sau khi qua cổng 10.2.

- Phiên nhận tách khỏi phiên gửi: controller thêm `start_receive`, `approve_upload`, `reject_upload`; snapshot thêm `pending_upload`.
- Điện thoại gửi danh sách tên + kích thước (tối đa 32 KiB, 20 tệp); PC hiện yêu cầu trong 60 s. Chấp nhận thì cấp cho mỗi tệp một vé 128 bit dùng một lần.
- **Mỗi tệp một request, thân thô** (`fetch(url, { method: "POST", body: file })`). `Origin` phải bằng gốc của phiên. Trần 2 GiB mỗi tệp, 4 GiB mỗi phiên; đếm byte thật, vượt số đã duyệt thì `413`.
- Ghi vào `.winkit-part-<hex>` trong thư mục đích, guard RAII xóa khi lỗi. Đủ byte thì `sync_all`, gắn `Zone.Identifier` (`ZoneId=3`), giữ chỗ tên đích bằng `create_new`, rồi `rename` đè lên đúng tệp giữ chỗ. Tên đã có thì thử ` (2)`; không bao giờ ghi đè tệp của người dùng.
- Làm sạch tên theo thứ tự: lấy phần sau `/` và `\` cuối; bỏ ký tự điều khiển và đảo chiều; thay `< > : " | ? *` bằng `_` (chặn cả ADS); bỏ dấu cách và `.` ở cuối; rỗng thành `tep-khong-ten`; tên thiết bị (`CON`, `NUL`, `COM0–9¹²³`, `LPT0–9¹²³`..., kể cả có đuôi) thêm `_` ở đầu; cắt còn 150 ký tự, giữ phần mở rộng.

## 10. Kiểm thử

### 10.1 Tự động
Mọi test bind `127.0.0.1` qua `LanDropPlatform` giả nên không bật hộp thoại tường lửa.

- **`plugin_contract`**: ID khớp mục 4.1, mọi `default_action_id` đều đã đăng ký; `open-view` chỉ nhận `Empty`; `share-qr` từ chối payload không hợp lệ; `describe` không gọi platform; phiên đang chạy không chiếm suất `spawn_blocking` của `JobManager`.
- **`http_download`**: đủ mã `200/206/409/412/416`; ba dạng dải, nhiều dải, số tràn, tệp 0 byte; `If-Range` khớp/lệch/ngày tháng; ghép mảnh khớp BLAKE3; `HEAD` khớp `GET`; tên NFC/NFD, có `"`, `%`, U+202E; `.html`, `.svg` ra `octet-stream`. Sửa tệp giữa lúc tải thì client nhận thiếu byte; tráo path sang tệp cùng size và mtime không lộ byte nào; tệp cloud-only không hề bị mở.
- **`zip_bundle`**: `Content-Length` bằng số byte nhận; crate `zip` đọc lại khớp nội dung và CRC; các ca trùng tên, kể cả với `a (2).txt` có sẵn; sát hai phía ngưỡng ZIP64 (size giả); nguồn ngắn/dài hơn thì ngắt; không sinh tệp mới trên đĩa.
- **`hostile_input`**: mọi ca `Host`/authority sai đều `421` dù token đúng hay sai; bốn loại `404` giống nhau từng byte; `..`, `%2e%2e`, `\`, chỉ số lạ; `POST`, `OPTIONS`; header quá dài/quá nhiều/nhỏ giọt; client không đọc; giới hạn mỗi IP; kết nối rác lấp đầy không chặn được người có token; khóa IP sau 10 token sai; lọc IP nguồn; `<script>` trong tên tệp và văn bản; log không chứa token.
- **`session_lifecycle`**: `start` trả về khi platform giả còn bị chặn; từng dòng của bảng 5.3; đổi mạng ra token và cổng mới, bind lỗi thì phiên cũ còn sống; `TransferInProgress`; thứ tự chọn mạng; `stop()` hai lần.
- **`#[ignore]`**: tệp 1 GiB qua loopback, tải liền và tải ngắt quãng, khớp BLAKE3, RAM tăng dưới 16 MiB.

### 10.2 Quy trình đo cổng "1 GB khớp BLAKE3"
1. Tạo tệp ngẫu nhiên 1 GiB, chia sẻ, bấm "Tính mã kiểm chứng" trên PC.
2. Tải trên điện thoại; giữa chừng tạm dừng rồi tiếp tục một lần.
3. Đưa tệp về PC. Android: chép qua cáp USB rồi băm. iPhone không cho chép mục Tải về qua cáp, nên chạy `cargo run -p winkit-lan-drop --example hash_sink`: trang này nhận tệp bằng POST thô, băm BLAKE3 theo luồng và in kết quả, không ghi đĩa. Chỉ dùng trên mạng tin cậy.
4. Đạt khi độ dài và BLAKE3 khớp ở cả bốn ô: iOS Safari, Android Chrome × Wi-Fi, Mobile Hotspot.

## 11. Nhu cầu ngoài hợp đồng hiện có

Crate này **không cần thêm gì bắt buộc** từ `winkit-core` hay `winkit-win`. Hai bổ sung nên có trong `winkit-win`:

```rust
// Cho nút "Chọn tệp" của desktop-ui: IFileOpenDialog trên luồng STA riêng. Người dùng hủy thì nhận Vec rỗng.
pub fn pick_files(owner: raw_window_handle::WindowHandle<'_>, title: &str)
    -> Result<std::sync::mpsc::Receiver<Vec<PathBuf>>, WinBridgeError>;
// P1: (ngày, giờ) DOS theo múi giờ của máy, để ZIP hiện đúng giờ trong Windows Explorer.
pub fn filetime_to_local_dos(last_write_100ns: u64) -> Option<(u16, u16)>;
```

## 12. Cần kiểm chứng tay
1. **Windows Firewall với tài khoản thường, làm trước tiên:** lần đầu mở cổng hiện gì, bấm Hủy thì sao, có cách nào không cần admin không. Đây là rủi ro lớn nhất của trụ cột.
2. Quy trình 10.2 trên iPhone và Android thật; tạm dừng/tiếp tục có dùng `Range` không khi có `no-store`.
3. Mở ZIP bằng ứng dụng Tệp của iOS và Files của Android: tên tiếng Việt, tệp 0 byte.
4. Quét bằng camera iOS, camera Android và Zalo; tải trong trình duyệt nhúng của Zalo.
5. Cảnh báo "Không an toàn" và chế độ chỉ HTTPS của Safari, Chrome với IP nội bộ; nút sao chép trên HTTP; chế độ tối, chữ lớn, VoiceOver/TalkBack.
6. Tệp OneDrive thật (chỉ trên đám mây, đã tải về, luôn giữ); đổi Wi-Fi, bật/tắt Mobile Hotspot, ngủ máy khi đang chia sẻ.

## 13. Ranh giới và nghiệm thu
- **Hỏi trước:** thêm dependency; đổi chữ ký mục 4; nới giới hạn mục 6.1; cho chia sẻ thư mục.
- **Không bao giờ:** bind `0.0.0.0`; ghi token vào log; tự gọi `netsh` hay xin UAC; tự chuyển phiên sang mạng khác; bật `upload` trong bản phát hành trước khi qua cổng.
- **Xong khi:** các lệnh mục 3 sạch ở cả hai cấu hình feature; đủ ca mục 10.1; `cargo tree` không có `axum`, `async_zip`, `quinn`, `slint`; đạt cổng 10.2.
