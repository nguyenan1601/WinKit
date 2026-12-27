//! Theo dõi và ghi văn bản clipboard mà không đụng tới nội dung nhạy cảm.
//!
//! Không có đoạn mã nào ở đây được ghi log nội dung clipboard.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::{
    ERROR_INVALID_DATA, ERROR_NOT_ENOUGH_MEMORY, GlobalFree, HANDLE, HGLOBAL, HWND,
};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::core::{PCWSTR, w};

use crate::util::lock;
use crate::{MessageLoop, WinBridgeError};

const MAX_TEXT_BYTES: usize = 262_144;
/// Mỗi code unit cho ít nhất một byte UTF-8, nên văn bản hợp lệ có NUL trong phạm vi này.
const MAX_SCAN_UNITS: usize = MAX_TEXT_BYTES + 1;
const OPEN_ATTEMPTS: u64 = 10;
const EVENT_QUEUE: usize = 64;
const STOP_GRACE: Duration = Duration::from_millis(500);

/// Sự kiện clipboard.
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq)]
pub enum ClipboardEvent {
    TextCopied { text: String, sequence: u32 },
}

impl fmt::Debug for ClipboardEvent {
    /// Chỉ in độ dài: `{:?}` trong log của ứng dụng không được làm lộ nội dung.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::TextCopied { text, sequence } = self;
        f.debug_struct("TextCopied")
            .field("text_bytes", &text.len())
            .field("sequence", sequence)
            .finish()
    }
}

// ---------------------------------------------------------------------------------------------
// Quy tắc thuần, không chạm tới hệ điều hành

/// Trạng thái của format `CanIncludeInClipboardHistory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryFlag {
    Absent,
    Value(u32),
    Unreadable,
}

#[derive(Debug, Clone, Copy)]
struct ClipboardMarks {
    own_origin: bool,
    exclude_from_monitors: bool,
    viewer_ignore: bool,
    history: HistoryFlag,
}

