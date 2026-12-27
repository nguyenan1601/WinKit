//! Tác vụ nền: giới hạn đồng thời, tiến độ, hủy hợp tác và cô lập panic.
//!
//! # Theo dõi tác vụ
//!
//! Kho snapshot là nguồn sự thật, kênh broadcast chỉ báo có thay đổi. Bên nhận phải:
//!
//! 1. gọi [`JobManager::subscribe`] **trước**, rồi mới đọc [`JobManager::snapshots`];
//! 2. bỏ mọi sự kiện có `rev` không lớn hơn `rev` đã thấy của cùng [`JobId`];
//! 3. khi gặp `RecvError::Lagged`, đọc lại toàn bộ bằng [`JobManager::snapshots`];
//! 4. gọi [`JobManager::ack_terminal`] sau khi đã hiển thị kết quả cuối.
//!
//! Sự kiện tiến độ bị giãn theo [`JobManagerConfig::progress_throttle`]; sự kiện chuyển trạng thái
//! thì không bao giờ.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::Poll;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::{Semaphore, broadcast, watch};
use tokio_util::sync::CancellationToken;

use crate::error::{JobError, SpawnError};
use crate::sync::{catch_panic, lock};

const EVENT_CAPACITY: usize = 256;
const MAX_FINISHED_JOBS: usize = 64;
const MAX_FAILED_ITEMS: usize = 100;
const MAX_FAILURE_TEXT_CHARS: usize = 1024;

/// Định danh tác vụ, tăng dần theo thứ tự tạo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JobId(pub u64);

/// Tiến độ của tác vụ đang chạy.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JobProgress {
    /// Khối lượng đã làm.
    pub done: u64,
    /// Tổng khối lượng, `None` khi chưa biết.
    pub total: Option<u64>,
    /// Mục đang xử lý.
    pub detail: Option<String>,
}

/// Một mục xử lý lỗi trong tác vụ.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JobFailedItem {
    /// Đường dẫn hoặc tên mục.
    pub target: String,
    /// Mã lỗi ngắn, ổn định.
    pub code: String,
    /// Mô tả cho người dùng.
    pub detail: String,
}

/// Báo cáo kết quả. Lỗi từng mục là dữ liệu ở đây, không làm cả tác vụ thất bại.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JobReport {
    /// Câu tóm tắt cho người dùng.
    pub summary: String,
    /// Số mục thành công.
    pub succeeded_count: u64,
    /// Số mục bỏ qua.
    pub skipped_count: u64,
    /// Tổng số mục lỗi, kể cả những mục không còn trong `failed_items`.
    pub failed_count: u64,
    /// Tối đa 100 lỗi gần nhất. Thêm bằng [`Self::push_failure`].
    pub failed_items: Vec<JobFailedItem>,
}

impl JobReport {
    /// Ghi nhận một mục lỗi: luôn tăng `failed_count`, chỉ giữ 100 mục gần nhất và cắt bớt phần
    /// giữa của chuỗi quá 1.024 ký tự.
    pub fn push_failure(&mut self, item: JobFailedItem) {
        self.failed_count = self.failed_count.saturating_add(1);
        if self.failed_items.len() >= MAX_FAILED_ITEMS {
            let excess = self.failed_items.len() + 1 - MAX_FAILED_ITEMS;
            self.failed_items.drain(..excess);
        }
        self.failed_items.push(JobFailedItem {
            target: elide_middle(item.target),
            code: elide_middle(item.code),
            detail: elide_middle(item.detail),
        });
    }

    /// `failed_items` là trường công khai nên tác vụ có thể tự đẩy quá giới hạn.
    fn capped(mut self) -> Self {
        let len = self.failed_items.len();
        if len > MAX_FAILED_ITEMS {
            self.failed_count = self.failed_count.max(len as u64);
            self.failed_items.drain(..len - MAX_FAILED_ITEMS);
            self.failed_items.shrink_to_fit();
        }
        self
    }
}

