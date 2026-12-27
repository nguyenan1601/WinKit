//! Chạy ứng dụng thật không cần desktop: vẽ vào bộ nhớ, đồng hồ do test điều khiển.
#![allow(dead_code)]

use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{
    EventLoopProxy, Key, Platform, WindowAdapter, WindowEvent, update_timers_and_animations,
};
use slint::{ComponentHandle, EventLoopError, LogicalSize, PlatformError, SharedString, Window};
use tokio_util::sync::CancellationToken;
use winkit_app::app::{App, on_ui};
use winkit_app::desktop::{Desktop, ListAddresses};
use winkit_app::dispatch::CopyText;
use winkit_app::services::Services;
use winkit_app::settings::SettingsStore;
use winkit_core::{
    ActionDescriptor, ActionError, ActionHandler, ActionOutcome, ActionPayload, ActionRisk,
    CommandItem, CommandProvider, JobError, JobProgress, PluginContext, PluginError,
    PluginManifest, Query, ResultSink, WinKitPlugin,
};
use winkit_plugins::VietTextPlugin;
use winkit_win::{AdapterKind, HotkeySpec, LanInterface, WinBridgeError};

type UiTask = Box<dyn FnOnce() + Send>;

/// Slint gắn với một luồng, còn `cargo test` chạy mỗi test ở một luồng riêng. Mọi test giao diện
/// vì vậy được chuyển về cùng một luồng, lần lượt từng cái.
pub fn on_ui_thread(test: impl FnOnce() + Send + 'static) {
    static THREAD: OnceLock<Mutex<Sender<UiTask>>> = OnceLock::new();
    let sender = THREAD.get_or_init(|| {
        let (sender, tasks) = mpsc::channel::<UiTask>();
        std::thread::spawn(move || {
            slint::platform::set_platform(Box::new(Headless)).unwrap();
            for task in tasks {
                task();
            }
        });
        Mutex::new(sender)
    });
    let (done, finished) = mpsc::channel();
    let task = Box::new(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(test));
        let _ = done.send(result);
    });
    sender.lock().unwrap().send(task).unwrap();
    if let Err(panic) = finished.recv().unwrap() {
        std::panic::resume_unwind(panic);
    }
}

struct Headless;

thread_local! {
    static PASTE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

pub fn paste(window: &Window, text: &str) {
    PASTE.set(Some(text.to_owned()));
    chord(window, &[Key::Control], 'v');
    PASTE.set(None);
}

static CLOCK_MS: AtomicU64 = AtomicU64::new(0);
static QUIT: AtomicBool = AtomicBool::new(false);

type Posted = (Sender<UiTask>, Mutex<Receiver<UiTask>>);

fn posted() -> &'static Posted {
    static POSTED: OnceLock<Posted> = OnceLock::new();
    POSTED.get_or_init(|| {
        let (sender, receiver) = mpsc::channel();
        (sender, Mutex::new(receiver))
    })
}

impl Platform for Headless {
    fn clipboard_text(&self, _: slint::platform::Clipboard) -> Option<String> {
        PASTE.with_borrow(Clone::clone)
    }

    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(CLOCK_MS.load(Ordering::Relaxed))
    }
    // Con trỏ nhấp nháy sẽ làm ảnh chụp khác nhau giữa các lần chạy.
    fn cursor_flash_cycle(&self) -> Duration {
        Duration::ZERO
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy))
    }
}

struct Proxy;

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        QUIT.store(true, Ordering::Release);
        // Đánh thức vòng chờ.
        self.invoke_from_event_loop(Box::new(|| {}))
    }
    fn invoke_from_event_loop(&self, task: UiTask) -> Result<(), EventLoopError> {
        posted()
            .0
            .send(task)
            .map_err(|_| EventLoopError::EventLoopTerminated)
    }
}

