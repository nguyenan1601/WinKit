//! Luồng `winkit-win-msg` với một cửa sổ message-only, nơi nhận phím nóng và tín hiệu clipboard.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, ThreadId};
use std::time::Duration;

use windows::Win32::Foundation::{
    ERROR_BUSY, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
    MSG, PostMessageW, PostQuitMessage, RegisterClassExW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
    WM_CLIPBOARDUPDATE, WM_DESTROY, WM_HOTKEY, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

use crate::WinBridgeError;
use crate::clipboard::ClipboardListeners;
use crate::hotkey::{HotkeyTable, Win32Hotkeys};
use crate::util::lock;

const WINDOW_CLASS: PCWSTR = w!("WinKit.MessageWindow");
const WM_APP_CMD: u32 = WM_APP + 1;
const WM_APP_SHUTDOWN: u32 = WM_APP + 2;
const COMMAND_QUEUE: usize = 32;

/// Trạng thái chỉ được chạm tới trên luồng sở hữu cửa sổ.
pub(crate) struct LoopState {
    pub(crate) hotkeys: HotkeyTable<Win32Hotkeys>,
    pub(crate) clipboard: ClipboardListeners,
}

type Task = Box<dyn FnOnce(&mut LoopState) + Send>;
/// Ô chứa lệnh: bên gọi có thể rút lại nếu không đánh thức được luồng xử lý.
type TaskSlot = Arc<Mutex<Option<Task>>>;

/// Luồng Win32 `winkit-win-msg`. Drop sẽ tự [`shutdown`](Self::shutdown).
pub struct MessageLoop {
    /// Giá trị số của HWND: cửa sổ thuộc về luồng nền, ở đây chỉ dùng để gửi message.
    hwnd: isize,
    commands: SyncSender<TaskSlot>,
    accepting: Mutex<bool>,
    thread_id: ThreadId,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl fmt::Debug for MessageLoop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MessageLoop").finish_non_exhaustive()
    }
}

impl MessageLoop {
    /// Khởi động luồng và chờ tới khi cửa sổ message-only sẵn sàng.
    pub fn start() -> Result<Arc<Self>, WinBridgeError> {
        let (commands, command_rx) = mpsc::sync_channel(COMMAND_QUEUE);
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("winkit-win-msg".into())
            .spawn(move || thread_main(&command_rx, &ready_tx))
            .map_err(|e| WinBridgeError::Os {
                code: e.raw_os_error().unwrap_or_default() as u32,
                context: "tạo luồng winkit-win-msg".into(),
            })?;
        let hwnd = ready_rx
            .recv()
            .map_err(|_| WinBridgeError::LoopDisconnected)??;
        Ok(Arc::new(Self {
            hwnd,
            commands,
            accepting: Mutex::new(true),
            thread_id: thread.thread().id(),
            thread: Mutex::new(Some(thread)),
        }))
    }

    /// Ngừng nhận lệnh, gỡ mọi đăng ký rồi chờ luồng kết thúc. Gọi nhiều lần vô hại.
    pub fn shutdown(&self) {
        *lock(&self.accepting) = false;
        if std::thread::current().id() == self.thread_id {
            // Không thể tự join chính mình; chỉ yêu cầu dừng.
            let _ = self.post(WM_APP_SHUTDOWN);
            return;
        }
        // Giữ khóa trong lúc join để lời gọi song song cũng chỉ trả về khi luồng đã dừng hẳn.
        let mut slot = lock(&self.thread);
        let Some(thread) = slot.take() else { return };
        while let Err(error) = self.post(WM_APP_SHUTDOWN) {
            if thread.is_finished() {
                break;
            }
            tracing::warn!(%error, "chưa gửi được yêu cầu dừng tới winkit-win-msg, thử lại");
            std::thread::sleep(Duration::from_millis(5));
        }
        if thread.join().is_err() {
            tracing::error!("luồng winkit-win-msg đã kết thúc do panic");
        }
    }