/// Giữ cả đầu lẫn cuối, vì với đường dẫn thì tên tệp nằm ở cuối.
fn elide_middle(text: String) -> String {
    if text.len() <= MAX_FAILURE_TEXT_CHARS {
        return text;
    }
    let count = text.chars().count();
    if count <= MAX_FAILURE_TEXT_CHARS {
        return text;
    }
    let head = MAX_FAILURE_TEXT_CHARS / 2;
    let tail = MAX_FAILURE_TEXT_CHARS - head - 1;
    let mut out: String = text.chars().take(head).collect();
    out.push('…');
    out.extend(text.chars().skip(count - tail));
    out
}

/// Trạng thái tác vụ: `Queued → Running → kết thúc`, hoặc `Queued → Cancelled`.
///
/// Trạng thái kết thúc đầu tiên thắng và không bao giờ thay đổi.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum JobStatus {
    /// Đang chờ tới lượt.
    Queued,
    /// Đang chạy.
    Running(JobProgress),
    /// Hoàn thành, có thể kèm lỗi ở một số mục.
    Succeeded(JobReport),
    /// Thất bại toàn cục.
    Failed {
        /// Nguyên nhân.
        error: JobError,
        /// Phần đã làm được, nếu tác vụ có báo.
        partial_report: Option<JobReport>,
    },
    /// Đã hủy.
    Cancelled {
        /// Phần đã làm được, nếu tác vụ có báo.
        partial_report: Option<JobReport>,
    },
}

impl JobStatus {
    /// `true` nếu tác vụ đã kết thúc và trạng thái không đổi nữa.
    pub fn is_terminal(&self) -> bool {
        match self {
            Self::Queued | Self::Running(_) => false,
            Self::Succeeded(_) | Self::Failed { .. } | Self::Cancelled { .. } => true,
        }
    }
}

/// Ảnh chụp trạng thái tại một phiên bản.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JobSnapshot {
    /// Tác vụ.
    pub id: JobId,
    /// Tăng đơn điệu trên toàn bộ [`JobManager`]; cùng `rev` thì cùng nội dung.
    pub rev: u64,
    /// Nhãn hiển thị.
    pub label: Arc<str>,
    /// Trạng thái.
    pub status: JobStatus,
}

/// Cấu hình [`JobManager`]. Các giá trị số luồng bằng 0 được coi là 1.
#[derive(Debug, Clone)]
pub struct JobManagerConfig {
    /// Số tác vụ `spawn_blocking` chạy đồng thời.
    pub max_bg_workers: usize,
    /// Số luồng của pool CPU dùng chung.
    pub cpu_threads: usize,
    /// Số tác vụ chưa kết thúc tối đa; vượt quá thì trả [`SpawnError::QueueFull`].
    pub max_active_jobs: usize,
    /// Khoảng cách tối thiểu giữa hai sự kiện tiến độ của cùng một tác vụ.
    pub progress_throttle: Duration,
}

impl Default for JobManagerConfig {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let workers = (cores / 2).clamp(1, 4);
        Self {
            max_bg_workers: workers,
            cpu_threads: workers,
            max_active_jobs: 256,
            progress_throttle: Duration::from_millis(100),
        }
    }
}

/// Quản lý tác vụ nền. Mọi phương thức đồng bộ gọi được từ luồng bất kỳ và không chặn.
pub struct JobManager {
    inner: Arc<Inner>,
}