/// Cho đồng hồ của Slint chạy thêm `time`, đủ nhỏ từng bước để hẹn giờ nối tiếp nhau cùng chạy.
pub fn advance(time: Duration) {
    for _ in 0..time.as_millis().div_ceil(20) {
        CLOCK_MS.fetch_add(20, Ordering::Relaxed);
        update_timers_and_animations();
    }
}

/// Xử lý việc các luồng nền gửi về cho tới khi `ready`. Báo lỗi nếu quá lâu.
pub fn wait_until(what: &str, ready: impl Fn() -> bool) {
    let queue = posted().1.lock().unwrap_or_else(|error| error.into_inner());
    while !ready() {
        match queue.recv_timeout(Duration::from_secs(20)) {
            Ok(task) => task(),
            Err(_) => panic!("chờ quá lâu: {what}"),
        }
        update_timers_and_animations();
    }
}

#[derive(Default)]
pub struct FakeState {
    pub clipboard: Mutex<Vec<String>>,
    pub clipboard_busy: AtomicBool,
    pub taken_hotkeys: Mutex<HashSet<String>>,
    pub registered: Mutex<Option<String>>,
    pub network_down: AtomicBool,
}

struct FakeDesktop(Arc<FakeState>);

impl Desktop for FakeDesktop {
    fn register_hotkey(&self, spec: HotkeySpec) -> Result<(), WinBridgeError> {
        let combination = spec.to_string();
        if self.0.taken_hotkeys.lock().unwrap().contains(&combination) {
            return Err(WinBridgeError::HotkeyAlreadyRegistered);
        }
        *self.0.registered.lock().unwrap() = Some(combination);
        Ok(())
    }
    fn copy_text(&self) -> Arc<CopyText> {
        let state = Arc::clone(&self.0);
        Arc::new(move |text| {
            if state.clipboard_busy.load(Ordering::Relaxed) {
                return Err(WinBridgeError::LoopDisconnected);
            }
            state.clipboard.lock().unwrap().push(text.to_owned());
            Ok(())
        })
    }
    fn list_addresses(&self) -> Arc<ListAddresses> {
        let down = self.0.network_down.load(Ordering::Relaxed);
        Arc::new(move || {
            if down {
                Ok(Vec::new())
            } else {
                Ok(interfaces())
            }
        })
    }
    fn is_ready(&self, _: &Window) -> bool {
        true
    }
    fn apply_theme(&self, _: &Window, _: bool) {}
    fn present_popup(&self, window: &Window, _: bool) {
        window.show().unwrap();
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    }
    fn activate(&self, window: &Window) {
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    }
}

fn interfaces() -> Vec<LanInterface> {
    let interface = |name: &str, description: &str, ipv4: [u8; 4], kind| LanInterface {
        if_index: 1,
        name: name.into(),
        description: description.into(),
        ipv4: ipv4.into(),
        prefix_len: 24,
        metric: 25,
        has_default_gateway: kind == AdapterKind::LanWithGateway,
        kind,
    };
    vec![
        interface(
            "Wi-Fi",
            "Intel(R) Wi-Fi 6 AX201 160MHz",
            [192, 168, 1, 24],
            AdapterKind::LanWithGateway,
        ),
        interface(
            "vEthernet (WSL)",
            "Hyper-V Virtual Ethernet Adapter",
            [172, 28, 112, 1],
            AdapterKind::VirtualOrTunnel,
        ),
    ]
}

pub struct Harness {
    pub app: Rc<App>,
    pub desktop: Arc<FakeState>,
    pub directory: PathBuf,
}

impl Harness {
    pub fn new(name: &str) -> Self {
        Self::with(name, |_, _| {})
    }