impl ClipboardMarks {
    /// Chỉ thu thập khi không có dấu hiệu nào cấm; không đọc được dấu hiệu thì coi như cấm.
    fn allows_capture(self) -> bool {
        !self.own_origin
            && !self.exclude_from_monitors
            && !self.viewer_ignore
            && matches!(self.history, HistoryFlag::Absent | HistoryFlag::Value(1))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum TextReject {
    MissingNul,
    InvalidUtf16,
    Blank,
    TooLong,
}

fn decode_text(units: &[u16]) -> Result<String, TextReject> {
    let window = &units[..units.len().min(MAX_SCAN_UNITS)];
    let Some(end) = window.iter().position(|&unit| unit == 0) else {
        return Err(if units.len() >= MAX_SCAN_UNITS {
            TextReject::TooLong
        } else {
            TextReject::MissingNul
        });
    };
    let text = String::from_utf16(&window[..end]).map_err(|_| TextReject::InvalidUtf16)?;
    if text.len() > MAX_TEXT_BYTES {
        Err(TextReject::TooLong)
    } else if text.trim().is_empty() {
        Err(TextReject::Blank)
    } else {
        Ok(text)
    }
}

// ---------------------------------------------------------------------------------------------
// Tài nguyên Win32

/// Các format đăng ký theo tên; ID có hiệu lực tới hết phiên Windows.
#[derive(Debug, Clone, Copy)]
struct Formats {
    own_origin: u32,
    exclude_from_monitors: u32,
    viewer_ignore: u32,
    can_include_in_history: u32,
}

impl Formats {
    fn register() -> Result<Self, WinBridgeError> {
        Ok(Self {
            own_origin: register_format(w!("WinKit.ClipboardOrigin"))?,
            exclude_from_monitors: register_format(w!(
                "ExcludeClipboardContentFromMonitorProcessing"
            ))?,
            viewer_ignore: register_format(w!("Clipboard Viewer Ignore"))?,
            can_include_in_history: register_format(w!("CanIncludeInClipboardHistory"))?,
        })
    }
}

fn register_format(name: PCWSTR) -> Result<u32, WinBridgeError> {
    // SAFETY: `name` là chuỗi tĩnh kết thúc bằng NUL.
    match unsafe { RegisterClipboardFormatW(name) } {
        0 => Err(WinBridgeError::last_os("đăng ký định dạng clipboard")),
        id => Ok(id),
    }
}

/// Phiên `OpenClipboard` đang mở trên luồng hiện tại.
struct ClipboardLockGuard(());

impl ClipboardLockGuard {
    /// Thử mở nhiều lần vì ứng dụng khác thường giữ clipboard trong chốc lát.
    /// `Ok(None)` khi `keep_going` trả `false`.
    fn open(
        owner: Option<HWND>,
        keep_going: impl Fn() -> bool,
    ) -> Result<Option<Self>, WinBridgeError> {
        let mut attempt = 0;
        loop {
            if !keep_going() {
                return Ok(None);
            }
            // SAFETY: `owner` là None hoặc cửa sổ message-only của tiến trình này.
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => return Ok(Some(Self(()))),
                Err(error) => {
                    attempt += 1;
                    if attempt == OPEN_ATTEMPTS {
                        return Err(WinBridgeError::from_windows(&error, "mở clipboard"));
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(5 + attempt));
        }
    }

    fn has(&self, format: u32) -> bool {
        // SAFETY: chỉ truy vấn, không truyền con trỏ.
        unsafe { IsClipboardFormatAvailable(format) }.is_ok()
    }

    /// Chép tối đa `max` phần tử đầu của một format. Bộ nhớ trả về là của mình; `HGLOBAL` gốc thuộc
    /// về clipboard nên không bao giờ được giải phóng.
    fn copy<T: Copy>(&self, format: u32, max: usize) -> Option<Vec<T>> {
        // SAFETY: clipboard đang mở trên luồng này (bất biến của guard).
        let handle = unsafe { GetClipboardData(format) }.ok()?;
        let memory = HGLOBAL(handle.0);
        // SAFETY: handle còn hiệu lực cho tới khi đóng clipboard.
        let count = (unsafe { GlobalSize(memory) } / size_of::<T>()).min(max);
        let locked = GlobalLockGuard::new(memory)?;
        // SAFETY: vùng nhớ khóa dài ít nhất `count * size_of::<T>()` byte theo GlobalSize; GlobalLock
        // trả địa chỉ căn 8 byte trở lên; `T` ở đây chỉ là u8/u16 nên mọi mẫu bit đều hợp lệ.
        Some(unsafe { std::slice::from_raw_parts(locked.ptr.cast::<T>(), count) }.to_vec())
    }

    fn marks(&self, formats: Formats) -> ClipboardMarks {
        let history = if self.has(formats.can_include_in_history) {
            self.copy::<u8>(formats.can_include_in_history, 4)
                .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
                .map_or(HistoryFlag::Unreadable, |bytes| {
                    HistoryFlag::Value(u32::from_le_bytes(bytes))
                })
        } else {
            HistoryFlag::Absent
        };
        ClipboardMarks {
            own_origin: self.has(formats.own_origin),
            exclude_from_monitors: self.has(formats.exclude_from_monitors),
            viewer_ignore: self.has(formats.viewer_ignore),
            history,
        }
    }
}

impl Drop for ClipboardLockGuard {
    fn drop(&mut self) {
        // SAFETY: guard chỉ tồn tại khi chính luồng này đang mở clipboard.
        if let Err(error) = unsafe { CloseClipboard() } {
            tracing::warn!(%error, "không đóng được clipboard");
        }
    }
}

struct GlobalLockGuard {
    memory: HGLOBAL,
    ptr: *mut core::ffi::c_void,
}

impl GlobalLockGuard {
    fn new(memory: HGLOBAL) -> Option<Self> {
        // SAFETY: `memory` là HGLOBAL hợp lệ; con trỏ chỉ dùng khi guard còn sống.
        let ptr = unsafe { GlobalLock(memory) };
        (!ptr.is_null()).then_some(Self { memory, ptr })
    }
}

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        // SAFETY: cân bằng đúng một GlobalLock thành công. Giá trị trả về "lỗi" với mã 0 chỉ có
        // nghĩa là bộ đếm khóa đã về không.
        let _ = unsafe { GlobalUnlock(self.memory) };
    }
}

/// Khối nhớ tự cấp phát; clipboard chỉ nhận quyền sở hữu khi `SetClipboardData` thành công.
struct OwnedGlobal(HGLOBAL);

impl OwnedGlobal {
    fn from_bytes(bytes: &[u8]) -> Result<Self, WinBridgeError> {
        // SAFETY: cấp phát mới, kích thước lấy từ slice.
        let memory = Self(
            unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
                .map_err(|e| WinBridgeError::from_windows(&e, "cấp phát bộ nhớ clipboard"))?,
        );
        let locked = GlobalLockGuard::new(memory.0).ok_or_else(|| {
            WinBridgeError::from_code(ERROR_NOT_ENOUGH_MEMORY, "khóa bộ nhớ clipboard")
        })?;
        // SAFETY: vùng đích vừa cấp phát dài đúng `bytes.len()` và không chồng lấn với nguồn.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), locked.ptr.cast::<u8>(), bytes.len());
        }
        drop(locked);
        Ok(memory)
    }

