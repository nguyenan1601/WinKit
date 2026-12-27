//! Tinh chỉnh cửa sổ do giao diện sở hữu. Mọi handle ở đây đều là handle mượn.

use raw_window_handle::{RawWindowHandle, WindowHandle};
use windows::Win32::Foundation::{
    E_INVALIDARG, ERROR_ACCESS_DENIED, ERROR_INVALID_WINDOW_HANDLE, ERROR_SUCCESS, GetLastError,
    HWND, POINT, SetLastError,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
    DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetCursorPos, GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindow,
    SW_RESTORE, SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
};

use crate::WinBridgeError;

/// Kiểu khung cửa sổ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowChrome {
    pub dark: bool,
    pub rounded: bool,
}

/// Hình chữ nhật trên màn hình, đơn vị pixel vật lý.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Lấy HWND và xác nhận nó thuộc đúng tiến trình và luồng đang gọi.
pub(crate) fn borrowed_hwnd(window: WindowHandle<'_>) -> Result<HWND, WinBridgeError> {
    let RawWindowHandle::Win32(handle) = window.as_raw() else {
        return Err(WinBridgeError::from_code(
            ERROR_INVALID_WINDOW_HANDLE,
            "cửa sổ không phải loại Win32",
        ));
    };
    let hwnd = HWND(handle.hwnd.get() as *mut _);
    // SAFETY: IsWindow chấp nhận mọi giá trị handle.
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return Err(WinBridgeError::from_code(
            ERROR_INVALID_WINDOW_HANDLE,
            "cửa sổ không còn tồn tại",
        ));
    }
    let mut process = 0;
    // SAFETY: `process` là biến cục bộ hợp lệ; hai hàm còn lại không có tiền điều kiện.
    let owned_here = unsafe {
        let thread = GetWindowThreadProcessId(hwnd, Some(&mut process));
        thread == GetCurrentThreadId() && process == GetCurrentProcessId()
    };
    if owned_here {
        Ok(hwnd)
    } else {
        Err(WinBridgeError::from_code(
            ERROR_ACCESS_DENIED,
            "phải gọi trên luồng sở hữu cửa sổ",
        ))
    }
}

/// Phân biệt giá trị `0` hợp lệ với lỗi của họ hàm `*WindowLongPtrW`.
fn window_long(context: &str, call: impl FnOnce() -> isize) -> Result<isize, WinBridgeError> {
    // SAFETY: chỉ đặt mã lỗi của luồng hiện tại.
    unsafe { SetLastError(ERROR_SUCCESS) };
    let value = call();
    // SAFETY: chỉ đọc mã lỗi của luồng hiện tại.
    let code = unsafe { GetLastError() };
    if value == 0 && code != ERROR_SUCCESS {
        Err(WinBridgeError::from_code(code, context))
    } else {
        Ok(value)
    }
}

/// Ẩn cửa sổ popup khỏi taskbar và Alt+Tab.
///
/// Nên gọi trước khi hiện cửa sổ: taskbar chỉ xét lại kiểu cửa sổ ở lần hiện kế tiếp.
pub fn configure_popup(window: WindowHandle<'_>) -> Result<(), WinBridgeError> {
    let hwnd = borrowed_hwnd(window)?;
    // SAFETY: `hwnd` vừa được xác nhận thuộc luồng này; chỉ đọc style.
    let style = window_long("đọc kiểu cửa sổ", || unsafe {
        GetWindowLongPtrW(hwnd, GWL_EXSTYLE)
    })?;
    // winit gắn sẵn WS_EX_APPWINDOW, cờ này ép cửa sổ lên taskbar bất chấp WS_EX_TOOLWINDOW.
    let wanted = (style | WS_EX_TOOLWINDOW.0 as isize) & !(WS_EX_APPWINDOW.0 as isize);
    if wanted == style {
        return Ok(());
    }
    // SAFETY: như trên; giá trị mới là cờ style, không phải con trỏ.
    window_long("đặt kiểu cửa sổ", || unsafe {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted)
    })?;
    // SAFETY: chỉ báo Windows nạp lại khung, không đổi vị trí, kích thước hay focus.
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    }
    .map_err(|e| WinBridgeError::from_windows(&e, "áp dụng kiểu cửa sổ"))
}

/// Hiện cửa sổ và đưa lên trước.
///
/// Lỗi `ERROR_ACCESS_DENIED` nghĩa là cửa sổ đã hiện nhưng Windows không cho giành focus.
pub fn activate_window(window: WindowHandle<'_>) -> Result<(), WinBridgeError> {
    let hwnd = borrowed_hwnd(window)?;
    // SAFETY: `hwnd` vừa được xác nhận thuộc luồng này.
    let foreground = unsafe {
        let command = if IsIconic(hwnd).as_bool() {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        let _ = ShowWindow(hwnd, command);
        SetForegroundWindow(hwnd).as_bool()
    };
    if foreground {
        Ok(())
    } else {
        Err(WinBridgeError::from_code(
            ERROR_ACCESS_DENIED,
            "Windows không cho đưa cửa sổ lên trước",
        ))
    }
}

/// Áp dụng chế độ tối và bo góc. Thuộc tính mà Windows 10 không hỗ trợ sẽ được bỏ qua.
pub fn apply_chrome(window: WindowHandle<'_>, chrome: WindowChrome) -> Result<(), WinBridgeError> {
    let hwnd = borrowed_hwnd(window)?;
    set_dwm_attribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        i32::from(chrome.dark),
        "đặt chế độ tối cho khung cửa sổ",
    )?;
    let corner = if chrome.rounded {
        DWMWCP_ROUND
    } else {
        DWMWCP_DONOTROUND
    };
    set_dwm_attribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        corner.0,
        "đặt kiểu bo góc cửa sổ",
    )
}

fn set_dwm_attribute(
    hwnd: HWND,
    attribute: DWMWINDOWATTRIBUTE,
    value: i32,
    context: &str,
) -> Result<(), WinBridgeError> {
    // SAFETY: cả hai thuộc tính dùng ở đây đều nhận đúng 4 byte; `value` sống trong lời gọi.
    let result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            (&raw const value).cast(),
            size_of::<i32>() as u32,
        )
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.code() == E_INVALIDARG => {
            tracing::debug!(
                context,
                "phiên bản Windows này không hỗ trợ thuộc tính khung"
            );
            Ok(())
        }
        Err(error) => Err(WinBridgeError::from_windows(&error, context)),
    }
}

/// Vùng làm việc (không tính taskbar) của màn hình đang chứa con trỏ chuột.
pub fn work_area_at_cursor() -> Result<ScreenRect, WinBridgeError> {
    let mut cursor = POINT::default();
    // SAFETY: `cursor` là biến cục bộ hợp lệ.
    unsafe { GetCursorPos(&mut cursor) }
        .map_err(|e| WinBridgeError::from_windows(&e, "đọc vị trí con trỏ"))?;
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: MONITOR_DEFAULTTONEAREST luôn trả màn hình hợp lệ; `info` đã đặt cbSize.
    let ok = unsafe {
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info)
    };
    if !ok.as_bool() {
        return Err(WinBridgeError::last_os("đọc thông tin màn hình"));
    }
    let area = info.rcWork;
    Ok(ScreenRect {
        x: area.left,
        y: area.top,
        width: area.right - area.left,
        height: area.bottom - area.top,
    })
}