    /// `prepare` chạy trước khi ứng dụng đọc cài đặt.
    pub fn with(name: &str, prepare: impl FnOnce(&Path, &FakeState)) -> Self {
        QUIT.store(false, Ordering::Release);
        let directory = std::env::temp_dir().join(format!("winkit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let desktop = Arc::new(FakeState::default());
        prepare(&directory, &desktop);
        let services = Services::start(
            vec![Arc::new(VietTextPlugin), Arc::new(Workshop)],
            Arc::new(|event| on_ui(move |app| app.query_event(event))),
        )
        .unwrap();
        let app = App::new(
            Box::new(FakeDesktop(Arc::clone(&desktop))),
            services,
            SettingsStore::new(&directory),
        )
        .unwrap();
        app.activate_saved_hotkey();
        Self {
            app,
            desktop,
            directory,
        }
    }

    pub fn popup(&self) -> &Window {
        self.app.popup().window()
    }

    pub fn main(&self) -> &Window {
        self.app.main_window().unwrap().window()
    }

    /// Gõ như người dùng, từng phím một.
    pub fn type_text(&self, text: &str) {
        for character in text.chars() {
            press(self.popup(), character);
        }
    }

    pub fn copied(&self) -> Vec<String> {
        self.desktop.clipboard.lock().unwrap().clone()
    }
}

/// Chạy nốt việc luồng nền đã gửi về trước khi thoát, để chúng không rơi sang ứng dụng sau.
fn drain_posted() {
    let queue = posted().1.lock().unwrap_or_else(|error| error.into_inner());
    while let Ok(task) = queue.try_recv() {
        task();
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.app.quit();
            wait_until("ứng dụng thoát", || QUIT.load(Ordering::Acquire));
            drain_posted();
        }
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

pub fn press(window: &Window, key: impl Into<char>) {
    let text = SharedString::from(key.into());
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
}

/// Giữ các phím bổ trợ, nhấn `key`, rồi thả ra.
pub fn chord(window: &Window, modifiers: &[Key], key: char) {
    let send = |text: char, pressed: bool| {
        let text = SharedString::from(text);
        window.dispatch_event(if pressed {
            WindowEvent::KeyPressed { text }
        } else {
            WindowEvent::KeyReleased { text }
        });
    };
    for modifier in modifiers {
        send((*modifier).into(), true);
    }
    send(key, true);
    send(key, false);
    for modifier in modifiers.iter().rev() {
        send((*modifier).into(), false);
    }
}

/// Đặt cửa sổ vào kích thước hợp lệ và vẽ vài lần để phần tử có điều kiện được tạo.
pub fn prepare_window(window: &Window, size: impl Fn() -> LogicalSize, scale: f32) {
    window.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: scale,
    });
    // Lần vẽ đầu tạo các phần tử có điều kiện; chỉ sau đó kích thước mới đúng.
    for _ in 0..3 {
        window.set_size(size());
        window.dispatch_event(WindowEvent::Resized { size: size() });
        // Ba lần vẽ phải xong trước khi popup tự đóng sau khi sao chép (1,2 giây).
        advance(Duration::from_millis(200));
        window.take_snapshot().unwrap();
    }
}

/// Vẽ cửa sổ và ghi thành PNG.
pub fn save_png(window: &Window, size: impl Fn() -> LogicalSize, scale: f32, path: &Path) {
    prepare_window(window, size, scale);
    let image = window.take_snapshot().unwrap();
    let file = File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, image.width(), image.height());
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(image.as_bytes()).unwrap();
}

/// Plugin chỉ có trong test: mọi kiểu kết quả hành động mà VietText không dùng tới.
struct Workshop;

const WORKSHOP_ITEMS: [(&str, &str, &str, &str); 5] = [
    (
        "trash",
        "Báo cáo quý 3.xlsx",
        "Tài liệu, 2,4 MB",
        "workshop.trash",
    ),
    (
        "scan",
        "Báo cáo chi phí",
        "Quét thư mục Tải xuống",
        "workshop.scan",
    ),
    ("fail", "Báo cáo cũ", "Ổ mạng Z:", "workshop.fail"),
    (
        "page",
        "Báo cáo dung lượng",
        "Mở Disk Radar",
        "workshop.page",
    ),
    (
        "lost",
        "Báo cáo tương lai",
        "Mở phần chưa có",
        "workshop.lost",
    ),
];

