//! Các trait mà plug-in hiện thực.

use std::fmt;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::error::{ActionError, PluginError};
use crate::jobs::JobManager;
use crate::payload::{ActionDescriptor, ActionOutcome, ActionPayload};
use crate::query::{Query, ResultSink};

/// Thông tin nhận diện plug-in.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PluginManifest {
    /// Khớp `^[a-z][a-z0-9_-]*$`, duy nhất toàn ứng dụng.
    pub id: &'static str,
    /// Tên hiển thị.
    pub name: &'static str,
    /// Phiên bản.
    pub version: &'static str,
    /// Mô tả ngắn.
    pub description: &'static str,
}

/// Dịch vụ nền tảng trao cho plug-in. Clone rẻ.
///
/// Không bao giờ chứa `Arc<PluginRegistry>` (tạo chu trình `Arc`) hay đối tượng gắn với luồng UI
/// như Slint, HWND, COM.
#[derive(Clone)]
pub struct PluginContext {
    jobs: Arc<JobManager>,
    shutdown: CancellationToken,
}

impl PluginContext {
    /// Tạo ngữ cảnh từ trình quản lý tác vụ và tín hiệu tắt ứng dụng.
    pub fn new(jobs: Arc<JobManager>, shutdown: CancellationToken) -> Self {
        Self { jobs, shutdown }
    }

    /// Trình quản lý tác vụ nền dùng chung.
    pub fn jobs(&self) -> &Arc<JobManager> {
        &self.jobs
    }

    /// Bị hủy khi ứng dụng bắt đầu tắt.
    pub fn shutdown_token(&self) -> &CancellationToken {
        &self.shutdown
    }
}

impl fmt::Debug for PluginContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginContext")
            .field("shutting_down", &self.shutdown.is_cancelled())
            .finish_non_exhaustive()
    }
}

/// Một hành động áp dụng được lên [`ActionPayload`].
pub trait ActionHandler: Send + Sync {
    /// Dạng `<plugin_id>.<tên>`, không đổi trong suốt vòng đời.
    fn id(&self) -> &'static str;

    /// Trả `None` nếu không hỗ trợ `payload`. Chỉ được dùng dữ liệu trong bộ nhớ, cấm I/O đĩa
    /// hoặc mạng, vì hàm chạy mỗi khi giao diện dựng danh sách hành động.
    ///
    /// `ActionDescriptor::id` phải trùng [`Self::id`], nếu không hành động bị bỏ qua.
    fn describe(&self, payload: &ActionPayload) -> Option<ActionDescriptor>;

    /// Phải trả về nhanh. Việc nặng giao cho [`JobManager::spawn_blocking`] hoặc
    /// [`JobManager::spawn_async`] rồi trả [`ActionOutcome::Started`].
    fn execute(
        &self,
        ctx: &PluginContext,
        payload: ActionPayload,
    ) -> Result<ActionOutcome, ActionError>;
}

/// Nguồn kết quả cho ô tìm kiếm.
pub trait CommandProvider: Send + Sync {
    /// Dạng `<plugin_id>.<tên>`, không đổi trong suốt vòng đời.
    fn id(&self) -> &'static str;

    /// Chạy đồng bộ, chỉ tra cấu trúc trong bộ nhớ.
    ///
    /// Luôn được gọi trên worker của `rayon::ThreadPool` tìm kiếm dành riêng cho provider này, nên
    /// có thể chia việc bằng `rayon::join`; hoàn tất được dù pool chỉ có một luồng. Không giữ khóa
    /// nào khi gọi `join`, `scope` hay `install`: trong lúc chờ, worker có thể chạy một việc con
    /// khác trên cùng luồng.
    ///
    /// Kiểm tra `cancel.is_cancelled()` ít nhất mỗi 4.096 mục và tự giữ top-K cục bộ (khuyến nghị
    /// 200) trước khi đẩy vào `sink`. `q.prepared` là `None` khi truy vấn không có gì để so khớp
    /// theo dấu tiếng Việt; `q.raw` luôn là nguyên văn người dùng gõ.
    ///
    /// Mỗi provider chỉ chạy một truy vấn tại một thời điểm: nếu lần gọi trước bỏ qua tín hiệu hủy
    /// thì truy vấn mới của chính provider đó phải chờ, còn provider khác không bị ảnh hưởng.
    ///
    /// Provider bất đồng bộ có thể clone `sink` và `cancel` rồi tự spawn; truy vấn chỉ hoàn tất
    /// khi mọi bản clone của `sink` đã bị drop.
    fn query(&self, q: &Query, sink: &ResultSink, cancel: &CancellationToken);
}

/// Một plug-in trong tiến trình.
///
/// `manifest`, `commands` và `actions` được gọi đúng một lần, **trước** `start`, và không được có
/// tác dụng phụ.
pub trait WinKitPlugin: Send + Sync {
    /// Thông tin nhận diện.
    fn manifest(&self) -> &PluginManifest;

    /// Khởi động tài nguyên nền. Nếu trả lỗi, plug-in phải tự dọn phần đã tạo: `stop` không được
    /// gọi cho plug-in khởi động thất bại.
    fn start(&self, ctx: &PluginContext) -> Result<(), PluginError>;

    /// Ngừng producer và giải phóng tài nguyên. Phải idempotent.
    fn stop(&self);

    /// Các nguồn kết quả tìm kiếm.
    fn commands(&self) -> Vec<Arc<dyn CommandProvider>>;

    /// Các hành động.
    fn actions(&self) -> Vec<Arc<dyn ActionHandler>>;
}
