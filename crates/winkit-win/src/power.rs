//! Sự kiện ngủ và tỉnh của máy.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::panic::catch_unwind;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::System::Power::{
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, PowerRegisterSuspendResumeNotification,
    PowerUnregisterSuspendResumeNotification,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND,
};

use crate::WinBridgeError;
use crate::util::lock;

/// Sự kiện nguồn điện.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerEvent {
    Suspended,
    Resumed,
}

const EVENT_QUEUE: usize = 16;

/// Callback nhận một số định danh chứ không nhận con trỏ: Windows không cam kết callback đã chạy xong
/// khi hàm hủy đăng ký trả về, nên tra bảng là cách để không bao giờ chạm vào bộ nhớ đã giải phóng.
static SINKS: Mutex<BTreeMap<usize, SyncSender<PowerEvent>>> = Mutex::new(BTreeMap::new());

struct SinkEntry(usize);

impl SinkEntry {
    fn new(events: SyncSender<PowerEvent>) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        lock(&SINKS).insert(id, events);
        Self(id)
    }
}

impl Drop for SinkEntry {
    fn drop(&mut self) {
        lock(&SINKS).remove(&self.0);
    }
}

/// Theo dõi ngủ/tỉnh; Drop sẽ hủy đăng ký.
#[derive(Debug)]
pub struct PowerMonitor {
    registration: isize,
    sink: SinkEntry,
}

impl std::fmt::Debug for SinkEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SinkEntry({})", self.0)
    }
}

impl PowerMonitor {
    pub fn new() -> Result<(Self, Receiver<PowerEvent>), WinBridgeError> {
        let (events, receiver) = mpsc::sync_channel(EVENT_QUEUE);
        let sink = SinkEntry::new(events);
        let mut parameters = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(on_power_event),
            Context: sink.0 as *mut c_void,
        };
        let mut registration = std::ptr::null_mut();
        // SAFETY: `parameters` chỉ cần sống trong lời gọi (Windows chép lại nội dung); callback là
        // hàm tĩnh và Context là số định danh, không phải con trỏ bị dereference.
        let status = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                HANDLE((&raw mut parameters).cast()),
                &mut registration,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(WinBridgeError::from_code(
                status,
                "đăng ký sự kiện ngủ và tỉnh",
            ));
        }
        let monitor = Self {
            registration: registration as isize,
            sink,
        };
        Ok((monitor, receiver))
    }
}

impl Drop for PowerMonitor {
    fn drop(&mut self) {
        // SAFETY: đăng ký do `new` tạo và chỉ được hủy đúng một lần ở đây.
        let status =
            unsafe { PowerUnregisterSuspendResumeNotification(HPOWERNOTIFY(self.registration)) };
        if status != ERROR_SUCCESS {
            tracing::warn!(code = status.0, sink = ?self.sink, "không hủy được theo dõi nguồn điện");
        }
    }
}

/// Windows luôn gửi `RESUMEAUTOMATIC` khi tỉnh, rồi có thể gửi thêm `RESUMESUSPEND` khi có người
/// dùng; chỉ nhận loại đầu để mỗi lần tỉnh cho đúng một sự kiện.
fn map_event(event: u32) -> Option<PowerEvent> {
    match event {
        PBT_APMSUSPEND => Some(PowerEvent::Suspended),
        PBT_APMRESUMEAUTOMATIC => Some(PowerEvent::Resumed),
        _ => None,
    }
}

unsafe extern "system" fn on_power_event(
    context: *const c_void,
    event: u32,
    _setting: *const c_void,
) -> u32 {
    let _ = catch_unwind(|| {
        if let Some(event) = map_event(event) {
            let sink = lock(&SINKS).get(&(context as usize)).cloned();
            if let Some(sink) = sink
                && sink.try_send(event).is_err()
            {
                tracing::debug!(?event, "không còn ai nhận sự kiện nguồn điện");
            }
        }
    });
    ERROR_SUCCESS.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMESUSPEND};

    fn fire(context: usize, event: u32) {
        // SAFETY: callback coi context là số định danh và bỏ qua tham số cuối.
        let code = unsafe { on_power_event(context as *const c_void, event, std::ptr::null()) };
        assert_eq!(code, 0);
    }

    #[test]
    fn monitor_can_move_between_threads() {
        fn assert_send<T: Send>() {}
        assert_send::<PowerMonitor>();
    }

    #[test]
    fn callback_delivers_one_event_per_transition() {
        let (monitor, events) = PowerMonitor::new().unwrap();
        let id = monitor.sink.0;
        for event in [
            PBT_APMSUSPEND,
            PBT_APMRESUMEAUTOMATIC,
            PBT_APMRESUMESUSPEND,
            PBT_APMPOWERSTATUSCHANGE,
        ] {
            fire(id, event);
        }
        let received: Vec<_> = events.try_iter().collect();
        assert_eq!(received, [PowerEvent::Suspended, PowerEvent::Resumed]);

        drop(monitor);
        // Callback đến muộn sau khi hủy đăng ký phải vô hại.
        fire(id, PBT_APMSUSPEND);
        assert!(events.recv().is_err());
    }

    #[test]
    fn full_queue_or_dropped_receiver_does_not_block() {
        let (monitor, events) = PowerMonitor::new().unwrap();
        for _ in 0..EVENT_QUEUE * 2 {
            fire(monitor.sink.0, PBT_APMSUSPEND);
        }
        assert_eq!(events.try_iter().count(), EVENT_QUEUE);
        drop(events);
        fire(monitor.sink.0, PBT_APMSUSPEND);
    }
}
