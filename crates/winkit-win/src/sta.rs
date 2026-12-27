//! Luồng STA sống lâu cho các thao tác shell.

use std::collections::VecDeque;
use std::marker::PhantomData;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HANDLE, WAIT_FAILED};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, TranslateMessage,
};
use windows::core::PCWSTR;

use crate::WinBridgeError;
use crate::util::lock;

/// Giữ COM ở chế độ STA. Mọi con trỏ COM phải được thả trước khi guard này drop.
struct ComStaGuard {
    // CoUninitialize phải chạy trên đúng luồng đã khởi tạo nên guard không được Send.
    _not_send: PhantomData<*const ()>,
}

impl ComStaGuard {
    fn new() -> Result<Self, WinBridgeError> {
        // SAFETY: tham số dự trữ là None; guard bảo đảm CoUninitialize cân bằng trên cùng luồng.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        // S_OK và S_FALSE đều phải cân bằng bằng CoUninitialize; mã lỗi thì không.
        hr.ok()
            .map_err(|e| WinBridgeError::from_windows(&e, "khởi tạo COM STA"))?;
        Ok(Self {
            _not_send: PhantomData,
        })
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        // SAFETY: chỉ tồn tại sau một CoInitializeEx thành công trên chính luồng này.
        unsafe { CoUninitialize() };
    }
}

/// Event Win32 tự reset, dùng để đánh thức một luồng đang chờ.
#[derive(Debug)]
pub(crate) struct Event(OwnedHandle);

impl Event {
    pub(crate) fn new(name: Option<&[u16]>) -> Result<Self, WinBridgeError> {
        debug_assert!(name.is_none_or(|n| n.last() == Some(&0)));
        let name = name.map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
        // SAFETY: `name` là null hoặc chuỗi kết thúc bằng NUL còn sống trong suốt lời gọi.
        let handle = unsafe { CreateEventW(None, false, false, name) }
            .map_err(|e| WinBridgeError::from_windows(&e, "tạo event"))?;
        // SAFETY: handle vừa tạo thành công và chưa có chủ sở hữu nào khác.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle.0) }))
    }

    pub(crate) fn set(&self) {
        // SAFETY: handle còn sống vì `self` sở hữu nó.
        if let Err(error) = unsafe { SetEvent(self.raw()) } {
            tracing::error!(%error, "không đặt được event");
        }
    }

    pub(crate) fn raw(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
}

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Event,
}

/// Một luồng STA có bơm message. Job bị panic sẽ kết thúc luồng; job còn chờ bị hủy bỏ.
pub(crate) struct StaWorker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl StaWorker {
    pub(crate) fn spawn(name: &str) -> Result<Self, WinBridgeError> {
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            wake: Event::new(None)?,
        });
        let (ready_tx, ready_rx) = mpsc::channel();
        let worker_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let _close = CloseOnExit(&worker_shared);
                let _com = match ComStaGuard::new() {
                    Ok(guard) => guard,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                run(&worker_shared);
            })
            .map_err(|e| WinBridgeError::Os {
                code: e.raw_os_error().unwrap_or_default() as u32,
                context: format!("tạo luồng {name}"),
            })?;
        let worker = Self {
            shared,
            thread: Some(thread),
        };
        ready_rx
            .recv()
            .map_err(|_| WinBridgeError::LoopDisconnected)??;
        Ok(worker)
    }

    fn is_alive(&self) -> bool {
        !lock(&self.shared.queue).closed
    }

    /// Xếp job vào hàng đợi; lỗi nếu luồng đã dừng.
    pub(crate) fn submit(&self, job: impl FnOnce() + Send + 'static) -> Result<(), WinBridgeError> {
        {
            let mut queue = lock(&self.shared.queue);
            if queue.closed {
                return Err(WinBridgeError::LoopDisconnected);
            }
            queue.jobs.push_back(Box::new(job));
        }
        self.shared.wake.set();
        Ok(())
    }
}

impl Drop for StaWorker {
    fn drop(&mut self) {
        lock(&self.shared.queue).closed = true;
        self.shared.wake.set();
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != std::thread::current().id()
            && thread.join().is_err()
        {
            tracing::error!("luồng STA đã kết thúc do panic");
        }
    }
}

