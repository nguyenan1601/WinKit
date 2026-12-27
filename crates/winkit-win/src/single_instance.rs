//! Bảo đảm chỉ một bản WinKit chạy trong mỗi phiên đăng nhập.

use std::ffi::OsStr;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_INVALID_NAME, GetLastError, WAIT_EVENT, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{CreateMutexW, INFINITE, WaitForMultipleObjects};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows::core::PCWSTR;

use crate::WinBridgeError;
use crate::sta::Event;
use crate::util::wide;

/// Cho phép mọi tiến trình đưa cửa sổ của mình lên trước trong lần tương tác này.
const ASFW_ANY: u32 = u32::MAX;

/// Giữ quyền "bản đang chạy" cho tới khi drop.
#[derive(Debug)]
pub struct SingleInstance {
    stop: Arc<Event>,
    listener: Option<JoinHandle<()>>,
    /// Sự tồn tại của mutex có tên chính là dấu hiệu đã có bản đang chạy.
    _mutex: OwnedHandle,
}

impl SingleInstance {
    /// `None` nếu đã có bản khác chạy; khi đó bản đang chạy nhận `on_second_launch`.
    ///
    /// `on_second_launch` được gọi từ luồng nền. Nó không được chờ luồng đang drop `SingleInstance`.
    pub fn acquire(
        name: &str,
        on_second_launch: impl Fn() + Send + 'static,
    ) -> Result<Option<Self>, WinBridgeError> {
        if name.is_empty() || name.len() > 128 || name.contains('\\') {
            return Err(WinBridgeError::from_code(
                ERROR_INVALID_NAME,
                "tên bản chạy duy nhất không hợp lệ",
            ));
        }
        // Cả hai bên đều tạo event trước mutex, nên hễ thấy mutex là chắc chắn báo được cho bản kia.
        let launch_name = wide(OsStr::new(&format!(r"Local\{name}.launch")))?;
        let launch = Event::new(Some(&launch_name))?;
        let mutex_name = wide(OsStr::new(&format!(r"Local\{name}.instance")))?;
        // SAFETY: tên kết thúc bằng NUL và còn sống trong lời gọi.
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) }
            .map_err(|e| WinBridgeError::from_windows(&e, "tạo mutex bản chạy duy nhất"))?;
        // SAFETY: đọc mã lỗi của CreateMutexW ngay phía trên.
        let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        // SAFETY: handle vừa tạo, chưa có chủ sở hữu khác.
        let mutex = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        if exists {
            // Bản mới đang có quyền lên trước; nhường quyền đó để bản cũ hiện được cửa sổ.
            // SAFETY: hàm chỉ nhận mã tiến trình.
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            launch.set();
            return Ok(None);
        }

        let stop = Arc::new(Event::new(None)?);
        let listener_stop = Arc::clone(&stop);
        let listener = std::thread::Builder::new()
            .name("winkit-win-instance".into())
            .spawn(move || listen(&listener_stop, &launch, &on_second_launch))
            .map_err(|e| WinBridgeError::Os {
                code: e.raw_os_error().unwrap_or_default() as u32,
                context: "tạo luồng winkit-win-instance".into(),
            })?;
        Ok(Some(Self {
            stop,
            listener: Some(listener),
            _mutex: mutex,
        }))
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(listener) = self.listener.take()
            && listener.thread().id() != std::thread::current().id()
        {
            let _ = listener.join();
        }
    }
}

fn listen(stop: &Event, launch: &Event, on_second_launch: &impl Fn()) {
    const LAUNCHED: WAIT_EVENT = WAIT_EVENT(WAIT_OBJECT_0.0 + 1);
    loop {
        // SAFETY: cả hai event còn sống trong suốt lúc chờ vì được mượn. `stop` đứng trước nên được
        // ưu tiên khi cả hai cùng bật.
        let result =
            unsafe { WaitForMultipleObjects(&[stop.raw(), launch.raw()], false, INFINITE) };
        match result {
            LAUNCHED => {
                if catch_unwind(AssertUnwindSafe(on_second_launch)).is_err() {
                    tracing::error!("xử lý lần mở thứ hai bị panic");
                }
            }
            WAIT_OBJECT_0 => return,
            other => {
                tracing::error!(code = other.0, "ngừng nghe lần mở thứ hai vì lỗi chờ");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn unique(label: &str) -> String {
        format!("WinKit.Test.{label}.{}", std::process::id())
    }

    #[test]
    fn second_acquire_notifies_first_and_name_is_released_on_drop() {
        let name = unique("notify");
        let (tx, rx) = mpsc::channel();
        let first = SingleInstance::acquire(&name, move || tx.send(()).unwrap())
            .unwrap()
            .expect("lần đầu phải giữ được tên");
        for _ in 0..2 {
            let second = SingleInstance::acquire(&name, || panic!("sai bản")).unwrap();
            assert!(second.is_none());
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        drop(first);
        assert!(rx.recv().is_err());
        assert!(SingleInstance::acquire(&name, || {}).unwrap().is_some());
    }

    #[test]
    fn panicking_callback_does_not_stop_listening() {
        let name = unique("panic");
        let (tx, rx) = mpsc::channel();
        let _first = SingleInstance::acquire(&name, move || {
            tx.send(()).unwrap();
            panic!("cố ý");
        })
        .unwrap()
        .unwrap();
        for _ in 0..2 {
            assert!(SingleInstance::acquire(&name, || {}).unwrap().is_none());
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
    }

    #[test]
    fn different_names_are_independent_and_bad_names_are_rejected() {
        let _a = SingleInstance::acquire(&unique("a"), || {})
            .unwrap()
            .unwrap();
        assert!(
            SingleInstance::acquire(&unique("b"), || {})
                .unwrap()
                .is_some()
        );
        for bad in ["", r"a\b", "a\0b"] {
            assert!(SingleInstance::acquire(bad, || {}).is_err());
        }
    }
}