    /// Chạy `f` trên luồng sở hữu cửa sổ và chờ kết quả.
    pub(crate) fn run<R, F>(&self, f: F) -> Result<R, WinBridgeError>
    where
        R: Send + 'static,
        F: FnOnce(&mut LoopState) -> Result<R, WinBridgeError> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::channel();
        let task: Task = Box::new(move |state| {
            let _ = reply_tx.send(f(state));
        });
        let slot: TaskSlot = Arc::new(Mutex::new(Some(task)));
        {
            // Khóa này xếp lệnh trước mọi yêu cầu dừng, nên lệnh đã nhận luôn được trả lời.
            let accepting = lock(&self.accepting);
            if !*accepting {
                return Err(WinBridgeError::LoopDisconnected);
            }
            self.commands
                .try_send(Arc::clone(&slot))
                .map_err(|error| match error {
                    mpsc::TrySendError::Full(_) => {
                        WinBridgeError::from_code(ERROR_BUSY, "hàng đợi lệnh Win32 đã đầy")
                    }
                    mpsc::TrySendError::Disconnected(_) => WinBridgeError::LoopDisconnected,
                })?;
            if let Err(error) = self.post(WM_APP_CMD) {
                // Rút lệnh lại; nếu nó đã kịp chạy nhờ một lần đánh thức khác thì vẫn chờ kết quả.
                if lock(&slot).take().is_some() {
                    return Err(error);
                }
            }
        }
        // `slot` giữ gián tiếp đầu gửi của kênh trả lời; không thả thì `recv` có thể treo mãi.
        drop(slot);
        reply_rx
            .recv()
            .map_err(|_| WinBridgeError::LoopDisconnected)?
    }

    /// Cửa sổ để gắn quyền sở hữu clipboard. Lỗi nếu luồng đã dừng.
    pub(crate) fn owner_window(&self) -> Result<HWND, WinBridgeError> {
        if *lock(&self.accepting) {
            Ok(self.window())
        } else {
            Err(WinBridgeError::LoopDisconnected)
        }
    }

    fn window(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }

    fn post(&self, message: u32) -> Result<(), WinBridgeError> {
        // SAFETY: PostMessageW chấp nhận handle đã hết hiệu lực (trả lỗi); không truyền con trỏ.
        unsafe { PostMessageW(Some(self.window()), message, WPARAM(0), LPARAM(0)) }
            .map_err(|e| WinBridgeError::from_windows(&e, "gửi lệnh tới winkit-win-msg"))
    }
}

