//! Kiểm thử phím nóng, clipboard, mạng và cửa sổ trên Windows thật. Không hiện cửa sổ nào.
#![cfg(windows)]

use std::num::NonZeroIsize;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use raw_window_handle::{RawWindowHandle, Win32WindowHandle, WindowHandle};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, IsWindowVisible, WINDOW_STYLE,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::{PCWSTR, w};
use winkit_win::{
    AdapterKind, ClipboardEvent, ClipboardMonitor, HotkeyManager, HotkeySpec, MessageLoop,
    WinBridgeError, WindowChrome, apply_chrome, configure_popup, list_lan_interfaces,
    work_area_at_cursor, write_clipboard_text,
};

const WAIT: Duration = Duration::from_secs(5);

fn spec(text: &str) -> HotkeySpec {
    text.parse().unwrap()
}

#[test]
#[ignore = "đăng ký phím nóng toàn cục thật"]
fn hotkey_conflict_keeps_old_binding_and_is_released_on_shutdown() {
    let first_loop = MessageLoop::start().unwrap();
    let (first, _events) = HotkeyManager::new(&first_loop).unwrap();
    first.rebind(spec("Ctrl+Alt+Shift+F24")).unwrap();
    // Đăng ký lại chính tổ hợp đang giữ phải thành công chứ không báo trùng.
    first.rebind(spec("Ctrl+Alt+Shift+F24")).unwrap();

    let second_loop = MessageLoop::start().unwrap();
    let (second, _events) = HotkeyManager::new(&second_loop).unwrap();
    second.rebind(spec("Ctrl+Alt+Shift+F23")).unwrap();
    assert_eq!(
        second.rebind(spec("Ctrl+Alt+Shift+F24")),
        Err(WinBridgeError::HotkeyAlreadyRegistered)
    );
    assert_eq!(second.current(), Some(spec("Ctrl+Alt+Shift+F23")));
    // Phím cũ thật sự còn được Windows giữ: bên khác không đăng ký được.
    assert_eq!(
        first.rebind(spec("Ctrl+Alt+Shift+F23")),
        Err(WinBridgeError::HotkeyAlreadyRegistered)
    );

    first_loop.shutdown();
    first_loop.shutdown();
    assert_eq!(first.current(), None);
    assert_eq!(
        first.rebind(spec("Ctrl+Alt+Shift+F22")),
        Err(WinBridgeError::LoopDisconnected)
    );
    // Luồng đầu đã nhả phím nên giờ đăng ký được.
    second.rebind(spec("Ctrl+Alt+Shift+F24")).unwrap();
    second.unregister().unwrap();
    assert_eq!(second.current(), None);

    // Drop manager cũng phải nhả phím.
    second.rebind(spec("Ctrl+Alt+Shift+F24")).unwrap();
    drop(second);
    let (third, _events) = HotkeyManager::new(&second_loop).unwrap();
    third.rebind(spec("Ctrl+Alt+Shift+F24")).unwrap();
}

#[test]
#[ignore = "cần luồng message thật"]
fn drop_order_never_hangs() {
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        for shutdown_first in [true, false] {
            let msg = MessageLoop::start().unwrap();
            let hotkeys = HotkeyManager::new(&msg).unwrap();
            hotkeys.0.rebind(spec("Ctrl+Alt+Shift+F24")).unwrap();
            let clipboard = ClipboardMonitor::new(&msg).unwrap();
            if shutdown_first {
                msg.shutdown();
            }
            drop(msg);
            drop(clipboard);
            drop(hotkeys);
        }
        done.send(()).unwrap();
    });
    finished.recv_timeout(WAIT).expect("thoát bị treo hoặc lỗi");
}

#[test]
#[ignore = "đọc cấu hình mạng thật"]
fn lan_interfaces_are_usable_and_sorted() {
    let list = list_lan_interfaces().unwrap();
    if list.is_empty() {
        eprintln!("LƯU Ý: máy không có địa chỉ IPv4 nào đang hoạt động");
    }
    for item in &list {
        assert!(!item.ipv4.is_loopback() && !item.ipv4.is_unspecified());
        assert!((1..=32).contains(&item.prefix_len));
        assert!(!item.name.is_empty() && !item.description.is_empty());
        assert_eq!(
            item.kind == AdapterKind::LinkLocalOnly,
            item.ipv4.is_link_local()
        );
    }
    assert!(list.is_sorted_by_key(|i| (i.kind, i.metric, i.if_index)));
}

// ---------------------------------------------------------------------------------------------
// Clipboard

struct OpenedClipboard;