/// [`StaWorker`] được tạo ở lần dùng đầu tiên, và tạo lại nếu luồng cũ đã dừng.
pub(crate) struct LazyWorker {
    name: &'static str,
    slot: Mutex<Option<StaWorker>>,
}

impl LazyWorker {
    pub(crate) const fn new(name: &'static str) -> Self {
        Self {
            name,
            slot: Mutex::new(None),
        }
    }

    pub(crate) fn submit(&self, job: impl FnOnce() + Send + 'static) -> Result<(), WinBridgeError> {
        let mut slot = lock(&self.slot);
        let worker = match slot.take().filter(StaWorker::is_alive) {
            Some(worker) => worker,
            None => StaWorker::spawn(self.name)?,
        };
        slot.insert(worker).submit(job)
    }

    /// Chờ luồng hiện tại dừng hẳn; lần `submit` sau sẽ tạo luồng mới.
    pub(crate) fn retire(&self) {
        let worker = lock(&self.slot).take();
        drop(worker);
    }
}

/// Dù thoát bình thường hay do panic, hàng đợi phải đóng và job chờ phải được thả để bên gọi biết.
struct CloseOnExit<'a>(&'a Shared);

impl Drop for CloseOnExit<'_> {
    fn drop(&mut self) {
        let pending = {
            let mut queue = lock(&self.0.queue);
            queue.closed = true;
            std::mem::take(&mut queue.jobs)
        };
        drop(pending);
    }
}

fn run(shared: &Shared) {
    loop {
        // Tách ra khỏi điều kiện `if let` để không giữ khóa trong lúc chạy job.
        let (job, closed) = {
            let mut queue = lock(&shared.queue);
            (queue.jobs.pop_front(), queue.closed)
        };
        if let Some(job) = job {
            job();
            continue;
        }
        if closed {
            return;
        }
        let handles = [shared.wake.raw()];
        // SAFETY: event còn sống suốt vòng lặp vì `shared` được mượn.
        let result = unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if result == WAIT_FAILED {
            tracing::error!("luồng STA không chờ được sự kiện, dừng lại");
            return;
        }
        pump_messages();
    }
}

/// STA phải bơm message, nếu không cửa sổ ẩn của COM sẽ làm nghẽn tiến trình khác.
fn pump_messages() {
    let mut msg = MSG::default();
    // SAFETY: `msg` là vùng nhớ hợp lệ; chỉ lấy message của chính luồng này.
    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
        // SAFETY: `msg` vừa được PeekMessageW điền đầy đủ.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_run_in_order_on_named_thread_and_drop_drains() {
        let worker = StaWorker::spawn("winkit-test-sta").unwrap();
        let (tx, rx) = mpsc::channel();
        for i in 0..20 {
            let tx = tx.clone();
            worker
                .submit(move || {
                    let name = std::thread::current().name().map(str::to_owned);
                    tx.send((i, name)).unwrap();
                })
                .unwrap();
        }
        drop(worker);
        drop(tx);
        let seen: Vec<_> = rx.iter().collect();
        assert_eq!(seen.len(), 20);
        for (i, (index, name)) in seen.into_iter().enumerate() {
            assert_eq!(index, i);
            assert_eq!(name.as_deref(), Some("winkit-test-sta"));
        }
    }

    #[test]
    fn panicking_job_closes_worker_and_releases_waiters() {
        let worker = StaWorker::spawn("winkit-test-sta").unwrap();
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let (tx, rx) = mpsc::channel::<()>();
        worker
            .submit(move || {
                let _ = gate_rx.recv();
                panic!("cố ý");
            })
            .unwrap();
        worker.submit(move || drop(tx)).unwrap();
        gate_tx.send(()).unwrap();
        // Job thứ hai không bao giờ chạy, nhưng kênh của nó vẫn phải được đóng.
        assert!(rx.recv().is_err());
        assert_eq!(
            worker.submit(|| {}).unwrap_err(),
            WinBridgeError::LoopDisconnected
        );
    }
}