    fn give_to_clipboard(
        self,
        _open: &ClipboardLockGuard,
        format: u32,
    ) -> Result<(), WinBridgeError> {
        // SAFETY: clipboard đang mở và đã EmptyClipboard; khối nhớ GMEM_MOVEABLE do mình sở hữu.
        unsafe { SetClipboardData(format, Some(HANDLE(self.0.0))) }
            .map_err(|e| WinBridgeError::from_windows(&e, "ghi clipboard"))?;
        // Từ đây Windows sở hữu khối nhớ, không được giải phóng nữa.
        std::mem::forget(self);
        Ok(())
    }
}

impl Drop for OwnedGlobal {
    fn drop(&mut self) {
        // SAFETY: khối nhớ vẫn thuộc về mình (chưa trao cho clipboard).
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

fn sequence_number() -> u32 {
    // SAFETY: hàm không có tiền điều kiện.
    unsafe { GetClipboardSequenceNumber() }
}

// ---------------------------------------------------------------------------------------------
// Tín hiệu giữa luồng message và worker

struct SignalState {
    paused: bool,
    stopping: bool,
    /// Thế hệ của tín hiệu mới nhất chưa xử lý.
    pending: Option<u64>,
}

struct Signal {
    state: Mutex<SignalState>,
    wake: Condvar,
    /// Tăng mỗi lần tạm dừng hoặc thoát để việc đang làm dở tự hủy.
    generation: AtomicU64,
}

impl Signal {
    fn new() -> Self {
        Self {
            state: Mutex::new(SignalState {
                paused: true,
                stopping: false,
                pending: None,
            }),
            wake: Condvar::new(),
            generation: AtomicU64::new(0),
        }
    }

    fn set_paused(&self, paused: bool) {
        let mut state = lock(&self.state);
        if paused && !state.paused {
            self.generation.fetch_add(1, Ordering::SeqCst);
            state.pending = None;
        }
        state.paused = paused;
    }

    fn stop(&self) {
        let mut state = lock(&self.state);
        state.stopping = true;
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.wake.notify_all();
    }

    /// Gọi trên luồng message: chỉ đánh dấu, không chạm vào clipboard.
    fn notify(&self) {
        let mut state = lock(&self.state);
        if !state.paused {
            state.pending = Some(self.generation.load(Ordering::SeqCst));
            self.wake.notify_one();
        }
    }

    /// Chờ tín hiệu kế tiếp; `None` khi cần dừng.
    fn wait(&self) -> Option<u64> {
        let mut state = lock(&self.state);
        loop {
            if state.stopping {
                return None;
            }
            if let Some(generation) = state.pending.take() {
                return Some(generation);
            }
            state = self
                .wake
                .wait(state)
                .unwrap_or_else(|poison| poison.into_inner());
        }
    }

    fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }
}

/// Danh sách monitor nhận tín hiệu; chỉ dùng trên luồng sở hữu `hwnd`.
pub(crate) struct ClipboardListeners {
    hwnd: HWND,
    signals: Vec<Arc<Signal>>,
}

impl ClipboardListeners {
    pub(crate) fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            signals: Vec::new(),
        }
    }

    fn add(&mut self, signal: Arc<Signal>) -> Result<(), WinBridgeError> {
        if self.signals.is_empty() {
            // SAFETY: cửa sổ do luồng hiện tại sở hữu và còn sống.
            unsafe { AddClipboardFormatListener(self.hwnd) }
                .map_err(|e| WinBridgeError::from_windows(&e, "theo dõi clipboard"))?;
        }
        self.signals.push(signal);
        Ok(())
    }

    fn remove(&mut self, signal: &Arc<Signal>) {
        let before = self.signals.len();
        self.signals.retain(|other| !Arc::ptr_eq(other, signal));
        if before > 0 && self.signals.is_empty() {
            self.unlisten();
        }
    }

    pub(crate) fn clear(&mut self) {
        if !self.signals.is_empty() {
            self.signals.clear();
            self.unlisten();
        }
    }

    pub(crate) fn notify(&self) {
        for signal in &self.signals {
            signal.notify();
        }
    }

    fn unlisten(&self) {
        // SAFETY: cửa sổ do luồng hiện tại sở hữu và đã đăng ký theo dõi trước đó.
        if let Err(error) = unsafe { RemoveClipboardFormatListener(self.hwnd) } {
            tracing::warn!(%error, "không ngừng theo dõi được clipboard");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// API công khai

type EventSender = Arc<Mutex<Option<SyncSender<ClipboardEvent>>>>;

/// Theo dõi văn bản được sao chép. Khởi tạo ở trạng thái **tạm dừng** cho tới khi người dùng bật.
pub struct ClipboardMonitor {
    msg: Arc<MessageLoop>,
    signal: Arc<Signal>,
    worker: Option<JoinHandle<()>>,
    /// Đầu gửi sự kiện dùng chung với worker; lấy ra là kênh đóng ngay cả khi worker đang kẹt.
    events: EventSender,
    /// Bọc trong Mutex để monitor là `Sync`.
    finished: Mutex<Receiver<()>>,
}

impl fmt::Debug for ClipboardMonitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClipboardMonitor").finish_non_exhaustive()
    }
}