impl WinKitPlugin for Workshop {
    fn manifest(&self) -> &PluginManifest {
        &PluginManifest {
            id: "workshop",
            name: "Mẫu thử",
            version: "0.0.1",
            description: "Chỉ dùng khi kiểm thử giao diện",
        }
    }
    fn start(&self, _: &PluginContext) -> Result<(), PluginError> {
        Ok(())
    }
    fn stop(&self) {}
    fn commands(&self) -> Vec<Arc<dyn CommandProvider>> {
        vec![Arc::new(Workshop)]
    }
    fn actions(&self) -> Vec<Arc<dyn ActionHandler>> {
        WORKSHOP_ITEMS
            .iter()
            .map(|(_, _, _, id)| Arc::new(WorkshopAction(id)) as Arc<dyn ActionHandler>)
            .collect()
    }
}

impl CommandProvider for Workshop {
    fn id(&self) -> &'static str {
        "workshop.items"
    }
    fn query(&self, query: &Query, sink: &ResultSink, _: &CancellationToken) {
        if !query.raw.starts_with("báo cáo") {
            return;
        }
        for (index, (key, title, subtitle, action)) in WORKSHOP_ITEMS.into_iter().enumerate() {
            sink.push(CommandItem {
                key: format!("workshop.items:{key}"),
                provider_id: "workshop.items",
                title: title.into(),
                subtitle: Some(subtitle.into()),
                icon_key: "disk",
                score: 900 - index as u32,
                payload: None,
                default_action_id: Some(action),
            });
        }
    }
}

struct WorkshopAction(&'static str);

impl ActionHandler for WorkshopAction {
    fn id(&self) -> &'static str {
        self.0
    }
    fn describe(&self, payload: &ActionPayload) -> Option<ActionDescriptor> {
        let (label, icon_key, risk) = match self.0 {
            "workshop.trash" => ("Chuyển vào Thùng rác", "warning", ActionRisk::Destructive),
            "workshop.scan" => ("Quét", "refresh", ActionRisk::Safe),
            "workshop.fail" => ("Mở tệp", "disk", ActionRisk::Safe),
            "workshop.page" => ("Mở Disk Radar", "disk", ActionRisk::Safe),
            _ => ("Mở phần chưa có", "", ActionRisk::Safe),
        };
        matches!(payload, ActionPayload::Empty).then(|| ActionDescriptor {
            id: self.0,
            label: label.into(),
            subtitle: None,
            icon_key,
            risk,
        })
    }
    fn execute(&self, ctx: &PluginContext, _: ActionPayload) -> Result<ActionOutcome, ActionError> {
        match self.0 {
            "workshop.trash" => Ok(ActionOutcome::Done {
                message: Some("Đã chuyển vào Thùng rác".into()),
            }),
            "workshop.scan" => ctx
                .jobs()
                .spawn_async("Quét thư mục Tải xuống", |ctx| async move {
                    ctx.progress(JobProgress {
                        done: 45,
                        total: Some(100),
                        detail: None,
                    });
                    ctx.cancel_token().cancelled().await;
                    Err(JobError::Internal("đã hủy".into()))
                })
                .map(ActionOutcome::Started)
                .map_err(|error| ActionError::Internal(error.to_string())),
            "workshop.fail" => Err(ActionError::UserRecoverable {
                message: "Không mở được tệp vì ổ mạng Z: đang ngắt kết nối".into(),
                hint: Some("Kết nối lại ổ mạng rồi nhấn Enter lần nữa.".into()),
            }),
            "workshop.page" => Ok(ActionOutcome::Navigate {
                view: "disk-radar",
                payload: None,
            }),
            _ => Ok(ActionOutcome::Navigate {
                view: "chưa-có",
                payload: None,
            }),
        }
    }
}