impl JobManager {
    /// `handle` phải thuộc runtime đã bật bộ định thời (`enable_time` hoặc `enable_all`).
    pub fn new(handle: Handle, config: JobManagerConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                slots: Arc::new(Semaphore::new(
                    config.max_bg_workers.clamp(1, Semaphore::MAX_PERMITS),
                )),
                handle,
                config,
                cpu_pool: OnceLock::new(),
                updates: broadcast::Sender::new(EVENT_CAPACITY),
                active: watch::Sender::new(0),
                state: Mutex::new(State {
                    accepting: true,
                    next_id: 1,
                    last_rev: 0,
                    jobs: BTreeMap::new(),
                    finished: VecDeque::new(),
                }),
            }),
        }
    }

    /// Chạy `f` trên luồng chặn được, tối đa `max_bg_workers` tác vụ cùng lúc.
    ///
    /// Cần song song hóa dữ liệu thì dùng `ctx.cpu_pool().install(..)`.
    pub fn spawn_blocking<F>(&self, label: impl Into<Arc<str>>, f: F) -> Result<JobId, SpawnError>
    where
        F: FnOnce(JobContext) -> Result<JobReport, JobError> + Send + 'static,
    {
        let (run, ctx) = self.inner.admit(label.into())?;
        let id = run.id;
        let slots = Arc::clone(&self.inner.slots);
        let handle = self.inner.handle.clone();
        self.inner.handle.spawn(async move {
            let Some(Ok(permit)) = ctx.token.run_until_cancelled(slots.acquire_owned()).await
            else {
                return;
            };
            handle.spawn_blocking(move || {
                let _permit = permit;
                if run.begin() {
                    let result = catch_panic(|| f(ctx));
                    run.finish(result.unwrap_or_else(|reason| Err(JobError::Panicked(reason))));
                }
            });
        });
        Ok(id)
    }

    /// Chạy future trên runtime, không chiếm suất của `spawn_blocking`. Hợp với dịch vụ chạy dài.
    ///
    /// Hủy là hợp tác: future phải tự theo dõi [`JobContext::cancel_token`].
    pub fn spawn_async<F, Fut>(&self, label: impl Into<Arc<str>>, f: F) -> Result<JobId, SpawnError>
    where
        F: FnOnce(JobContext) -> Fut + Send + 'static,
        Fut: Future<Output = Result<JobReport, JobError>> + Send + 'static,
    {
        let (run, ctx) = self.inner.admit(label.into())?;
        let id = run.id;
        self.inner.handle.spawn(async move {
            if !run.begin() {
                return;
            }
            let result = match catch_panic(|| f(ctx)) {
                Ok(future) => catch_panic_async(future).await,
                Err(reason) => Err(reason),
            };
            run.finish(result.unwrap_or_else(|reason| Err(JobError::Panicked(reason))));
        });
        Ok(id)
    }

    /// Yêu cầu hủy. Trả `false` nếu không có tác vụ này hoặc nó đã kết thúc.
    ///
    /// Tác vụ đang chờ thành `Cancelled` ngay. Tác vụ đang chạy nhận tín hiệu qua
    /// [`JobContext::is_cancelled`] và thành `Cancelled` khi nó trả về.
    pub fn cancel(&self, id: JobId) -> bool {
        let token = self.inner.lock().request_cancel(id, &self.inner);
        match token {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    /// Trạng thái hiện tại, `None` nếu không có hoặc đã bị dọn khỏi kho.
    pub fn snapshot(&self, id: JobId) -> Option<JobSnapshot> {
        self.inner.lock().jobs.get(&id).map(|job| job.snapshot(id))
    }

    /// Mọi tác vụ chưa kết thúc và tối đa 64 tác vụ đã kết thúc, theo [`JobId`] tăng dần.
    pub fn snapshots(&self) -> Vec<JobSnapshot> {
        let state = self.inner.lock();
        state
            .jobs
            .iter()
            .map(|(id, job)| job.snapshot(*id))
            .collect()
    }

    /// Nhận thông báo cập nhật. Xem quy tắc dùng ở [tài liệu mô-đun](self).
    pub fn subscribe(&self) -> broadcast::Receiver<JobSnapshot> {
        self.inner.updates.subscribe()
    }

    /// Báo đã hiển thị kết quả cuối ở phiên bản `rev`, để kho ưu tiên dọn tác vụ này trước.
    ///
    /// Trả `false` nếu tác vụ không còn, chưa kết thúc, hoặc `rev` không phải phiên bản cuối.
    pub fn ack_terminal(&self, id: JobId, rev: u64) -> bool {
        let mut state = self.inner.lock();
        match state.jobs.get_mut(&id) {
            Some(job) if job.status.is_terminal() && job.rev == rev => {
                job.acknowledged = true;
                true
            }
            _ => false,
        }
    }

    /// Ngừng nhận tác vụ, hủy tất cả và chờ tối đa `grace`. `true` nếu mọi tác vụ đã kết thúc.
    pub async fn shutdown(&self, grace: Duration) -> bool {
        self.inner.lock().accepting = false;
        self.cancel_from(JobId(0));
        let mut active = self.inner.active.subscribe();
        let idle = async { active.wait_for(|count| *count == 0).await.is_ok() };
        tokio::time::timeout(grace, idle).await.unwrap_or(false)
    }

    /// Mọi tác vụ tạo sau lời gọi này có định danh không nhỏ hơn giá trị trả về.
    pub(crate) fn next_job_id(&self) -> JobId {
        JobId(self.inner.lock().next_id)
    }

    /// Hủy mọi tác vụ chưa kết thúc có định danh từ `first` trở đi.
    pub(crate) fn cancel_from(&self, first: JobId) {
        let tokens: Vec<_> = {
            let mut state = self.inner.lock();
            let ids: Vec<_> = state.jobs.range(first..).map(|(id, _)| *id).collect();
            ids.into_iter()
                .filter_map(|id| state.request_cancel(id, &self.inner))
                .collect()
        };
        for token in tokens {
            token.cancel();
        }
    }
}

impl fmt::Debug for JobManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobManager")
            .field("config", &self.inner.config)
            .field("active", &*self.inner.active.borrow())
            .finish_non_exhaustive()
    }
}