impl ClipboardMonitor {
    pub fn new(msg: &Arc<MessageLoop>) -> Result<(Self, Receiver<ClipboardEvent>), WinBridgeError> {
        let formats = Formats::register()?;
        let signal = Arc::new(Signal::new());
        let (sender, receiver) = mpsc::sync_channel(EVENT_QUEUE);
        let events: EventSender = Arc::new(Mutex::new(Some(sender)));
        let worker_events = Arc::clone(&events);
        let (finished_tx, finished) = mpsc::channel();
        let worker_signal = Arc::clone(&signal);
        let worker = std::thread::Builder::new()
            .name("winkit-win-clip".into())
            .spawn(move || {
                // Kênh này đóng lại khi worker kết thúc, kể cả do panic.
                let _finished: mpsc::Sender<()> = finished_tx;
                worker_main(&worker_signal, formats, &worker_events);
            })
            .map_err(|e| WinBridgeError::Os {
                code: e.raw_os_error().unwrap_or_default() as u32,
                context: "tạo luồng winkit-win-clip".into(),
            })?;
        // Tạo monitor trước khi đăng ký để Drop dọn worker nếu bước dưới lỗi.
        let monitor = Self {
            msg: Arc::clone(msg),
            signal: Arc::clone(&signal),
            worker: Some(worker),
            events,
            finished: Mutex::new(finished),
        };
        msg.run(move |state| state.clipboard.add(signal))?;
        Ok((monitor, receiver))
    }

    /// Tạm dừng cũng hủy luôn lần đọc đang chờ. Nội dung sao chép lúc tạm dừng không được đọc bù.
    pub fn set_paused(&self, paused: bool) {
        self.signal.set_paused(paused);
    }
}

impl Drop for ClipboardMonitor {
    fn drop(&mut self) {
        self.signal.stop();
        lock(&self.events).take();
        let signal = Arc::clone(&self.signal);
        // Luồng message đã dừng thì việc gỡ đăng ký cũng đã xong.
        let _ = self.msg.run(move |state| {
            state.clipboard.remove(&signal);
            Ok(())
        });
        let Some(worker) = self.worker.take() else {
            return;
        };
        // GetClipboardData có thể kẹt vì ứng dụng nguồn bị treo; không để nó kéo treo việc thoát.
        let finished = lock(&self.finished).recv_timeout(STOP_GRACE);
        match finished {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                tracing::warn!("winkit-win-clip đang kẹt ở ứng dụng khác, để nó tự kết thúc");
            }
            _ => {
                if worker.join().is_err() {
                    tracing::error!("luồng winkit-win-clip đã kết thúc do panic");
                }
            }
        }
    }
}

