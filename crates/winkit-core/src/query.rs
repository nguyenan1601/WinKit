//! Điều phối tìm kiếm: chạy provider trên luồng riêng, gộp top-K và phát sự kiện.
//!
//! # Mô hình luồng
//!
//! - **Pool tìm kiếm**: mỗi provider có một [`rayon::ThreadPool`] riêng 2–4 luồng, tách biệt với
//!   pool CPU của [`JobManager`](crate::JobManager). [`CommandProvider::query`] luôn chạy trên
//!   worker của pool đó nên được dùng `rayon::join` để chia việc. Mỗi provider chỉ chạy một truy
//!   vấn tại một thời điểm; khi nó xong, chỉ truy vấn mới nhất được chạy tiếp.
//! - **Luồng sự kiện** (`winkit-query-events`) dựng các pool rồi là nơi duy nhất gọi `on_event`,
//!   lần lượt từng sự kiện.
//!
//! Provider không dùng chung pool vì worker đang chờ trong `rayon::join` sẽ nhặt bất kỳ việc nào
//! trong pool: một provider phớt lờ tín hiệu hủy khi đó có thể nằm đè lên và treo provider khác.
//! Với pool riêng, nó chỉ làm chậm chính nó.
//!
//! Không khóa nào được giữ khi gọi provider hay `on_event`, nên callback được phép gọi lại
//! [`QueryCoordinator::submit`].

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use crate::payload::ActionPayload;
use crate::plugin::CommandProvider;
use crate::sync::{catch_panic, lock};
use crate::vietnamese::PreparedQuery;

/// Gộp các lần `push` trong khoảng này thành một sự kiện: khoảng một khung hình ở 60 Hz.
const COALESCE_WINDOW: Duration = Duration::from_millis(16);

/// Định danh truy vấn, tăng dần theo mỗi lần [`QueryCoordinator::submit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct QueryId(pub u64);

/// Truy vấn gửi tới provider.
#[derive(Debug, Clone)]
pub struct Query {
    /// Định danh.
    pub id: QueryId,
    /// Nguyên văn người dùng gõ, kể cả khoảng trắng.
    pub raw: Arc<str>,
    /// Dạng đã chuẩn hóa, `None` khi không có gì để so khớp (rỗng, chỉ khoảng trắng, chỉ dấu rời).
    pub prepared: Option<PreparedQuery>,
    /// Số kết quả tối đa giao diện sẽ hiển thị.
    pub limit: usize,
}

impl Query {
    /// Số kết quả mặc định cho giao diện.
    pub const DEFAULT_LIMIT: usize = 50;
}

/// Một dòng kết quả.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct CommandItem {
    /// Khóa ổn định và duy nhất, dạng `<provider_id>:<mục>`, để giao diện giữ dòng đang chọn khi
    /// danh sách cập nhật.
    pub key: String,
    /// Provider tạo ra mục này.
    pub provider_id: &'static str,
    /// Dòng chính.
    pub title: String,
    /// Dòng phụ.
    pub subtitle: Option<String>,
    /// Khóa biểu tượng do ứng dụng ánh xạ.
    pub icon_key: &'static str,
    /// Điểm theo thang của [`vietnamese`](crate::vietnamese).
    pub score: u32,
    /// Dữ liệu cho hành động.
    pub payload: Option<ActionPayload>,
    /// Hành động chạy khi nhấn Enter.
    pub default_action_id: Option<&'static str>,
}

/// Sự kiện gửi tới giao diện.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub enum QueryEvent {
    /// Ảnh chụp top-K hiện tại, đã sắp xếp; thay toàn bộ danh sách cũ của cùng `id`.
    Results {
        /// Truy vấn sở hữu kết quả.
        id: QueryId,
        /// Kết quả tốt nhất trước.
        items: Vec<CommandItem>,
    },
    /// Sẽ không còn kết quả nào nữa. Nếu chưa có `Results` nào thì truy vấn không có kết quả.
    Completed(QueryId),
}

/// Callback nhận sự kiện, được gọi tuần tự từ một luồng nền.
pub type QueryEventSink = Arc<dyn Fn(QueryEvent) + Send + Sync>;

/// Nơi provider đẩy kết quả. Clone rẻ và gửi được sang luồng khác.
///
/// Truy vấn hoàn tất khi bản clone cuối cùng bị drop, nên đừng giữ `sink` lâu hơn cần thiết.
#[derive(Clone)]
pub struct ResultSink {
    ticket: Arc<QueryTicket>,
    provider_order: usize,
}