/// Giao diện của tác vụ với [`JobManager`]. Clone rẻ, gửi được sang luồng khác.
#[derive(Clone)]
pub struct JobContext {
    inner: Arc<Inner>,
    id: JobId,
    token: CancellationToken,
}

impl JobContext {
    /// Định danh của tác vụ này.
    pub fn id(&self) -> JobId {
        self.id
    }

    /// Cập nhật tiến độ. Gọi dày bao nhiêu cũng được: sự kiện phát ra đã được giãn, và giá trị
    /// mới nhất luôn được phát khi hết khoảng giãn. Bị bỏ qua sau khi tác vụ kết thúc.
    pub fn progress(&self, progress: JobProgress) {
        self.inner.progress(self.id, progress);
    }

    /// Đã có yêu cầu hủy hay chưa.
    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    /// Token hủy, dùng để `await` hoặc truyền xuống thư viện khác.
    pub fn cancel_token(&self) -> &CancellationToken {
        &self.token
    }

    /// Pool `rayon` riêng cho việc nặng CPU; chỉ dùng qua `install`.
    ///
    /// # Panics
    ///
    /// Panic nếu hệ điều hành không tạo được luồng nào; khi gọi trong tác vụ, tác vụ đó kết thúc
    /// với [`JobError::Panicked`].
    pub fn cpu_pool(&self) -> &rayon::ThreadPool {
        self.inner.cpu_pool()
    }

    /// Lưu báo cáo tạm, dùng khi tác vụ thất bại, panic, hoặc bị hủy mà không trả về `Ok`.
    /// Lần gọi sau thay lần gọi trước.
    pub fn set_partial_report(&self, report: JobReport) {
        let report = report.capped();
        if let Some(job) = self.inner.lock().jobs.get_mut(&self.id)
            && !job.status.is_terminal()
        {
            job.partial_report = Some(report);
        }
    }
}

