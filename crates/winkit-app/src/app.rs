//! Bộ điều khiển: nối cửa sổ, trạng thái và dịch vụ nền. Mọi phương thức chạy trên luồng giao diện.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use slint::{
    CloseRequestResponse, ComponentHandle, Global, ModelRc, PlatformError, SharedString, Timer,
    TimerMode, VecModel,
};
use tokio::sync::broadcast::error::RecvError;
use winkit_core::{JobId, JobSnapshot, QueryEvent, QueryId};
use winkit_win::{HotkeySpec, LanInterface, WinBridgeError};

use crate::bridge;
use crate::desktop::{Desktop, settle_popup};
use crate::dispatch::{self, Failure, Finished};
use crate::hotkey::{self, HeldModifiers};
use crate::hub::{Command, Effect, Execution, HubState};
use crate::jobs::{self, JobBoard, JobPhase};
use crate::pages::settings::{self, HotkeyNotice, HotkeyRecorder};
use crate::pages::{View, quick_hub};
use crate::services::Services;
use crate::settings::{LoadStatus, Settings, SettingsStore};
use crate::ui::{
    AddressRow, Hub, HubExample, HubHint, HubPopup, HubRow, HubSuggestion, JobRow, MainWindow,
    NoticeKind, QuickHubView, SettingsView, Shell, Theme, Tray,
};

/// Popup tự đóng sau khi sao chép, đủ lâu để đọc thông báo.
const CLOSE_AFTER_COPY: Duration = Duration::from_millis(1200);
const TOAST_DURATION: Duration = Duration::from_secs(4);
const DEMO_STEP: Duration = Duration::from_millis(80);

thread_local! {
    static CURRENT: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
}

/// Chạy `run` trên luồng giao diện, gọi được từ luồng bất kỳ. Không làm gì nếu ứng dụng đã thoát.
pub fn on_ui(run: impl FnOnce(&Rc<App>) + Send + 'static) {
    let posted = slint::invoke_from_event_loop(move || {
        if let Some(app) = CURRENT.with_borrow(Weak::upgrade) {
            run(&app);
        }
    });
    if let Err(error) = posted {
        tracing::debug!(%error, "vòng lặp giao diện đã dừng");
    }
}

struct Notice {
    kind: NoticeKind,
    message: String,
    hint: String,
}

struct State {
    settings: Settings,
    hub: HubState,
    notice: Option<Notice>,
    /// Đang chờ một hành động chạy xong, để nhấn Enter liên tiếp không chạy hai lần.
    executing: Option<QueryId>,
    /// Xếp sau lần ghi clipboard cũ để lần ghi mới luôn hoàn tất sau cùng.
    pending: Option<Execution>,
    /// Tác vụ do popup khởi động và đang theo dõi.
    tracked_job: Option<JobId>,
    active_hotkey: Option<HotkeySpec>,
    /// Lý do phím gọi nhanh chưa hoạt động, để trống nếu đang hoạt động.
    hotkey_problem: String,
    recorder: HotkeyRecorder,
    jobs: JobBoard,
    addresses: Vec<LanInterface>,
    addresses_loaded: bool,
    addresses_loading: bool,
    addresses_problem: String,
    /// Lời nhắn hiện ở lần đầu mở cửa sổ chính.
    startup_message: Option<String>,
}

#[derive(Default)]
struct Models {
    hub_rows: Rc<VecModel<HubRow>>,
    hub_actions: Rc<VecModel<HubRow>>,
    hub_hints: Rc<VecModel<HubHint>>,
    jobs: Rc<VecModel<JobRow>>,
    addresses: Rc<VecModel<AddressRow>>,
}

pub struct App {
    desktop: Box<dyn Desktop>,
    store: SettingsStore,
    services: RefCell<Option<Services>>,
    state: RefCell<State>,
    models: Models,
    popup: HubPopup,
    main: OnceCell<MainWindow>,
    tray: OnceCell<Tray>,
    close_popup: Timer,
    hide_toast: Timer,
    quitting: Cell<bool>,
}