impl ResultSink {
    /// Đẩy một kết quả. Trả `false` nếu truy vấn đã cũ, bị hủy hoặc bộ điều phối đã đóng; khi đó
    /// provider nên dừng.
    ///
    /// `true` không có nghĩa là mục nằm trong top-K.
    pub fn push(&self, item: CommandItem) -> bool {
        let shared = &self.ticket.shared;
        let mut state = shared.lock();
        let Some(active) = state.active_mut(self.ticket.id) else {
            return false;
        };
        if active.cancel.is_cancelled() {
            return false;
        }
        let (rejected, changed) = active.insert(self.provider_order, item);
        let first_change = changed && active.dirty_since.is_none();
        if first_change {
            active.dirty_since = Some(Instant::now());
        }
        drop(state);
        drop(rejected);
        if first_change {
            shared.event_ready.notify_one();
        }
        true
    }

    /// Truy vấn mà sink này phục vụ.
    pub fn query_id(&self) -> QueryId {
        self.ticket.id
    }
}

impl fmt::Debug for ResultSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResultSink")
            .field("query_id", &self.ticket.id)
            .field("provider_order", &self.provider_order)
            .finish()
    }
}

/// Dùng chung giữa mọi bản clone của [`ResultSink`] trong một truy vấn; drop nghĩa là hoàn tất.
///
/// Không được drop khi đang giữ khóa `state`, vì `Drop` lấy lại chính khóa đó.
struct QueryTicket {
    shared: Arc<Shared>,
    id: QueryId,
}

impl Drop for QueryTicket {
    fn drop(&mut self) {
        if let Some(active) = self.shared.lock().active_mut(self.id) {
            active.completed = true;
        }
        self.shared.event_ready.notify_one();
    }
}

/// Điều phối truy vấn: truy vấn mới luôn hủy và thay thế truy vấn cũ.
///
/// Drop bộ điều phối sẽ hủy truy vấn hiện tại và không phát thêm sự kiện nào; luồng nền tự kết
/// thúc, không bị chờ. Nếu `on_event` cần gọi lại bộ điều phối, hãy giữ `Weak` để tránh chu trình.
pub struct QueryCoordinator {
    shared: Arc<Shared>,
}

impl QueryCoordinator {
    /// `threads` là số luồng của pool dành cho **mỗi** provider, được ép vào khoảng 2–4. Thứ tự
    /// `providers` quyết định xếp hạng khi bằng điểm.
    pub fn new(
        providers: Vec<Arc<dyn CommandProvider>>,
        threads: usize,
        on_event: QueryEventSink,
    ) -> Self {
        let lanes = providers.iter().map(|_| Lane::default()).collect();
        let shared = Arc::new(Shared {
            threads: threads.clamp(2, 4),
            on_event,
            state: Mutex::new(State {
                closed: false,
                last_id: 0,
                active: None,
                lanes,
                dispatcher_started: false,
            }),
            providers,
            event_ready: Condvar::new(),
        });
        shared.ensure_dispatcher(&mut shared.lock());
        Self { shared }
    }

    /// Bắt đầu truy vấn mới và trả về ngay. Provider được gọi cả khi `raw` rỗng.
    ///
    /// Truy vấn trước bị hủy: sau khi `submit` trả về, không sự kiện nào của nó được phát thêm,
    /// trừ sự kiện mà luồng nền **đã bắt đầu** giao trước đó. Vì vậy giao diện vẫn phải so `id`
    /// của sự kiện với `id` mới nhất.
    pub fn submit(&self, raw: &str, limit: usize) -> QueryId {
        let raw: Arc<str> = raw.into();
        let prepared = PreparedQuery::new(&raw);
        let shared = &self.shared;

        let mut state = shared.lock();
        state.last_id += 1;
        let id = QueryId(state.last_id);
        let cancel = CancellationToken::new();
        let ticket = Arc::new(QueryTicket {
            shared: Arc::clone(shared),
            id,
        });
        let query = Arc::new(Query {
            id,
            raw,
            prepared,
            limit,
        });
        let mut replaced_tasks = Vec::new();
        for order in 0..state.lanes.len() {
            if matches!(state.lanes[order].pool, LanePool::Unavailable) {
                continue;
            }
            let task = Task {
                query: Arc::clone(&query),
                // Token con: provider lỡ tay gọi `cancel()` không ảnh hưởng provider khác.
                cancel: cancel.child_token(),
                sink: ResultSink {
                    ticket: Arc::clone(&ticket),
                    provider_order: order,
                },
            };
            replaced_tasks.extend(state.lanes[order].pending.replace(task));
            shared.start_lane(&mut state, order);
        }
        let replaced = state.active.replace(ActiveQuery::new(id, limit, cancel));
        shared.ensure_dispatcher(&mut state);
        drop(state);

        if let Some(replaced) = replaced {
            replaced.cancel.cancel();
        }
        drop(replaced_tasks);
        // Không có provider nào thì đây là bản cuối cùng, và truy vấn hoàn tất tại đây.
        drop(ticket);
        id
    }