impl fmt::Debug for JobContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobContext")
            .field("id", &self.id)
            .field("cancelled", &self.is_cancelled())
            .finish_non_exhaustive()
    }
}

struct Inner {
    handle: Handle,
    config: JobManagerConfig,
    slots: Arc<Semaphore>,
    cpu_pool: OnceLock<rayon::ThreadPool>,
    updates: broadcast::Sender<JobSnapshot>,
    /// Số tác vụ chưa kết thúc, để `shutdown` chờ về 0. Chỉ đổi khi đang giữ `state`.
    active: watch::Sender<usize>,
    /// Sự kiện được gửi khi đang giữ khóa này để thứ tự trên kênh trùng thứ tự `rev`.
    state: Mutex<State>,
}

struct State {
    accepting: bool,
    next_id: u64,
    last_rev: u64,
    jobs: BTreeMap<JobId, Job>,
    /// Tác vụ đã kết thúc còn giữ trong `jobs`, cũ nhất ở đầu.
    finished: VecDeque<JobId>,
}

struct Job {
    label: Arc<str>,
    rev: u64,
    status: JobStatus,
    token: CancellationToken,
    /// Đặt dưới khóa nên thứ tự giữa hủy và hoàn tất luôn xác định, khác với `token`.
    cancel_requested: bool,
    partial_report: Option<JobReport>,
    acknowledged: bool,
    /// Đang trong khoảng giãn: đã có một task hẹn giờ lo việc phát tiến độ tiếp theo.
    throttled: bool,
    unsent_progress: bool,
}

impl Job {
    fn snapshot(&self, id: JobId) -> JobSnapshot {
        JobSnapshot {
            id,
            rev: self.rev,
            label: Arc::clone(&self.label),
            status: self.status.clone(),
        }
    }
}

impl State {
    /// Trả token cần hủy (sau khi nhả khóa), `None` nếu tác vụ không tồn tại hoặc đã kết thúc.
    fn request_cancel(&mut self, id: JobId, inner: &Inner) -> Option<CancellationToken> {
        let job = self.jobs.get_mut(&id)?;
        if job.status.is_terminal() {
            return None;
        }
        job.cancel_requested = true;
        let token = job.token.clone();
        if job.status == JobStatus::Queued {
            let partial_report = None;
            self.set_status(id, JobStatus::Cancelled { partial_report }, inner);
        }
        Some(token)
    }

    /// Bên gọi phải bảo đảm trạng thái hiện tại chưa kết thúc.
    fn set_status(&mut self, id: JobId, status: JobStatus, inner: &Inner) {
        let Some(job) = self.jobs.get_mut(&id) else {
            return;
        };
        let terminal = status.is_terminal();
        self.last_rev += 1;
        job.rev = self.last_rev;
        job.status = status;
        // Lỗi duy nhất của `send` là không có ai đăng ký.
        let _ = inner.updates.send(job.snapshot(id));
        if terminal {
            self.finished.push_back(id);
            self.evict_finished();
            inner.active.send_modify(|count| *count -= 1);
        }
    }

    fn evict_finished(&mut self) {
        while self.finished.len() > MAX_FINISHED_JOBS {
            let victim = self
                .finished
                .iter()
                .position(|id| self.jobs.get(id).is_none_or(|job| job.acknowledged))
                .unwrap_or(0);
            if let Some(id) = self.finished.remove(victim) {
                self.jobs.remove(&id);
            }
        }
    }
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn admit(self: &Arc<Self>, label: Arc<str>) -> Result<(JobRun, JobContext), SpawnError> {
        let token = CancellationToken::new();
        let mut state = self.lock();
        if !state.accepting {
            return Err(SpawnError::ShuttingDown);
        }
        if *self.active.borrow() >= self.config.max_active_jobs {
            return Err(SpawnError::QueueFull);
        }
        let id = JobId(state.next_id);
        state.next_id += 1;
        state.jobs.insert(
            id,
            Job {
                label,
                rev: 0,
                status: JobStatus::Queued,
                token: token.clone(),
                cancel_requested: false,
                partial_report: None,
                acknowledged: false,
                throttled: false,
                unsent_progress: false,
            },
        );
        self.active.send_modify(|count| *count += 1);
        state.set_status(id, JobStatus::Queued, self);
        drop(state);

        let run = JobRun {
            inner: Arc::clone(self),
            id,
            finished: false,
        };
        let ctx = JobContext {
            inner: Arc::clone(self),
            id,
            token,
        };
        Ok((run, ctx))
    }