impl OpenedClipboard {
    fn new() -> Self {
        let deadline = Instant::now() + WAIT;
        loop {
            // SAFETY: cân bằng bằng CloseClipboard trong Drop.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Self;
            }
            assert!(Instant::now() < deadline, "không mở được clipboard");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for OpenedClipboard {
    fn drop(&mut self) {
        // SAFETY: luồng này đang mở clipboard.
        let _ = unsafe { CloseClipboard() };
    }
}

const CF_TEXT: u32 = 1;
const CF_OEMTEXT: u32 = 7;
const CF_UNICODETEXT: u32 = 13;
const CF_LOCALE: u32 = 16;

fn put(format: u32, bytes: &[u8]) {
    // SAFETY: clipboard đang mở và đã được làm trống bởi luồng này; khối nhớ được trao cho Windows.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), GlobalLock(memory).cast(), bytes.len());
        let _ = GlobalUnlock(memory);
        SetClipboardData(format, Some(HANDLE(memory.0))).unwrap();
    }
}

fn utf16_bytes(text: &[u16]) -> Vec<u8> {
    text.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

/// Nội dung clipboard của người dùng: lưu lại lúc tạo, trả lại khi drop kể cả khi bài kiểm thử lỗi.
struct SavedClipboard(Option<Vec<u16>>);

impl SavedClipboard {
    /// `None` nếu clipboard có nội dung không phải văn bản thuần nên không thể trả lại nguyên vẹn.
    fn save() -> Option<Self> {
        let _open = OpenedClipboard::new();
        let mut format = 0;
        let mut has_text = false;
        loop {
            // SAFETY: clipboard đang mở.
            format = unsafe { EnumClipboardFormats(format) };
            match format {
                0 => break,
                CF_UNICODETEXT => has_text = true,
                // Windows tự sinh các dạng này từ văn bản Unicode.
                CF_TEXT | CF_OEMTEXT | CF_LOCALE => {}
                _ => return None,
            }
        }
        if !has_text {
            return Some(Self(None));
        }
        // SAFETY: clipboard đang mở; handle là đồ mượn, chỉ đọc tới NUL rồi nhả khóa.
        let text = unsafe {
            let memory = HGLOBAL(GetClipboardData(CF_UNICODETEXT).ok()?.0);
            let text = PCWSTR(GlobalLock(memory).cast()).as_wide().to_vec();
            let _ = GlobalUnlock(memory);
            text
        };
        Some(Self(Some(text)))
    }
}

impl Drop for SavedClipboard {
    fn drop(&mut self) {
        let _open = OpenedClipboard::new();
        // SAFETY: clipboard đang mở trên luồng này.
        let _ = unsafe { EmptyClipboard() };
        if let Some(text) = &mut self.0 {
            text.push(0);
            put(CF_UNICODETEXT, &utf16_bytes(text));
        }
    }
}

/// Giả lập một ứng dụng khác sao chép văn bản kèm các format đánh dấu.
fn copy_as_other_app(text: &str, marks: &[(PCWSTR, u32)]) {
    let _open = OpenedClipboard::new();
    // SAFETY: clipboard đang mở; tên format là chuỗi tĩnh.
    unsafe {
        EmptyClipboard().unwrap();
        for (name, value) in marks {
            put(RegisterClipboardFormatW(*name), &value.to_le_bytes());
        }
    }
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    put(CF_UNICODETEXT, &utf16_bytes(&units));
}

#[test]
#[ignore = "ghi tạm vào clipboard của người dùng"]
fn clipboard_monitor_respects_pause_marks_and_own_writes() {
    let Some(_saved) = SavedClipboard::save() else {
        eprintln!(
            "BỎ QUA: clipboard đang có nội dung không phải văn bản thuần, không thể khôi phục"
        );
        return;
    };
    let msg: Arc<MessageLoop> = MessageLoop::start().unwrap();
    let (monitor, events) = ClipboardMonitor::new(&msg).unwrap();
    let unique = |label: &str| format!("winkit-test {label} {}", std::process::id());
    let expect = |label: &str| {
        let ClipboardEvent::TextCopied { text, .. } =
            events.recv_timeout(WAIT).expect("không nhận được sự kiện")
        else {
            unreachable!()
        };
        // So sánh bằng bool để không bao giờ in nội dung clipboard ra màn hình.
        assert!(text == unique(label), "nhận sai mục khi chờ \"{label}\"");
    };

    // Mặc định tạm dừng: mục này không được xuất hiện, kể cả sau khi bật.
    copy_as_other_app(&unique("lúc tạm dừng"), &[]);
    std::thread::sleep(Duration::from_millis(200));
    monitor.set_paused(false);

    copy_as_other_app(&unique("bình thường"), &[]);
    expect("bình thường");

    let history = w!("CanIncludeInClipboardHistory");
    let blocked: [&[(PCWSTR, u32)]; 3] = [
        &[(w!("ExcludeClipboardContentFromMonitorProcessing"), 0)],
        &[(w!("Clipboard Viewer Ignore"), 0)],
        &[(history, 0)],
    ];
    for marks in blocked {
        copy_as_other_app(&unique("bí mật"), marks);
        // Chờ worker xử lý riêng từng lần, nếu không các tín hiệu sẽ gộp lại và bài kiểm thử thành vô nghĩa.
        std::thread::sleep(Duration::from_millis(200));
    }
    write_clipboard_text(&msg, &unique("tự ghi")).unwrap();
    std::thread::sleep(Duration::from_millis(200));

    copy_as_other_app(&unique("được phép"), &[(history, 1)]);
    // Sự kiện kế tiếp phải là mục này, tức là mọi mục bị chặn ở trên đều không lọt qua.
    expect("được phép");

    drop(monitor);
    assert!(events.recv().is_err());
}

#[test]
#[ignore = "ghi tạm vào clipboard của người dùng"]
fn write_clipboard_text_round_trips_and_marks_origin() {
    let Some(_saved) = SavedClipboard::save() else {
        eprintln!(
            "BỎ QUA: clipboard đang có nội dung không phải văn bản thuần, không thể khôi phục"
        );
        return;
    };
    let msg = MessageLoop::start().unwrap();
    let expected = format!("một triệu đồng 🇻🇳\r\n{}", std::process::id());
    write_clipboard_text(&msg, &expected).unwrap();
    {
        let _open = OpenedClipboard::new();
        // SAFETY: clipboard đang mở; handle là đồ mượn, chỉ đọc rồi nhả khóa.
        let text = unsafe {
            let origin = RegisterClipboardFormatW(w!("WinKit.ClipboardOrigin"));
            assert!(GetClipboardData(origin).is_ok());
            let memory = HGLOBAL(GetClipboardData(CF_UNICODETEXT).unwrap().0);
            let text = PCWSTR(GlobalLock(memory).cast()).to_string().unwrap();
            let _ = GlobalUnlock(memory);
            text
        };
        assert!(text == expected, "văn bản đọc lại không khớp");
    }
    assert!(write_clipboard_text(&msg, "a\0b").is_err());
    msg.shutdown();
    assert_eq!(
        write_clipboard_text(&msg, "x"),
        Err(WinBridgeError::LoopDisconnected)
    );
}

// ---------------------------------------------------------------------------------------------
// Cửa sổ

struct HiddenWindow(HWND);

impl HiddenWindow {
    fn new() -> Self {
        // SAFETY: lớp STATIC có sẵn của hệ thống; không có WS_VISIBLE nên không bao giờ hiện ra.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW | WS_EX_TOPMOST,
                w!("STATIC"),
                w!("winkit-test"),
                WINDOW_STYLE(0),
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        Self(hwnd)
    }

    fn handle(&self) -> WindowHandle<'_> {
        let raw = Win32WindowHandle::new(NonZeroIsize::new(self.0.0 as isize).unwrap());
        // SAFETY: cửa sổ sống ít nhất bằng `self`.
        unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(raw)) }
    }

    fn ex_style(&self) -> u32 {
        // SAFETY: cửa sổ còn sống.
        unsafe { GetWindowLongPtrW(self.0, GWL_EXSTYLE) as u32 }
    }
}