impl App {
    pub fn new(
        desktop: Box<dyn Desktop>,
        services: Services,
        store: SettingsStore,
    ) -> Result<Rc<Self>, PlatformError> {
        let (settings, status) = store.load();
        let startup_message = match &status {
            LoadStatus::Recovered { backup } => {
                let kept = backup.as_ref().and_then(|path| path.file_name());
                Some(match kept {
                    Some(name) => format!(
                        "Tệp cài đặt bị hỏng nên WinKit dùng lại mặc định. Bản cũ nằm ở {}.",
                        name.display()
                    ),
                    None => "Tệp cài đặt bị hỏng nên WinKit dùng lại mặc định.".to_owned(),
                })
            }
            LoadStatus::Unreadable => Some(
                "Chưa đọc được tệp cài đặt nên WinKit tạm dùng mặc định. Hãy thử mở lại WinKit."
                    .to_owned(),
            ),
            LoadStatus::FirstRun | LoadStatus::Loaded => None,
        };
        let app = Rc::new(Self {
            desktop,
            store,
            services: RefCell::new(Some(services)),
            state: RefCell::new(State {
                settings,
                hub: HubState::default(),
                notice: None,
                executing: None,
                pending: None,
                tracked_job: None,
                active_hotkey: None,
                hotkey_problem: String::new(),
                recorder: HotkeyRecorder::default(),
                jobs: JobBoard::default(),
                addresses: Vec::new(),
                addresses_loaded: false,
                addresses_loading: false,
                addresses_problem: String::new(),
                startup_message,
            }),
            models: Models::default(),
            popup: HubPopup::new()?,
            main: OnceCell::new(),
            tray: OnceCell::new(),
            close_popup: Timer::default(),
            hide_toast: Timer::default(),
            quitting: Cell::new(false),
        });
        CURRENT.set(Rc::downgrade(&app));
        if status == LoadStatus::FirstRun {
            app.save_settings();
        }
        app.connect_popup();
        app.watch_jobs();
        app.refresh_hub();
        Ok(app)
    }

    /// Đăng ký phím gọi nhanh đã lưu. Thất bại thì ứng dụng vẫn chạy và chỉ chỗ đổi phím.
    pub fn activate_saved_hotkey(self: &Rc<Self>) {
        let saved = self.state.borrow().settings.hotkey.clone();
        let result = hotkey::check(&saved).and_then(|spec| {
            self.desktop
                .register_hotkey(spec)
                .map_err(|error| hotkey::failure(&saved, &error))?;
            Ok(spec)
        });
        {
            let mut state = self.state.borrow_mut();
            match result {
                Ok(spec) => state.active_hotkey = Some(spec),
                Err(advice) => {
                    state.hotkey_problem = format!("{}.", advice.message);
                    state.recorder.problem(advice);
                }
            }
        }
        self.refresh_hotkey();
    }

    /// Chỉ gọi khi có khay hệ thống thật; công cụ chụp ảnh giao diện không gọi.
    pub fn show_tray(self: &Rc<Self>) -> Result<(), PlatformError> {
        let tray = Tray::new()?;
        tray.on_open_main(self.callback(|app| app.open_main(None)));
        tray.on_open_hub(self.callback(|app| app.open_popup(None)));
        tray.on_quit(self.callback(Self::quit));
        tray.show()?;
        let _ = self.tray.set(tray);
        self.refresh_hotkey();
        Ok(())
    }

    pub fn popup(&self) -> &HubPopup {
        &self.popup
    }

    pub fn main_window(&self) -> Option<&MainWindow> {
        self.main.get()
    }

