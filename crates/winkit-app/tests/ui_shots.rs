//! Chụp mọi màn hình của ứng dụng thật thành PNG để xem lại giao diện bằng mắt:
//!
//! ```text
//! cargo test -p winkit-app --test ui_shots -- --ignored
//! ```
//!
//! Không mở cửa sổ nào trên màn hình. Ảnh nằm ở `.tmp/shots`, hoặc ở `WINKIT_SHOTS_DIR` nếu đặt.

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use slint::platform::{Key, WindowEvent};
use slint::{Global, LogicalPosition, LogicalSize, Model};
use support::{Harness, on_ui_thread, press, save_png, wait_until};
use winkit_app::pages::View;
use winkit_app::ui::{Hub, HubPhase, SettingsView, Shell, ThemeMode};

const POPUP_WIDTH: f32 = 680.0;
const MAIN: LogicalSize = LogicalSize {
    width: 960.0,
    height: 640.0,
};
const SMALLEST: LogicalSize = LogicalSize {
    width: 760.0,
    height: 520.0,
};

#[test]
#[ignore = "công cụ chụp giao diện, chạy khi cần xem lại"]
fn render_every_screen() {
    let directory = std::env::var_os("WINKIT_SHOTS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/shots"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&directory).unwrap();
    on_ui_thread(move || {
        for theme in [ThemeMode::Light, ThemeMode::Dark] {
            for scale in [1.0, 1.5] {
                let shots = Shots {
                    directory: directory.clone(),
                    theme,
                    scale,
                };
                shots.popup();
                shots.main_window();
                shots.hotkey_problems();
            }
        }
    });
}

struct Shots {
    directory: PathBuf,
    theme: ThemeMode,
    scale: f32,
}

impl Shots {
    fn harness(&self) -> Harness {
        self.harness_without_hotkeys(&[])
    }

    fn harness_without_hotkeys(&self, taken: &[&str]) -> Harness {
        let theme = match self.theme {
            ThemeMode::Dark => "dark",
            _ => "light",
        };
        Harness::with("shots", |directory, desktop| {
            let taken = taken.iter().map(|combination| (*combination).to_owned());
            desktop.taken_hotkeys.lock().unwrap().extend(taken);
            std::fs::write(
                directory.join("settings.json"),
                format!(r#"{{"hotkey":"Ctrl+Alt+Space","theme":"{theme}"}}"#),
            )
            .unwrap();
        })
    }

    fn path(&self, name: &str) -> PathBuf {
        let theme = if self.theme == ThemeMode::Dark {
            "dark"
        } else {
            "light"
        };
        self.directory
            .join(format!("{name}-{theme}-{}.png", self.scale))
    }

    fn popup_shot(&self, harness: &Harness, name: &str) {
        let popup = harness.app.popup();
        let size = || LogicalSize::new(POPUP_WIDTH, popup.invoke_wanted_height());
        save_png(harness.popup(), size, self.scale, &self.path(name));
    }

    fn main_shot(&self, harness: &Harness, name: &str, size: LogicalSize) {
        save_png(harness.main(), || size, self.scale, &self.path(name));
    }

    fn popup(&self) {
        let harness = self.harness();
        let hub = Hub::get(harness.app.popup());
        let search = |text: &str| {
            harness.app.popup().invoke_set_query("".into());
            hub.invoke_edited("".into());
            harness.type_text(text);
            wait_until("tìm xong", || {
                matches!(hub.get_phase(), HubPhase::Results | HubPhase::NoResults)
            });
        };
        harness.app.open_popup(None);
        self.popup_shot(&harness, "popup-empty");

        search("1250000");
        self.popup_shot(&harness, "popup-amount");
        press(harness.popup(), Key::Tab);
        self.popup_shot(&harness, "popup-actions");
        press(harness.popup(), Key::Escape);
        press(harness.popup(), Key::Return);
        wait_until("đã sao chép", || hub.get_notice_shown());
        self.popup_shot(&harness, "popup-copied");
        assert!(
            harness.popup().is_visible(),
            "popup đã đóng trước khi chụp xong"
        );

        search("999999999999999");
        self.popup_shot(&harness, "popup-long-amount");
        search("Tieáng Vieät coù daáu");
        self.popup_shot(&harness, "popup-vni");
        support::paste(harness.popup(), "\nTieáng Vieät coù daáu");
        wait_until("chuyển mã hai dòng", || {
            hub.get_rows()
                .row_data(0)
                .is_some_and(|row| row.title.matches("Tiếng Việt").count() == 2)
        });
        self.popup_shot(&harness, "popup-vni-lines");
        search("họp thứ hai");
        self.popup_shot(&harness, "popup-no-results");

        search("báo cáo");
        wait_until("đủ kết quả", || hub.get_rows().row_count() == 5);
        press(harness.popup(), Key::DownArrow);
        self.popup_shot(&harness, "popup-list");
        hub.invoke_run_row(0);
        self.popup_shot(&harness, "popup-confirm");
        press(harness.popup(), Key::Escape);
        hub.invoke_run_row(1);
        wait_until("tác vụ chạy", || hub.get_job_detail() == "45%");
        self.popup_shot(&harness, "popup-job");
        hub.invoke_cancel_job();
        wait_until("tác vụ dừng", || !hub.get_job_shown());
        hub.invoke_run_row(2);
        wait_until("lỗi", || hub.get_notice_message().contains("Z:"));
        self.popup_shot(&harness, "popup-error");
    }

    fn main_window(&self) {
        let harness = self.harness();
        harness.app.open_main(Some(View::QuickHub));
        self.main_shot(&harness, "main-quick-hub", MAIN);
        self.main_shot(&harness, "main-quick-hub-small", SMALLEST);
        harness.app.open_main(Some(View::DiskRadar));
        self.main_shot(&harness, "main-disk-radar", MAIN);
        self.main_shot(&harness, "main-disk-radar-small", SMALLEST);
        harness.app.open_main(Some(View::LanDrop));
        self.main_shot(&harness, "main-lan-drop", MAIN);
        self.main_shot(&harness, "main-lan-drop-small", SMALLEST);

        harness.app.open_main(Some(View::Settings));
        let page = SettingsView::get(harness.app.main_window().unwrap());
        wait_until("địa chỉ LAN", || page.get_addresses().row_count() == 2);
        self.main_shot(&harness, "main-settings", MAIN);
        self.main_shot(&harness, "main-settings-small", SMALLEST);
        page.invoke_start_demo_job();
        wait_until("tác vụ chạy", || {
            page.get_jobs().iter().any(|job| job.progress > 0.02)
        });
        page.invoke_copy_address(0);
        let shell = Shell::get(harness.app.main_window().unwrap());
        wait_until("thông báo", || shell.get_toast_shown());
        harness.main().dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(500.0, 300.0),
            delta_x: 0.0,
            delta_y: -2000.0,
        });
        self.main_shot(&harness, "main-settings-end", MAIN);
    }

    fn hotkey_problems(&self) {
        let harness = self.harness_without_hotkeys(&["Alt+Space", "Ctrl+Alt+Space"]);
        harness.app.open_main(Some(View::QuickHub));
        self.main_shot(&harness, "main-quick-hub-problem", MAIN);

        harness.desktop.network_down.store(true, Ordering::Relaxed);
        harness.app.open_main(Some(View::Settings));
        let page = SettingsView::get(harness.app.main_window().unwrap());
        page.invoke_start_recording();
        self.main_shot(&harness, "main-settings-recording", MAIN);
        page.invoke_choose_hotkey(1);
        self.main_shot(&harness, "main-settings-conflict", MAIN);
    }
}