fn worker_main(signal: &Signal, formats: Formats, events: &EventSender) {
    let mut last_sequence = 0;
    while let Some(generation) = signal.wait() {
        let sequence = sequence_number();
        // 0 nghĩa là không có quyền đọc số thứ tự nên không thể dùng để khử trùng.
        if sequence != 0 && sequence == last_sequence {
            continue;
        }
        match read_text(formats, || signal.is_current(generation)) {
            Ok(Some((text, sequence))) => {
                last_sequence = sequence;
                // Việc đọc có thể kéo dài; người dùng có thể đã tạm dừng trong lúc đó.
                let sender = lock(events);
                if signal.is_current(generation)
                    && let Some(sender) = sender.as_ref()
                    && let Err(TrySendError::Full(_)) =
                        sender.try_send(ClipboardEvent::TextCopied { text, sequence })
                {
                    tracing::warn!("bỏ qua một mục clipboard vì hàng đợi sự kiện đã đầy");
                }
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "bỏ qua một lần đổi clipboard"),
        }
    }
}

/// Đọc văn bản trong đúng một phiên mở clipboard, để dấu hiệu loại trừ luôn khớp với nội dung.
fn read_text(
    formats: Formats,
    keep_going: impl Fn() -> bool,
) -> Result<Option<(String, u32)>, WinBridgeError> {
    let Some(clipboard) = ClipboardLockGuard::open(None, keep_going)? else {
        return Ok(None);
    };
    let sequence = sequence_number();
    if !clipboard.marks(formats).allows_capture() {
        return Ok(None);
    }
    let format = u32::from(CF_UNICODETEXT.0);
    if !clipboard.has(format) {
        return Ok(None);
    }
    let units = clipboard.copy::<u16>(format, MAX_SCAN_UNITS);
    // Đóng clipboard trước khi giải mã để ứng dụng khác không phải chờ.
    drop(clipboard);
    let Some(units) = units else {
        return Ok(None);
    };
    match decode_text(&units) {
        Ok(text) => Ok(Some((text, sequence))),
        Err(reason) => {
            tracing::debug!(?reason, "nội dung clipboard không phù hợp để lưu");
            Ok(None)
        }
    }
}