impl Drop for HiddenWindow {
    fn drop(&mut self) {
        // SAFETY: cửa sổ do luồng này tạo.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

#[test]
#[ignore = "tạo cửa sổ ẩn thật"]
fn configure_popup_hides_from_taskbar_and_keeps_other_styles() {
    let window = HiddenWindow::new();
    configure_popup(window.handle()).unwrap();
    configure_popup(window.handle()).unwrap();
    let style = window.ex_style();
    assert_ne!(style & WS_EX_TOOLWINDOW.0, 0);
    assert_ne!(style & WS_EX_TOPMOST.0, 0);
    assert_eq!(style & WS_EX_APPWINDOW.0, 0);
    let chrome = WindowChrome {
        dark: true,
        rounded: true,
    };
    apply_chrome(window.handle(), chrome).unwrap();
    // SAFETY: cửa sổ còn sống.
    assert!(!unsafe { IsWindowVisible(window.0) }.as_bool());
}

#[test]
#[ignore = "tạo cửa sổ ẩn thật"]
fn window_from_another_thread_or_destroyed_is_rejected() {
    let window = HiddenWindow::new();
    let raw = window.0.0 as isize;
    let call = move || {
        let handle = Win32WindowHandle::new(NonZeroIsize::new(raw).unwrap());
        // SAFETY: hàm được gọi phải tự kiểm tra handle, đó chính là điều đang kiểm thử.
        configure_popup(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    };
    let code = |result| match result {
        Err(WinBridgeError::Os { code, .. }) => code,
        other => panic!("{other:?}"),
    };
    assert_eq!(code(std::thread::spawn(call).join().unwrap()), 5);
    drop(window);
    assert_eq!(code(call()), 1400);
}

#[test]
#[ignore = "đọc màn hình thật"]
fn work_area_is_not_empty() {
    let area = work_area_at_cursor().unwrap();
    assert!(area.width > 0 && area.height > 0, "{area:?}");
}
