//! Những gì ứng dụng cần từ Windows, gom sau một trait để chạy thử giao diện không cần desktop.

use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use raw_window_handle::{HasWindowHandle, WindowHandle};
use slint::{PhysicalPosition, Timer, Window};
use winkit_win::{
    HotkeyEvent, HotkeyManager, HotkeySpec, LanInterface, MessageLoop, ScreenRect, WinBridgeError,
    WindowChrome, activate_window, apply_chrome, configure_popup, list_lan_interfaces,
    work_area_at_cursor, write_clipboard_text,
};

use crate::dispatch::CopyText;

pub type ListAddresses = dyn Fn() -> Result<Vec<LanInterface>, WinBridgeError> + Send + Sync;

pub trait Desktop {
    /// Đăng ký phím gọi nhanh mới. Nếu lỗi, phím cũ vẫn hoạt động.
    fn register_hotkey(&self, spec: HotkeySpec) -> Result<(), WinBridgeError>;
    fn copy_text(&self) -> Arc<CopyText>;
    fn list_addresses(&self) -> Arc<ListAddresses>;
    /// Cửa sổ của hệ điều hành đã được tạo chưa. Slint tạo nó trễ một nhịp sau component.
    fn is_ready(&self, window: &Window) -> bool;
    fn apply_theme(&self, window: &Window, dark: bool);
    /// Đặt vị trí, hiện popup và đưa nó lên trước để gõ được ngay.
    fn present_popup(&self, window: &Window, dark: bool);
    fn activate(&self, window: &Window);
}

/// Bề rộng popup theo pixel logic, khớp với `HubPopup` trong `ui/popup.slint`.
const POPUP_WIDTH: f32 = 680.0;

pub struct WindowsDesktop {
    message_loop: Arc<MessageLoop>,
    hotkeys: HotkeyManager,
}

impl WindowsDesktop {
    pub fn new() -> Result<(Self, Receiver<HotkeyEvent>), WinBridgeError> {
        let message_loop = MessageLoop::start()?;
        let (hotkeys, events) = HotkeyManager::new(&message_loop)?;
        Ok((
            Self {
                message_loop,
                hotkeys,
            },
            events,
        ))
    }
}

impl Desktop for WindowsDesktop {
    fn register_hotkey(&self, spec: HotkeySpec) -> Result<(), WinBridgeError> {
        self.hotkeys.rebind(spec)
    }

    fn copy_text(&self) -> Arc<CopyText> {
        let message_loop = Arc::clone(&self.message_loop);
        Arc::new(move |text| write_clipboard_text(&message_loop, text))
    }

    fn list_addresses(&self) -> Arc<ListAddresses> {
        Arc::new(list_lan_interfaces)
    }

    fn is_ready(&self, window: &Window) -> bool {
        window.window_handle().window_handle().is_ok()
    }

    fn apply_theme(&self, window: &Window, dark: bool) {
        let chrome = WindowChrome {
            dark,
            rounded: true,
        };
        with_handle(window, "đổi màu khung cửa sổ", |handle| {
            apply_chrome(handle, chrome)
        });
    }

    fn present_popup(&self, window: &Window, dark: bool) {
        // Đặt kiểu cửa sổ trước khi hiện để thanh tác vụ không kịp thêm nút.
        with_handle(window, "cấu hình popup", configure_popup);
        self.apply_theme(window, dark);
        place_popup(window);
        if let Err(error) = window.show() {
            tracing::error!(%error, "không hiện được popup");
            return;
        }
        // winit đặt lại kiểu cửa sổ mỗi lần ẩn hoặc hiện, nên phải cấu hình lại.
        with_handle(window, "cấu hình popup", configure_popup);
        with_handle(window, "đưa popup lên trước", activate_window);
    }

    fn activate(&self, window: &Window) {
        with_handle(window, "đưa cửa sổ lên trước", activate_window);
    }
}

fn with_handle(
    window: &Window,
    action: &str,
    run: impl FnOnce(WindowHandle<'_>) -> Result<(), WinBridgeError>,
) {
    let handle = window.window_handle();
    match handle.window_handle() {
        Ok(handle) => {
            if let Err(error) = run(handle) {
                tracing::warn!(%error, action, "thao tác cửa sổ thất bại");
            }
        }
        Err(error) => tracing::warn!(%error, action, "chưa có cửa sổ hệ thống"),
    }
}

/// Chuyển popup sang màn hình đang có con trỏ.
fn place_popup(window: &Window) {
    match work_area_at_cursor() {
        Ok(area) => {
            let (x, y) = popup_origin(area, window.scale_factor());
            window.set_position(PhysicalPosition::new(x, y));
        }
        Err(error) => tracing::warn!(%error, "không đọc được vùng làm việc của màn hình"),
    }
}

/// Căn lại popup sau khi Windows báo tỉ lệ của màn hình mới, vì lúc đặt vị trí lần đầu tỉ lệ
/// vẫn là của màn hình cũ.
pub fn settle_popup<T: slint::ComponentHandle + 'static>(popup: &T) {
    let popup = popup.as_weak();
    let scale_before = popup.upgrade().map(|popup| popup.window().scale_factor());
    Timer::single_shot(Duration::from_millis(30), move || {
        let Some(popup) = popup.upgrade() else { return };
        if popup.window().is_visible() && Some(popup.window().scale_factor()) != scale_before {
            place_popup(popup.window());
        }
    });
}

/// Góc trên trái của popup: giữa theo chiều ngang, trong một phần ba trên của vùng làm việc.
fn popup_origin(area: ScreenRect, scale: f32) -> (i32, i32) {
    let width = (POPUP_WIDTH * scale).round() as i32;
    (
        area.x + ((area.width - width) / 2).max(0),
        area.y + area.height / 5,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_sits_in_the_upper_third_of_its_monitor() {
        let area = ScreenRect {
            x: -1920,
            y: 40,
            width: 1920,
            height: 1040,
        };
        assert_eq!(popup_origin(area, 1.0), (-1300, 248));
        let (x, _) = popup_origin(area, 1.5);
        assert_eq!(x + 510, -960, "vẫn cân giữa ở tỉ lệ 150%");
    }

    #[test]
    fn popup_wider_than_the_monitor_starts_at_its_left_edge() {
        let area = ScreenRect {
            x: 100,
            y: 0,
            width: 800,
            height: 600,
        };
        assert_eq!(popup_origin(area, 2.0).0, 100);
    }
}