    fn finish(&self, id: JobId, result: Result<JobReport, JobError>) {
        let mut state = self.lock();
        let Some(job) = state.jobs.get_mut(&id) else {
            return;
        };
        if job.status.is_terminal() {
            return;
        }
        let partial_report = job.partial_report.take();
        let cancelled = job.cancel_requested || job.token.is_cancelled();
        let status = match result {
            // Panic là lỗi của mã nên luôn được báo, kể cả khi người dùng đã bấm hủy.
            Err(error @ JobError::Panicked(_)) => JobStatus::Failed {
                error,
                partial_report,
            },
            Ok(report) if cancelled => JobStatus::Cancelled {
                partial_report: Some(report.capped()),
            },
            Err(error) if cancelled => {
                tracing::debug!(job = id.0, %error, "tác vụ trả lỗi sau khi bị hủy");
                JobStatus::Cancelled { partial_report }
            }
            Ok(report) => JobStatus::Succeeded(report.capped()),
            Err(error) => JobStatus::Failed {
                error,
                partial_report,
            },
        };
        state.set_status(id, status, self);
    }

    fn progress(self: &Arc<Self>, id: JobId, progress: JobProgress) {
        let throttle = self.config.progress_throttle;
        {
            let mut guard = self.lock();
            let state = &mut *guard;
            let Some(job) = state.jobs.get_mut(&id) else {
                return;
            };
            let JobStatus::Running(current) = &mut job.status else {
                return;
            };
            *current = progress;
            state.last_rev += 1;
            job.rev = state.last_rev;
            if job.throttled {
                job.unsent_progress = true;
                return;
            }
            job.throttled = !throttle.is_zero();
            let _ = self.updates.send(job.snapshot(id));
        }
        if !throttle.is_zero() {
            let inner = Arc::clone(self);
            self.handle.spawn(async move {
                loop {
                    tokio::time::sleep(throttle).await;
                    if !inner.flush_progress(id) {
                        break;
                    }
                }
            });
        }
    }

    /// Hết một khoảng giãn: phát tiến độ bị giữ lại nếu có. Trả `false` khi không cần hẹn tiếp.
    fn flush_progress(&self, id: JobId) -> bool {
        let mut state = self.lock();
        let Some(job) = state.jobs.get_mut(&id) else {
            return false;
        };
        if job.status.is_terminal() {
            return false;
        }
        job.throttled = job.unsent_progress;
        if job.unsent_progress {
            job.unsent_progress = false;
            let _ = self.updates.send(job.snapshot(id));
        }
        job.throttled
    }

    fn cpu_pool(&self) -> &rayon::ThreadPool {
        self.cpu_pool.get_or_init(|| {
            let build = |threads: usize| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .thread_name(|index| format!("winkit-cpu-{index}"))
                    // Không có handler này, panic trong `rayon::spawn` lạc chỗ sẽ abort tiến trình.
                    .panic_handler(|_| tracing::error!("panic ngoài `install` trong pool CPU"))
                    .build()
            };
            let threads = self.config.cpu_threads.max(1);
            match build(threads).or_else(|_| build(1)) {
                Ok(pool) => pool,
                Err(error) => panic!("không tạo được pool CPU: {error}"),
            }
        })
    }
}