    /// Hủy truy vấn hiện tại mà không bắt đầu truy vấn mới, ví dụ khi ẩn cửa sổ.
    ///
    /// Không còn `Results` nào được phát, nhưng `Completed` vẫn đến khi các provider dừng hẳn.
    pub fn cancel_active(&self) {
        let mut state = self.shared.lock();
        let pending = state.take_pending();
        let cancel = state.active.as_mut().map(|active| {
            active.dirty_since = None;
            active.top.clear();
            active.cancel.clone()
        });
        // Hủy khi còn giữ khóa để `push` đang chờ khóa chắc chắn nhìn thấy.
        if let Some(cancel) = cancel {
            cancel.cancel();
        }
        drop(state);
        drop(pending);
    }
}

impl Drop for QueryCoordinator {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.closed = true;
        // Bỏ cả làn: `Task` chưa chạy và pool đều được drop sau khi nhả khóa.
        let lanes = std::mem::take(&mut state.lanes);
        let active = state.active.take();
        drop(state);
        if let Some(active) = active {
            active.cancel.cancel();
        }
        drop(lanes);
        self.shared.event_ready.notify_all();
    }
}

impl fmt::Debug for QueryCoordinator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let providers: Vec<_> = self.shared.providers.iter().map(|p| p.id()).collect();
        f.debug_struct("QueryCoordinator")
            .field("providers", &providers)
            .field("threads", &self.shared.threads)
            .finish_non_exhaustive()
    }
}

struct Shared {
    providers: Vec<Arc<dyn CommandProvider>>,
    threads: usize,
    on_event: QueryEventSink,
    state: Mutex<State>,
    /// `active` vừa có thay đổi cần phát, hoặc đang đóng.
    event_ready: Condvar,
}

struct State {
    closed: bool,
    last_id: u64,
    active: Option<ActiveQuery>,
    /// Theo thứ tự provider; rỗng sau khi đóng.
    lanes: Vec<Lane>,
    dispatcher_started: bool,
}

/// Đường chạy riêng của một provider.
#[derive(Default)]
struct Lane {
    pool: LanePool,
    /// Chỉ giữ việc của truy vấn mới nhất.
    pending: Option<Task>,
    /// Đã có một `drive` trong pool; pool không bao giờ chứa hai.
    running: bool,
}

#[derive(Default)]
enum LanePool {
    /// Luồng sự kiện chưa dựng xong.
    #[default]
    Building,
    Ready(rayon::ThreadPool),
    /// Hệ điều hành không cho tạo luồng: provider này bị bỏ qua để truy vấn vẫn hoàn tất.
    Unavailable,
}

struct Task {
    query: Arc<Query>,
    cancel: CancellationToken,
    sink: ResultSink,
}

struct ActiveQuery {
    id: QueryId,
    limit: usize,
    cancel: CancellationToken,
    /// Phần tử tệ nhất ở đỉnh để loại nhanh.
    top: BinaryHeap<Ranked>,
    dirty_since: Option<Instant>,
    completed: bool,
}

impl ActiveQuery {
    fn new(id: QueryId, limit: usize, cancel: CancellationToken) -> Self {
        Self {
            id,
            limit,
            cancel,
            top: BinaryHeap::new(),
            dirty_since: None,
            completed: false,
        }
    }

    /// Trả mục bị loại (để drop ngoài khóa) và top-K có thay đổi hay không.
    fn insert(&mut self, provider_order: usize, item: CommandItem) -> (Option<Ranked>, bool) {
        let candidate = Ranked {
            provider_order,
            item,
        };
        if self.top.len() < self.limit {
            self.top.push(candidate);
            return (None, true);
        }
        match self.top.peek_mut() {
            Some(mut worst) if candidate < *worst => {
                (Some(std::mem::replace(&mut *worst, candidate)), true)
            }
            _ => (Some(candidate), false),
        }
    }

    fn sorted_items(&self) -> Vec<CommandItem> {
        let mut ranked: Vec<&Ranked> = self.top.iter().collect();
        ranked.sort_unstable();
        ranked.into_iter().map(|r| r.item.clone()).collect()
    }
}

/// Thứ tự xếp hạng: nhỏ hơn là đứng trước.
struct Ranked {
    provider_order: usize,
    item: CommandItem,
}

impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> Ordering {
        (other.item.score.cmp(&self.item.score))
            .then(self.provider_order.cmp(&other.provider_order))
            .then_with(|| self.item.key.cmp(&other.item.key))
    }
}

impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Ranked {}