impl Drop for MessageLoop {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn thread_main(commands: &Receiver<TaskSlot>, ready: &mpsc::Sender<Result<isize, WinBridgeError>>) {
    let hwnd = match create_window() {
        Ok(hwnd) => hwnd,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let mut state = LoopState {
        hotkeys: HotkeyTable::new(Win32Hotkeys::new(hwnd)),
        clipboard: ClipboardListeners::new(hwnd),
    };
    let _ = ready.send(Ok(hwnd.0 as isize));

    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` hợp lệ; nhận mọi message của luồng này.
        match unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 {
            0 => break,
            -1 => {
                let error = WinBridgeError::last_os("GetMessageW");
                tracing::error!(%error, "vòng lặp message dừng vì lỗi");
                destroy(hwnd, &mut state);
                break;
            }
            _ => {}
        }
        if msg.hwnd != hwnd {
            // SAFETY: `msg` vừa được GetMessageW điền.
            unsafe { DispatchMessageW(&msg) };
            continue;
        }
        // Các message này đều được post nên xử lý ngay ở đây, WndProc không cần chạm vào trạng thái.
        match msg.message {
            WM_APP_CMD => run_commands(commands, &mut state),
            WM_APP_SHUTDOWN => destroy(hwnd, &mut state),
            WM_HOTKEY => state.hotkeys.on_hotkey(msg.wParam.0),
            WM_CLIPBOARDUPDATE => state.clipboard.notify(),
            _ => {
                // SAFETY: `msg` vừa được GetMessageW điền.
                unsafe { DispatchMessageW(&msg) };
            }
        }
    }
}

fn run_commands(commands: &Receiver<TaskSlot>, state: &mut LoopState) {
    while let Ok(slot) = commands.try_recv() {
        let task = lock(&slot).take();
        if let Some(task) = task
            && catch_unwind(AssertUnwindSafe(|| task(state))).is_err()
        {
            tracing::error!("lệnh trên luồng winkit-win-msg bị panic");
        }
    }
}

/// Gỡ mọi đăng ký rồi hủy cửa sổ; `WM_DESTROY` sẽ kết thúc vòng lặp.
fn destroy(hwnd: HWND, state: &mut LoopState) {
    state.hotkeys.clear();
    state.clipboard.clear();
    // SAFETY: cửa sổ do chính luồng này tạo và chưa bị hủy (hủy xong vòng lặp dừng ngay).
    if let Err(error) = unsafe { DestroyWindow(hwnd) } {
        tracing::error!(%error, "không hủy được cửa sổ message-only");
        // SAFETY: chỉ đặt cờ thoát cho hàng đợi của luồng hiện tại.
        unsafe { PostQuitMessage(0) };
    }
}

fn create_window() -> Result<HWND, WinBridgeError> {
    // SAFETY: tên null nghĩa là module của tiến trình hiện tại, không cần giải phóng.
    let instance = unsafe { GetModuleHandleW(None) }
        .map_err(|e| WinBridgeError::from_windows(&e, "GetModuleHandleW"))?;
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_proc),
        hInstance: instance.into(),
        lpszClassName: WINDOW_CLASS,
        ..Default::default()
    };
    // SAFETY: `class` được khởi tạo đầy đủ, tên lớp là hằng tĩnh, `window_proc` sống mãi.
    if unsafe { RegisterClassExW(&class) } == 0 {
        // SAFETY: đọc mã lỗi của lời gọi ngay phía trên.
        let code = unsafe { GetLastError() };
        // Lớp dùng chung cho mọi MessageLoop trong tiến trình nên đăng ký trùng là bình thường.
        if code != ERROR_CLASS_ALREADY_EXISTS {
            return Err(WinBridgeError::from_code(code, "đăng ký lớp cửa sổ"));
        }
    }
    // SAFETY: lớp đã đăng ký; cửa sổ message-only không hiển thị và thuộc về luồng hiện tại.
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            WINDOW_CLASS,
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
    }
    .map_err(|e| WinBridgeError::from_windows(&e, "tạo cửa sổ message-only"))
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    catch_unwind(|| {
        if msg == WM_DESTROY {
            // SAFETY: chỉ đặt cờ thoát cho hàng đợi của luồng hiện tại.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        // SAFETY: chuyển tiếp nguyên vẹn tham số mà hệ thống đưa cho WndProc.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    })
    .unwrap_or(LRESULT(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HotkeyEvent, HotkeyManager, HotkeySpec};

    #[test]
    fn run_executes_on_message_thread() {
        let msg = MessageLoop::start().unwrap();
        let name = msg
            .run(|_| Ok(std::thread::current().name().map(str::to_owned)))
            .unwrap();
        assert_eq!(name.as_deref(), Some("winkit-win-msg"));
    }

    #[test]
    fn shutdown_is_idempotent_and_rejects_later_commands() {
        let msg = MessageLoop::start().unwrap();
        msg.shutdown();
        msg.shutdown();
        assert_eq!(msg.run(|_| Ok(())), Err(WinBridgeError::LoopDisconnected));
        assert!(msg.owner_window().is_err());
        assert!(lock(&msg.thread).is_none());
    }

    #[test]
    fn shutdown_during_concurrent_commands_never_hangs() {
        let msg = MessageLoop::start().unwrap();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    // Mỗi lệnh hoặc được trả lời, hoặc nhận lỗi ngắt kết nối; không bao giờ treo.
                    while msg.run(|_| Ok(())) != Err(WinBridgeError::LoopDisconnected) {}
                });
            }
            scope.spawn(|| msg.shutdown());
            scope.spawn(|| msg.shutdown());
        });
    }

    #[test]
    fn panicking_command_reports_error_and_keeps_loop_alive() {
        let msg = MessageLoop::start().unwrap();
        let result: Result<(), _> = msg.run(|_| panic!("cố ý"));
        assert_eq!(result, Err(WinBridgeError::LoopDisconnected));
        assert_eq!(msg.run(|_| Ok(7)), Ok(7));
    }

    #[test]
    fn two_loops_can_coexist() {
        let first = MessageLoop::start().unwrap();
        let second = MessageLoop::start().unwrap();
        drop(first);
        assert_eq!(second.run(|_| Ok(1)), Ok(1));
    }

    /// Đi qua đúng đường WM_HOTKEY thật nhưng không giả lập phím trên máy người dùng.
    #[test]
    #[ignore = "đăng ký phím nóng toàn cục thật"]
    fn wm_hotkey_reaches_receiver_and_stale_id_is_ignored() {
        let msg = MessageLoop::start().unwrap();
        let (manager, events) = HotkeyManager::new(&msg).unwrap();
        let old: HotkeySpec = "Ctrl+Alt+Shift+F23".parse().unwrap();
        let new: HotkeySpec = "Ctrl+Alt+Shift+F24".parse().unwrap();
        let active_id = |msg: &MessageLoop| msg.run(|s| Ok(s.hotkeys.active_ids())).unwrap()[0];
        manager.rebind(old).unwrap();
        let old_id = active_id(&msg);
        manager.rebind(new).unwrap();
        let new_id = active_id(&msg);
        assert_ne!(old_id, new_id);
        for id in [old_id, new_id] {
            // SAFETY: cửa sổ còn sống; WM_HOTKEY không mang con trỏ.
            unsafe {
                PostMessageW(
                    Some(msg.window()),
                    WM_HOTKEY,
                    WPARAM(id as usize),
                    LPARAM(0),
                )
            }
            .unwrap();
        }
        let event = events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(event, HotkeyEvent::Pressed { spec: new });
        // Một vòng khứ hồi bảo đảm message trước đó đã xử lý xong.
        msg.run(|_| Ok(())).unwrap();
        assert!(events.try_recv().is_err());
    }
}