    fn callback(self: &Rc<Self>, run: impl Fn(&Rc<Self>) + 'static) -> impl FnMut() + 'static {
        let app = Rc::downgrade(self);
        move || {
            if let Some(app) = app.upgrade() {
                run(&app);
            }
        }
    }

    fn callback_with<T: 'static>(
        self: &Rc<Self>,
        run: impl Fn(&Rc<Self>, T) + 'static,
    ) -> impl FnMut(T) + 'static {
        let app = Rc::downgrade(self);
        move |argument| {
            if let Some(app) = app.upgrade() {
                run(&app, argument);
            }
        }
    }

    // ---- Popup ----

    fn connect_popup(self: &Rc<Self>) {
        let hub = Hub::get(&self.popup);
        hub.set_rows(ModelRc::from(self.models.hub_rows.clone()));
        hub.set_actions(ModelRc::from(self.models.hub_actions.clone()));
        hub.set_hints(ModelRc::from(self.models.hub_hints.clone()));
        let suggestions: Vec<_> = quick_hub::examples()
            .into_iter()
            .map(|example| HubSuggestion {
                sample: example.input.into(),
                description: example.description.into(),
            })
            .collect();
        hub.set_suggestions(ModelRc::new(VecModel::from(suggestions)));

        hub.on_edited(self.callback_with(|app, text: SharedString| app.edited(&text)));
        hub.on_command(self.callback_with(|app, command| app.command(bridge::command(command))));
        hub.on_choose_suggestion(self.callback_with(|app, index: i32| {
            if let Some(example) = quick_hub::examples().get(index as usize) {
                app.popup.invoke_set_query(example.input.into());
                app.edited(example.input);
            }
        }));
        hub.on_run_row(self.callback_with(|app, index: i32| {
            app.hub_effect(|hub, catalog| hub.run_row(index as usize, catalog));
        }));
        hub.on_open_row_actions(self.callback_with(|app, index: i32| {
            app.hub_effect(|hub, catalog| hub.open_row_actions(index as usize, catalog));
        }));
        hub.on_run_action(self.callback_with(|app, index: i32| {
            app.hub_effect(|hub, _| hub.run_action(index as usize));
        }));
        hub.on_confirm(self.callback_with(|app, accept| {
            app.hub_effect(|hub, _| hub.confirm(accept));
        }));
        hub.on_cancel_job(self.callback(|app| {
            let id = app.state.borrow().tracked_job;
            if let Some(id) = id {
                app.cancel_job(id);
            }
        }));
        hub.on_focus_lost(self.callback(|app| {
            // Ẩn cửa sổ ngay trong sự kiện mất tiêu điểm sẽ gọi lồng vào winit.
            Timer::single_shot(Duration::ZERO, app.callback(Self::hide_popup));
        }));

        self.popup
            .window()
            .on_close_requested(self.close_handler(Self::hide_popup));
        self.popup.on_dark_changed(self.callback(|app| {
            let dark = app.popup.get_is_dark();
            app.desktop.apply_theme(app.popup.window(), dark);
        }));
        let theme = self.state.borrow().settings.theme;
        Theme::get(&self.popup).set_mode(bridge::theme_mode(theme));
    }

    fn close_handler(
        self: &Rc<Self>,
        run: impl Fn(&Rc<Self>) + 'static,
    ) -> impl FnMut() -> CloseRequestResponse + 'static {
        let mut run = self.callback(run);
        move || {
            run();
            CloseRequestResponse::HideWindow
        }
    }

    /// Phím gọi nhanh vừa được nhấn.
    pub fn hotkey_pressed(self: &Rc<Self>) {
        if self.state.borrow().recorder.is_recording() {
            // Người dùng ghi lại đúng phím đang dùng; Windows giao nó cho ta thay vì cho ô ghi.
            let current = self.state.borrow().active_hotkey;
            if let Some(spec) = current {
                self.change_hotkey(spec);
            }
        } else if self.popup.window().is_visible() {
            self.hide_popup();
        } else {
            self.open_popup(None);
        }
    }

    /// Hiện popup, có thể điền sẵn nội dung. Chữ đang có được bôi đen để gõ đè.
    pub fn open_popup(self: &Rc<Self>, prefill: Option<&str>) {
        if self.quitting.get() {
            return;
        }
        self.close_popup.stop();
        if let Some(text) = prefill {
            self.popup.invoke_set_query(text.into());
        }
        self.state.borrow_mut().notice = None;
        // Dữ liệu của plugin có thể đã đổi từ lần mở trước, nên tìm lại.
        let text = self.popup.invoke_query();
        self.search(&text);
        self.refresh_hub();
        self.desktop
            .present_popup(self.popup.window(), self.popup.get_is_dark());
        settle_popup(&self.popup);
        self.popup.invoke_prepare();
    }

    pub fn hide_popup(self: &Rc<Self>) {
        self.close_popup.stop();
        if !self.popup.window().is_visible() {
            return;
        }
        if let Err(error) = self.popup.hide() {
            tracing::warn!(%error, "không ẩn được popup");
        }
        {
            let mut state = self.state.borrow_mut();
            state.hub.suspend();
            state.pending = None;
        }
        if let Some(services) = self.services.borrow().as_ref() {
            services.cancel_query();
        }
    }

    fn edited(self: &Rc<Self>, text: &str) {
        self.close_popup.stop();
        self.state.borrow_mut().notice = None;
        self.search(text);
        self.refresh_hub();
    }

    fn search(&self, text: &str) {
        let services = self.services.borrow();
        let Some(services) = services.as_ref() else {
            return;
        };
        let mut state = self.state.borrow_mut();
        state.pending = None;
        state.hub.set_query(text, |text| services.submit(text));
        if text.trim().is_empty() {
            services.cancel_query();
        }
    }

    fn command(self: &Rc<Self>, command: Command) {
        self.hub_effect(|hub, catalog| hub.command(command, catalog));
    }

    pub fn query_event(self: &Rc<Self>, event: QueryEvent) {
        let effect = {
            let services = self.services.borrow();
            let Some(services) = services.as_ref() else {
                return;
            };
            let catalog = services.registry().as_ref();
            self.state.borrow_mut().hub.apply(event, catalog)
        };
        self.perform(effect);
    }

    /// Một thao tác của người dùng trong popup.
    fn hub_effect(
        self: &Rc<Self>,
        run: impl FnOnce(&mut HubState, &dyn crate::hub::ActionCatalog) -> Effect,
    ) {
        self.close_popup.stop();
        let effect = {
            let services = self.services.borrow();
            let Some(services) = services.as_ref() else {
                return;
            };
            let mut state = self.state.borrow_mut();
            state.notice = None;
            run(&mut state.hub, services.registry().as_ref())
        };
        self.perform(effect);
    }

    fn perform(self: &Rc<Self>, effect: Effect) {
        match effect {
            Effect::None => {}
            Effect::Execute(execution) => self.execute(execution),
            Effect::Hide => return self.hide_popup(),
            Effect::Explain(message) => self.set_notice(NoticeKind::Info, message, ""),
        }
        self.refresh_hub();
    }

    fn execute(self: &Rc<Self>, execution: Execution) {
        let services = self.services.borrow();
        let Some(services) = services.as_ref() else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            let Some(id) = state.hub.active_id() else {
                return;
            };
            if let Some(running) = state.executing {
                if running != id {
                    state.pending = Some(execution);
                }
                return;
            }
            state.executing = Some(id);
        }
        let registry = Arc::clone(services.registry());
        let context = services.context().clone();
        let copy = self.desktop.copy_text();
        services.handle().spawn_blocking(move || {
            let finished = dispatch::run(&registry, &context, execution, copy.as_ref());
            on_ui(move |app| app.finished(finished));
        });
    }

    fn finished(self: &Rc<Self>, finished: Finished) {
        let (current, pending) = {
            let mut state = self.state.borrow_mut();
            let id = state.executing.take();
            (id == state.hub.active_id(), state.pending.take())
        };
        if let Some(next) = pending {
            return self.execute(next);
        }
        if !current {
            return;
        }
        match finished {
            Finished::Copied => {
                self.set_notice(
                    NoticeKind::Success,
                    "Đã sao chép. Nhấn Ctrl + V để dán.",
                    "",
                );
                self.close_popup.start(
                    TimerMode::SingleShot,
                    CLOSE_AFTER_COPY,
                    self.callback(Self::hide_popup),
                );
            }
            Finished::Done(Some(message)) => self.set_notice(NoticeKind::Success, &message, ""),
            Finished::Done(None) => self.hide_popup(),
            Finished::Navigate { view, .. } => match View::from_id(view) {
                Some(view) => {
                    self.hide_popup();
                    self.open_main(Some(view));
                }
                None => self.set_notice(
                    NoticeKind::Info,
                    "Phần này chưa có trong phiên bản hiện tại",
                    "",
                ),
            },
            Finished::Started(id) => {
                self.state.borrow_mut().tracked_job = Some(id);
                // Tác vụ ngắn có thể đã xong trước khi ta biết mã của nó.
                self.tracked_job_changed();
            }
            Finished::Failed(Failure { message, hint }) => {
                self.set_notice(NoticeKind::Error, &message, &hint);
            }
        }
        self.refresh_hub();
    }

    /// Thông báo ở popup nếu nó đang mở, ngược lại ở cửa sổ chính.
    fn set_notice(self: &Rc<Self>, kind: NoticeKind, message: &str, hint: &str) {
        let main_visible = self
            .main
            .get()
            .is_some_and(|main| main.window().is_visible());
        if !self.popup.window().is_visible() && main_visible {
            let text = if hint.is_empty() {
                message.to_owned()
            } else {
                format!("{message}. {hint}")
            };
            self.toast(kind, &text);
            return;
        }
        self.state.borrow_mut().notice = Some(Notice {
            kind,
            message: message.to_owned(),
            hint: hint.to_owned(),
        });
    }

    fn refresh_hub(&self) {
        let state = self.state.borrow();
        let hub = Hub::get(&self.popup);
        bridge::sync_model(&self.models.hub_rows, bridge::hub_rows(&state.hub));
        let (actions, selected_action) = state.hub.actions();
        bridge::sync_model(&self.models.hub_actions, bridge::action_rows(actions));
        bridge::sync_model(
            &self.models.hub_hints,
            state
                .hub
                .hints()
                .into_iter()
                .map(bridge::hub_hint)
                .collect(),
        );
        hub.set_selected(state.hub.selected_index() as i32);
        hub.set_selected_action(selected_action as i32);
        hub.set_subject(bridge::hub_subject(&state.hub));
        if let Some((title, accept)) = state.hub.confirmation() {
            hub.set_confirm_title(title.into());
            hub.set_confirm_accept(accept);
        }
        hub.set_phase(bridge::phase(state.hub.phase()));

        hub.set_notice_shown(state.notice.is_some());
        if let Some(notice) = &state.notice {
            hub.set_notice_kind(notice.kind);
            hub.set_notice_message(notice.message.as_str().into());
            hub.set_notice_hint(notice.hint.as_str().into());
        }

        let job = state.tracked_job.and_then(|id| state.jobs.line(id));
        hub.set_job_shown(job.is_some());
        if let Some(job) = job {
            hub.set_job_running(job.phase.is_active());
            hub.set_job_label(job.label.into());
            hub.set_job_detail(job.detail.into());
            hub.set_job_progress(job.progress);
        }
    }

    // ---- Tác vụ nền ----

    fn watch_jobs(&self) {
        let services = self.services.borrow();
        let Some(services) = services.as_ref() else {
            return;
        };
        // Đăng ký trước rồi mới đọc kho, để không lọt cập nhật nào ở giữa.
        let mut updates = services.jobs().subscribe();
        let jobs = Arc::downgrade(services.jobs());
        services.handle().spawn(async move {
            let snapshots = || jobs.upgrade().map(|jobs| jobs.snapshots());
            let mut pending = snapshots();
            while let Some(batch) = pending {
                if !batch.is_empty() {
                    on_ui(move |app| app.jobs_changed(batch));
                }
                pending = match updates.recv().await {
                    Ok(snapshot) => Some(vec![snapshot]),
                    Err(RecvError::Lagged(_)) => snapshots(),
                    Err(RecvError::Closed) => None,
                };
            }
        });
    }

    fn jobs_changed(self: &Rc<Self>, snapshots: Vec<JobSnapshot>) {
        self.state.borrow_mut().jobs.resync(snapshots);
        self.tracked_job_changed();
        self.refresh_jobs();
    }

    /// Cập nhật dải tiến độ trong popup, và chuyển kết quả cuối thành thông báo.
    fn tracked_job_changed(self: &Rc<Self>) {
        let line = {
            let state = self.state.borrow();
            let Some(line) = state.tracked_job.and_then(|id| state.jobs.line(id)) else {
                return;
            };
            line
        };
        if !line.phase.is_active() {
            self.state.borrow_mut().tracked_job = None;
            let kind = match line.phase {
                JobPhase::Done => NoticeKind::Success,
                JobPhase::Failed => NoticeKind::Error,
                _ => NoticeKind::Info,
            };
            self.set_notice(kind, &format!("{}: {}", line.label, line.detail), "");
        }
        self.refresh_hub();
    }

    fn cancel_job(&self, id: JobId) {
        if let Some(services) = self.services.borrow().as_ref() {
            services.jobs().cancel(id);
        }
    }

    fn refresh_jobs(&self) {
        let Some(main) = self.main.get().filter(|main| main.window().is_visible()) else {
            return;
        };
        let state = self.state.borrow();
        let rows = state.jobs.lines().into_iter().map(bridge::job_row);
        bridge::sync_model(&self.models.jobs, rows.collect());
        if bridge::view(Shell::get(main).get_page()) == View::Settings
            && let Some(services) = self.services.borrow().as_ref()
        {
            for (id, rev) in state.jobs.finished() {
                services.jobs().ack_terminal(id, rev);
            }
        }
    }

    // ---- Cửa sổ chính ----

    /// Hiện cửa sổ chính, ở `view` nếu có, ngược lại ở trang đang xem.
    pub fn open_main(self: &Rc<Self>, view: Option<View>) {
        if self.quitting.get() {
            return;
        }
        let created = self.main.get().is_none();
        if created {
            // Tạo trễ để bản chạy ẩn không tốn bộ nhớ cho cửa sổ chưa dùng tới.
            match MainWindow::new() {
                Ok(main) => {
                    self.connect_main(&main);
                    let _ = self.main.set(main);
                    self.refresh_hotkey();
                }
                Err(error) => {
                    tracing::error!(%error, "không tạo được cửa sổ chính");
                    return;
                }
            }
        }
        if let Some(view) = view {
            self.navigate(view);
        }
        self.present_main(0);
    }

    /// Chờ hệ điều hành tạo cửa sổ rồi mới hiện, để thanh tiêu đề có đúng màu ngay từ đầu.
    fn present_main(self: &Rc<Self>, attempt: u32) {
        const MAX_ATTEMPTS: u32 = 50;
        let Some(main) = self.main.get() else { return };
        if !self.desktop.is_ready(main.window()) && attempt < MAX_ATTEMPTS {
            Timer::single_shot(
                Duration::from_millis(10),
                self.callback(move |app| app.present_main(attempt + 1)),
            );
            return;
        }
        self.desktop.apply_theme(main.window(), main.get_is_dark());
        if let Err(error) = main.show() {
            tracing::error!(%error, "không hiện được cửa sổ chính");
            return;
        }
        self.desktop.activate(main.window());
        self.refresh_jobs();
        let message = self.state.borrow_mut().startup_message.take();
        if let Some(message) = message {
            self.toast(NoticeKind::Warning, &message);
        }
    }

    fn connect_main(self: &Rc<Self>, main: &MainWindow) {
        Theme::get(main).set_mode(bridge::theme_mode(self.state.borrow().settings.theme));
        main.on_dark_changed(self.callback(|app| {
            if let Some(main) = app.main.get() {
                app.desktop.apply_theme(main.window(), main.get_is_dark());
            }
        }));
        main.window()
            .on_close_requested(self.close_handler(|app| app.stop_recording()));

        let shell = Shell::get(main);
        shell.set_version(env!("CARGO_PKG_VERSION").into());
        shell.on_navigate(self.callback_with(|app, page| app.navigate(bridge::view(page))));

        let hub_page = QuickHubView::get(main);
        let examples: Vec<_> = quick_hub::examples()
            .into_iter()
            .map(|example| HubExample {
                input: example.input.into(),
                output: example.output.into(),
            })
            .collect();
        hub_page.set_examples(ModelRc::new(VecModel::from(examples)));
        hub_page.on_open_popup(self.callback(|app| app.open_popup(None)));
        hub_page.on_change_hotkey(self.callback(|app| {
            app.navigate(View::Settings);
            app.start_recording();
        }));
        hub_page.on_try_example(self.callback_with(|app, index: i32| {
            if let Some(example) = quick_hub::examples().get(index as usize) {
                app.open_popup(Some(example.input));
            }
        }));

        let page = SettingsView::get(main);
        page.set_theme(bridge::theme_mode(self.state.borrow().settings.theme));
        page.set_jobs(ModelRc::from(self.models.jobs.clone()));
        page.set_addresses(ModelRc::from(self.models.addresses.clone()));
        page.set_hotkey_choices(strings(hotkey::CHOICES.map(hotkey::display)));
        if let Some(services) = self.services.borrow().as_ref() {
            let plugins: Vec<_> = services
                .registry()
                .manifests()
                .iter()
                .map(bridge::plugin_row)
                .collect();
            page.set_plugins(ModelRc::new(VecModel::from(plugins)));
        }
        page.on_start_recording(self.callback(Self::start_recording));
        page.on_cancel_recording(self.callback(|app| app.stop_recording()));
        page.on_recorder_lost_focus(self.callback(|app| {
            app.state.borrow_mut().recorder.focus_lost();
            app.refresh_hotkey();
        }));
        let app = Rc::downgrade(self);
        page.on_recorded_key(move |text, control, alt, shift, meta, pressed| {
            if let Some(app) = app.upgrade() {
                let held = HeldModifiers {
                    control,
                    alt,
                    shift,
                    meta,
                };
                app.recorded_key(&text, held, pressed);
            }
        });
        page.on_choose_hotkey(self.callback_with(|app, index: i32| {
            let choice = hotkey::CHOICES.get(index as usize).copied();
            if let Some(Ok(spec)) = choice.map(hotkey::check) {
                app.change_hotkey(spec);
            }
        }));
        page.on_choose_theme(self.callback_with(|app, mode| {
            app.state.borrow_mut().settings.theme = bridge::theme_preference(mode);
            Theme::get(&app.popup).set_mode(mode);
            if let Some(main) = app.main.get() {
                Theme::get(main).set_mode(mode);
                SettingsView::get(main).set_theme(mode);
            }
            app.save_settings();
        }));
        page.on_refresh_addresses(self.callback(Self::load_addresses));
        page.on_copy_address(self.callback_with(|app, index: i32| {
            app.copy_address(index as usize);
        }));
        page.on_start_demo_job(self.callback(Self::start_demo_job));
        page.on_cancel_job(self.callback_with(|app, id: SharedString| {
            if let Ok(id) = id.parse() {
                app.cancel_job(JobId(id));
            }
        }));
    }

    fn navigate(self: &Rc<Self>, view: View) {
        let Some(main) = self.main.get() else { return };
        self.stop_recording();
        Shell::get(main).set_page(bridge::page(view));
        if view == View::Settings {
            self.refresh_jobs();
            let load = {
                let state = self.state.borrow();
                !state.addresses_loaded && !state.addresses_loading
            };
            if load {
                self.load_addresses();
            }
        }
    }

    fn toast(self: &Rc<Self>, kind: NoticeKind, message: &str) {
        let Some(main) = self.main.get() else { return };
        let shell = Shell::get(main);
        shell.set_toast_kind(kind);
        shell.set_toast_message(message.into());
        shell.set_toast_shown(true);
        self.hide_toast.start(
            TimerMode::SingleShot,
            TOAST_DURATION,
            self.callback(|app| {
                if let Some(main) = app.main.get() {
                    Shell::get(main).set_toast_shown(false);
                }
            }),
        );
    }

    fn save_settings(self: &Rc<Self>) {
        let saved = self.store.save(&self.state.borrow().settings);
        if let Err(error) = saved {
            tracing::error!(%error, "không lưu được cài đặt");
            self.toast(
                NoticeKind::Error,
                "Thay đổi chỉ có tác dụng đến khi thoát, vì WinKit không ghi được tệp cài đặt.",
            );
        }
    }

    // ---- Phím gọi nhanh ----

    fn start_recording(self: &Rc<Self>) {
        self.state.borrow_mut().recorder.start();
        self.refresh_hotkey();
    }

    fn stop_recording(&self) {
        let recording = self.state.borrow().recorder.is_recording();
        if recording {
            self.state.borrow_mut().recorder.cancel();
            self.refresh_hotkey();
        }
    }

    fn recorded_key(self: &Rc<Self>, text: &str, held: HeldModifiers, pressed: bool) {
        let complete = self.state.borrow_mut().recorder.key(text, held, pressed);
        match complete {
            Some(spec) => self.change_hotkey(spec),
            None => self.refresh_hotkey(),
        }
    }

    fn change_hotkey(self: &Rc<Self>, spec: HotkeySpec) {
        let combination = spec.to_string();
        let result = self.desktop.register_hotkey(spec);
        let changed = result.is_ok();
        {
            let mut state = self.state.borrow_mut();
            if changed {
                state.active_hotkey = Some(spec);
                state.hotkey_problem.clear();
                state.settings.hotkey.clone_from(&combination);
            }
            state.recorder.registered(
                &combination,
                result.map_err(|error| hotkey::failure(&combination, &error)),
            );
        }
        if changed {
            self.save_settings();
        }
        self.refresh_hotkey();
    }

    fn refresh_hotkey(&self) {
        let state = self.state.borrow();
        let combination = state
            .active_hotkey
            .map_or_else(|| state.settings.hotkey.clone(), |spec| spec.to_string());
        let active = state.active_hotkey.is_some();
        if let Some(tray) = self.tray.get() {
            tray.set_hotkey(hotkey::display(&combination).into());
            tray.set_hotkey_active(active);
        }
        let Some(main) = self.main.get() else { return };
        let keys = strings(hotkey::key_names(&combination));
        let hub_page = QuickHubView::get(main);
        hub_page.set_hotkey(keys.clone());
        hub_page.set_hotkey_problem(state.hotkey_problem.as_str().into());

        let page = SettingsView::get(main);
        page.set_hotkey(keys);
        page.set_hotkey_active(active);
        page.set_recording_keys(strings(state.recorder.holding().iter().copied()));
        page.set_recording(state.recorder.is_recording());
        let (kind, message, hint) = match state.recorder.notice() {
            None => (NoticeKind::Info, "", ""),
            Some(HotkeyNotice::Changed(message)) => (NoticeKind::Success, message.as_str(), ""),
            Some(HotkeyNotice::Problem(advice)) => (
                NoticeKind::Error,
                advice.message.as_str(),
                advice.hint.as_str(),
            ),
        };
        page.set_hotkey_notice_kind(kind);
        page.set_hotkey_message(message.into());
        page.set_hotkey_hint(hint.into());
    }

    // ---- Địa chỉ LAN và tác vụ mẫu ----

    fn load_addresses(self: &Rc<Self>) {
        let services = self.services.borrow();
        let Some(services) = services.as_ref() else {
            return;
        };
        self.state.borrow_mut().addresses_loading = true;
        self.refresh_addresses();
        let list = self.desktop.list_addresses();
        services.handle().spawn_blocking(move || {
            let result = list();
            on_ui(move |app| app.addresses_loaded(result));
        });
    }

    fn addresses_loaded(&self, result: Result<Vec<LanInterface>, WinBridgeError>) {
        {
            let mut state = self.state.borrow_mut();
            state.addresses_loading = false;
            state.addresses_loaded = true;
            state.addresses_problem.clear();
            match result {
                Ok(addresses) => state.addresses = addresses,
                Err(error) => {
                    tracing::warn!(%error, "không liệt kê được card mạng");
                    state.addresses.clear();
                    state.addresses_problem = "Chưa đọc được địa chỉ mạng của máy này".to_owned();
                }
            }
        }
        self.refresh_addresses();
    }

    fn refresh_addresses(&self) {
        let Some(main) = self.main.get() else { return };
        let state = self.state.borrow();
        let rows = settings::addresses(&state.addresses).into_iter();
        bridge::sync_model(
            &self.models.addresses,
            rows.map(bridge::address_row).collect(),
        );
        let page = SettingsView::get(main);
        page.set_addresses_loading(state.addresses_loading);
        page.set_addresses_problem(state.addresses_problem.as_str().into());
    }

    fn copy_address(self: &Rc<Self>, index: usize) {
        let address = self.state.borrow().addresses.get(index).map(|a| a.ipv4);
        let services = self.services.borrow();
        let (Some(address), Some(services)) = (address, services.as_ref()) else {
            return;
        };
        let copy = self.desktop.copy_text();
        services.handle().spawn_blocking(move || {
            let result = copy(&address.to_string());
            on_ui(move |app| match result {
                Ok(()) => app.toast(NoticeKind::Success, &format!("Đã sao chép {address}")),
                Err(error) => {
                    let failure = dispatch::clipboard_failure(&error);
                    app.toast(
                        NoticeKind::Error,
                        &format!("{}. {}", failure.message, failure.hint),
                    );
                }
            });
        });
    }

    fn start_demo_job(self: &Rc<Self>) {
        let started = match self.services.borrow().as_ref() {
            Some(services) => jobs::start_demo(services.jobs(), DEMO_STEP),
            None => return,
        };
        if let Err(error) = started {
            tracing::warn!(%error, "không chạy được tác vụ mẫu");
            self.toast(
                NoticeKind::Error,
                "Đang có quá nhiều tác vụ. Hãy đợi bớt rồi chạy lại.",
            );
        }
    }

    // ---- Thoát ----

    /// Ẩn mọi cửa sổ ngay, rồi dừng dịch vụ nền ở luồng riêng trước khi kết thúc.
    pub fn quit(self: &Rc<Self>) {
        if self.quitting.replace(true) {
            return;
        }
        self.hide_popup();
        if let Some(main) = self.main.get() {
            let _ = main.hide();
        }
        if let Some(tray) = self.tray.get() {
            let _ = tray.hide();
        }
        let services = self.services.borrow_mut().take();
        let stop = move || {
            if let Some(services) = services {
                services.shutdown();
            }
            if let Err(error) = slint::quit_event_loop() {
                tracing::error!(%error, "không dừng được vòng lặp giao diện");
            }
        };
        let spawned = std::thread::Builder::new()
            .name("winkit-shutdown".into())
            .spawn(stop);
        if let Err(error) = spawned {
            tracing::error!(%error, "không tạo được luồng thoát");
            let _ = slint::quit_event_loop();
        }
    }
}

fn strings<T: Into<SharedString>>(values: impl IntoIterator<Item = T>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from_iter(values.into_iter().map(Into::into)))
}