/// Một lượt chạy. Dù closure trả về, panic, hay runtime tắt giữa chừng và drop task, tác vụ vẫn
/// luôn đạt trạng thái kết thúc.
struct JobRun {
    inner: Arc<Inner>,
    id: JobId,
    finished: bool,
}

impl JobRun {
    /// `false` nếu tác vụ đã bị hủy khi còn trong hàng đợi.
    fn begin(&self) -> bool {
        let mut state = self.inner.lock();
        let queued = state
            .jobs
            .get(&self.id)
            .is_some_and(|job| job.status == JobStatus::Queued);
        if queued {
            let progress = JobProgress {
                done: 0,
                total: None,
                detail: None,
            };
            state.set_status(self.id, JobStatus::Running(progress), &self.inner);
        }
        queued
    }

    fn finish(mut self, result: Result<JobReport, JobError>) {
        self.finished = true;
        self.inner.finish(self.id, result);
    }
}

impl Drop for JobRun {
    fn drop(&mut self) {
        if !self.finished {
            let error = if std::thread::panicking() {
                JobError::Panicked("panic khi dọn dẹp tác vụ".to_owned())
            } else {
                JobError::Internal("runtime dừng trước khi tác vụ hoàn tất".to_owned())
            };
            self.inner.finish(self.id, Err(error));
        }
    }
}

/// Bọc từng lần poll; future bị drop trước khi hàm trả về nên tài nguyên của nó đã được giải phóng
/// lúc trạng thái kết thúc được công bố.
async fn catch_panic_async<F: Future>(future: F) -> Result<F::Output, String> {
    let mut future = pin!(future);
    poll_fn(|cx| match catch_panic(|| future.as_mut().poll(cx)) {
        Ok(Poll::Pending) => Poll::Pending,
        Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
        Err(reason) => Poll::Ready(Err(reason)),
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(index: usize) -> JobFailedItem {
        JobFailedItem {
            target: format!("tệp {index}"),
            code: "E".into(),
            detail: String::new(),
        }
    }

    #[test]
    fn push_failure_counts_all_and_keeps_latest_100() {
        let mut report = JobReport::default();
        for index in 0..250 {
            report.push_failure(failure(index));
        }
        assert_eq!(report.failed_count, 250);
        assert_eq!(report.failed_items.len(), 100);
        assert_eq!(report.failed_items[0].target, "tệp 150");
        assert_eq!(report.failed_items[99].target, "tệp 249");
    }

    #[test]
    fn long_failure_text_keeps_both_ends() {
        let mut report = JobReport::default();
        report.push_failure(JobFailedItem {
            target: format!("C:\\{}\\báo cáo.docx", "ổ".repeat(5000)),
            code: "ổ".repeat(1024),
            detail: String::new(),
        });
        let item = &report.failed_items[0];
        assert_eq!(item.target.chars().count(), 1024);
        assert!(item.target.starts_with("C:\\ổ"));
        assert!(item.target.ends_with("\\báo cáo.docx"));
        assert_eq!(item.code, "ổ".repeat(1024), "đúng giới hạn thì giữ nguyên");
    }

    #[test]
    fn capped_fixes_reports_that_bypass_push_failure() {
        let report = JobReport {
            failed_items: (0..130).map(failure).collect(),
            ..JobReport::default()
        }
        .capped();
        assert_eq!(report.failed_count, 130);
        assert_eq!(report.failed_items.len(), 100);
        assert_eq!(report.failed_items[0].target, "tệp 30");
    }

    #[test]
    fn default_config_matches_contract() {
        let config = JobManagerConfig::default();
        assert!((1..=4).contains(&config.max_bg_workers));
        assert_eq!(config.cpu_threads, config.max_bg_workers);
        assert_eq!(config.max_active_jobs, 256);
        assert_eq!(config.progress_throttle, Duration::from_millis(100));
    }
}