impl State {
    fn active_mut(&mut self, id: QueryId) -> Option<&mut ActiveQuery> {
        self.active.as_mut().filter(|active| active.id == id)
    }

    fn take_pending(&mut self) -> Vec<Task> {
        self.lanes
            .iter_mut()
            .filter_map(|lane| lane.pending.take())
            .collect()
    }

    /// Sự kiện kế tiếp đã đến hạn, hoặc thời gian còn phải chờ (`None` là chờ vô hạn).
    fn next_event(&mut self) -> Result<QueryEvent, Option<Duration>> {
        let active = self.active.as_mut().ok_or(None)?;
        let id = active.id;
        if let Some(since) = active.dirty_since {
            let waited = since.elapsed();
            if !active.completed && waited < COALESCE_WINDOW {
                return Err(Some(COALESCE_WINDOW - waited));
            }
            active.dirty_since = None;
            return Ok(QueryEvent::Results {
                id,
                items: active.sorted_items(),
            });
        }
        if active.completed {
            self.active = None;
            return Ok(QueryEvent::Completed(id));
        }
        Err(None)
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Nếu hệ điều hành từ chối tạo luồng, lần `submit` sau sẽ thử lại.
    fn ensure_dispatcher(self: &Arc<Self>, state: &mut State) {
        if !state.dispatcher_started {
            let shared = Arc::clone(self);
            let spawned = thread::Builder::new()
                .name("winkit-query-events".to_owned())
                .spawn(move || shared.dispatch());
            match spawned {
                Ok(_) => state.dispatcher_started = true,
                Err(error) => tracing::error!(%error, "không tạo được luồng sự kiện tìm kiếm"),
            }
        }
    }

    /// Cho provider `order` nhận việc đang chờ, nếu nó rảnh và pool đã sẵn sàng.
    ///
    /// Gọi được khi đang giữ khóa: `spawn` chỉ xếp việc, không chạy ngay trên luồng gọi.
    fn start_lane(self: &Arc<Self>, state: &mut State, order: usize) {
        let lane = &mut state.lanes[order];
        if let LanePool::Ready(pool) = &lane.pool
            && lane.pending.is_some()
            && !lane.running
        {
            lane.running = true;
            let shared = Arc::clone(self);
            pool.spawn(move || shared.drive(order));
        }
    }

    /// Chạy các truy vấn đang chờ của một provider cho tới khi hết.
    fn drive(&self, order: usize) {
        let provider = &self.providers[order];
        loop {
            let task = {
                let mut state = self.lock();
                // Không còn làn nào nghĩa là bộ điều phối đã đóng.
                let Some(lane) = state.lanes.get_mut(order) else {
                    return;
                };
                let Some(task) = lane.pending.take() else {
                    lane.running = false;
                    return;
                };
                task
            };
            let result = catch_panic(|| provider.query(&task.query, &task.sink, &task.cancel));
            if let Err(reason) = result {
                tracing::error!(provider_order = order, reason, "provider tìm kiếm panic");
            }
        }
    }

    fn build_pools(self: &Arc<Self>) {
        for order in 0..self.providers.len() {
            let build = |threads: usize| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .thread_name(move |index| format!("winkit-search-{order}-{index}"))
                    .panic_handler(|_| tracing::error!("panic ngoài `join` trong pool tìm kiếm"))
                    .build()
            };
            let built = build(self.threads).or_else(|_| build(1));

            let mut state = self.lock();
            let Some(lane) = state.lanes.get_mut(order) else {
                return;
            };
            match built {
                Ok(pool) => {
                    lane.pool = LanePool::Ready(pool);
                    self.start_lane(&mut state, order);
                }
                Err(error) => {
                    tracing::error!(provider_order = order, %error, "không tạo được pool tìm kiếm");
                    lane.pool = LanePool::Unavailable;
                    let skipped = lane.pending.take();
                    drop(state);
                    drop(skipped);
                }
            }
        }
    }

    fn dispatch(self: &Arc<Self>) {
        self.build_pools();
        let mut state = self.lock();
        while !state.closed {
            // Mỗi vòng chỉ lấy một sự kiện: callback có thể gửi truy vấn mới, khi đó sự kiện còn
            // lại của truy vấn cũ phải bị bỏ.
            match state.next_event() {
                Ok(event) => {
                    drop(state);
                    if let Err(reason) = catch_panic(|| (self.on_event)(event)) {
                        tracing::error!(reason, "callback sự kiện tìm kiếm panic");
                    }
                    state = self.lock();
                }
                Err(Some(delay)) => {
                    state = self
                        .event_ready
                        .wait_timeout(state, delay)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
                Err(None) => {
                    state = self
                        .event_ready
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }
}