/// Ghi văn bản vào clipboard, kèm dấu `WinKit.ClipboardOrigin` để monitor không thu lại chính nó.
///
/// Có thể chờ tới khoảng 100 ms nếu ứng dụng khác đang giữ clipboard.
pub fn write_clipboard_text(msg: &MessageLoop, text: &str) -> Result<(), WinBridgeError> {
    if text.contains('\0') {
        // Ứng dụng nhận sẽ thấy văn bản bị cắt cụt tại NUL.
        return Err(WinBridgeError::from_code(
            ERROR_INVALID_DATA,
            "văn bản chứa ký tự NUL",
        ));
    }
    let owner = msg.owner_window()?;
    let origin = register_format(w!("WinKit.ClipboardOrigin"))?;
    // Chuẩn bị xong bộ nhớ rồi mới mở và xóa clipboard, để lỗi cấp phát không làm mất nội dung cũ.
    let bytes: Vec<u8> = text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    let text_memory = OwnedGlobal::from_bytes(&bytes)?;
    let origin_memory = OwnedGlobal::from_bytes(&1u32.to_le_bytes())?;

    let Some(clipboard) = ClipboardLockGuard::open(Some(owner), || true)? else {
        return Err(WinBridgeError::LoopDisconnected);
    };
    // SAFETY: clipboard đang mở trên luồng này; chủ mới là cửa sổ của winkit-win-msg.
    unsafe { EmptyClipboard() }.map_err(|e| WinBridgeError::from_windows(&e, "xóa clipboard"))?;
    origin_memory.give_to_clipboard(&clipboard, origin)?;
    text_memory.give_to_clipboard(&clipboard, u32::from(CF_UNICODETEXT.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nul_terminated(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    const CLEAN: ClipboardMarks = ClipboardMarks {
        own_origin: false,
        exclude_from_monitors: false,
        viewer_ignore: false,
        history: HistoryFlag::Absent,
    };

    #[test]
    fn exclusion_marks_block_capture() {
        assert!(CLEAN.allows_capture());
        let blocked = [
            ClipboardMarks {
                own_origin: true,
                ..CLEAN
            },
            ClipboardMarks {
                exclude_from_monitors: true,
                ..CLEAN
            },
            ClipboardMarks {
                viewer_ignore: true,
                ..CLEAN
            },
        ];
        for marks in blocked {
            assert!(!marks.allows_capture(), "{marks:?}");
            // Cho phép lưu lịch sử không được lấn át dấu hiệu cấm khác.
            let marks = ClipboardMarks {
                history: HistoryFlag::Value(1),
                ..marks
            };
            assert!(!marks.allows_capture(), "{marks:?}");
        }
    }

    #[test]
    fn history_flag_fails_closed() {
        let allows = |history| ClipboardMarks { history, ..CLEAN }.allows_capture();
        assert!(allows(HistoryFlag::Value(1)));
        assert!(!allows(HistoryFlag::Value(0)));
        assert!(!allows(HistoryFlag::Value(2)));
        assert!(!allows(HistoryFlag::Unreadable));
    }

    #[test]
    fn decode_stops_at_first_nul_and_keeps_vietnamese() {
        let mut units = nul_terminated("Tiếng Việt 🇻🇳");
        units.extend("rác".encode_utf16());
        assert_eq!(decode_text(&units).unwrap(), "Tiếng Việt 🇻🇳");
    }

    #[test]
    fn decode_rejects_bad_input() {
        assert_eq!(decode_text(&[]), Err(TextReject::MissingNul));
        assert_eq!(decode_text(&[65, 66]), Err(TextReject::MissingNul));
        assert_eq!(decode_text(&[0xD800, 0]), Err(TextReject::InvalidUtf16));
        assert_eq!(decode_text(&[0]), Err(TextReject::Blank));
        let blank = nul_terminated(" \t\r\n\u{a0}");
        assert_eq!(decode_text(&blank), Err(TextReject::Blank));
    }

    #[test]
    fn decode_enforces_utf8_byte_limit() {
        let ascii = |n| nul_terminated(&"a".repeat(n));
        assert_eq!(decode_text(&ascii(262_144)).unwrap().len(), 262_144);
        assert_eq!(decode_text(&ascii(262_145)), Err(TextReject::TooLong));
        // "ế" chiếm một code unit nhưng ba byte UTF-8.
        let accented = |n| nul_terminated(&"ế".repeat(n));
        assert_eq!(decode_text(&accented(87_381)).unwrap().len(), 262_143);
        assert_eq!(decode_text(&accented(87_382)), Err(TextReject::TooLong));
    }

    #[test]
    fn signals_start_paused_and_pausing_cancels_pending_work() {
        let signal = Signal::new();
        signal.notify();
        assert_eq!(lock(&signal.state).pending, None);

        signal.set_paused(false);
        signal.notify();
        signal.notify();
        let generation = signal.wait().unwrap();
        assert!(signal.is_current(generation));
        assert_eq!(lock(&signal.state).pending, None);

        signal.notify();
        signal.set_paused(true);
        signal.set_paused(false);
        // Vừa bật lại: việc cũ bị hủy, không còn tín hiệu nào sót từ trước khi tạm dừng.
        assert!(!signal.is_current(generation));
        assert_eq!(lock(&signal.state).pending, None);

        signal.stop();
        assert_eq!(signal.wait(), None);
    }

    #[test]
    fn debug_output_never_contains_text() {
        let event = ClipboardEvent::TextCopied {
            text: "bí mật".into(),
            sequence: 3,
        };
        let printed = format!("{event:?}");
        assert!(
            !printed.contains("bí mật") && printed.contains('3'),
            "{printed}"
        );
    }

    #[test]
    fn monitor_is_shareable_and_drop_disconnects_receiver() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ClipboardMonitor>();
        let msg = MessageLoop::start().unwrap();
        let (monitor, events) = ClipboardMonitor::new(&msg).unwrap();
        drop(monitor);
        assert!(events.recv().is_err());
        // Dừng luồng message trước cũng không được làm Drop treo.
        let (monitor, events) = ClipboardMonitor::new(&msg).unwrap();
        msg.shutdown();
        drop(monitor);
        assert!(events.recv().is_err());
    }
}
