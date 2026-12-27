//! Các luồng chính chạy trên ứng dụng thật (cửa sổ vẽ vào bộ nhớ, Windows là bản giả).

mod support;

use std::sync::atomic::Ordering;
use std::time::Duration;

use slint::platform::{Key, WindowEvent};
use slint::{Global, LogicalSize, Model};
use support::{Harness, advance, chord, on_ui_thread, prepare_window, press, wait_until};
use winkit_app::pages::View;
use winkit_app::ui::{
    Hub, HubPhase, JobState, MainPage, NoticeKind, QuickHubView, SettingsView, Shell, Theme,
    ThemeMode,
};

fn hub(harness: &Harness) -> Hub<'_> {
    Hub::get(harness.app.popup())
}

fn settings(harness: &Harness) -> SettingsView<'_> {
    SettingsView::get(harness.app.main_window().unwrap())
}

fn wait_for_phase(harness: &Harness, phase: HubPhase) {
    wait_until(&format!("popup sang {phase:?}"), || {
        hub(harness).get_phase() == phase
    });
}

fn wait_for_notice(harness: &Harness) -> String {
    wait_until("thông báo trong popup", || {
        hub(harness).get_notice_shown()
    });
    hub(harness).get_notice_message().into()
}

#[test]
fn amount_is_read_copied_and_the_popup_closes() {
    on_ui_thread(|| {
        let harness = Harness::new("amount");
        harness.app.hotkey_pressed();
        assert!(harness.popup().is_visible());
        harness.type_text("1250000");
        wait_for_phase(&harness, HubPhase::Results);
        let row = hub(&harness).get_rows().row_data(0).unwrap();
        assert!(row.answer);
        assert_eq!(row.title, "Một triệu hai trăm năm mươi nghìn đồng");

        press(harness.popup(), Key::Return);
        assert!(wait_for_notice(&harness).starts_with("Đã sao chép"));
        assert_eq!(harness.copied().len(), 1);
        assert_eq!(
            harness.copied()[0].to_lowercase(),
            "một triệu hai trăm năm mươi nghìn đồng"
        );
        assert!(harness.popup().is_visible(), "còn thời gian để đọc");
        advance(Duration::from_millis(1300));
        assert!(!harness.popup().is_visible());
    });
}

#[test]
fn paste_preserves_line_breaks_through_conversion_and_copy() {
    on_ui_thread(|| {
        let harness = Harness::new("paste-lines");
        harness.app.open_popup(None);
        let input = "Tieáng Vieät coù daáu\nTieáng Vieät coù daáu";
        support::paste(harness.popup(), input);
        assert_eq!(harness.app.popup().invoke_query(), input);
        wait_for_phase(&harness, HubPhase::Results);
        press(harness.popup(), Key::Return);
        wait_for_notice(&harness);
        assert_eq!(harness.copied(), ["Tiếng Việt có dấu\nTiếng Việt có dấu"]);
    });
}

#[test]
fn tab_offers_manual_conversion_when_detection_is_inconclusive() {
    on_ui_thread(|| {
        let harness = Harness::new("manual-convert");
        harness.app.open_popup(Some("Vieät"));
        wait_for_phase(&harness, HubPhase::NoResults);
        press(harness.popup(), Key::Tab);
        assert_eq!(hub(&harness).get_phase(), HubPhase::Actions);
        let index = hub(&harness)
            .get_actions()
            .iter()
            .position(|row| row.title.contains("VNI"))
            .unwrap();
        hub(&harness).invoke_run_action(index as i32);
        wait_for_notice(&harness);
        assert_eq!(harness.copied(), ["Việt"]);
    });
}

#[test]
fn a_slow_copy_cannot_swallow_enter_for_the_next_query() {
    on_ui_thread(|| {
        let harness = Harness::new("slow-copy");
        let blocked = harness.desktop.clipboard.lock().unwrap();
        harness.app.open_popup(Some("1000"));
        wait_for_phase(&harness, HubPhase::Results);
        press(harness.popup(), Key::Return);
        harness.type_text("2000");
        assert_eq!(harness.app.popup().invoke_query(), "2000");
        wait_until("đọc số mới", || {
            hub(&harness)
                .get_rows()
                .row_data(0)
                .is_some_and(|row| row.title.starts_with("Hai"))
        });
        press(harness.popup(), Key::Return);
        drop(blocked);
        wait_for_notice(&harness);
        assert_eq!(harness.copied().len(), 2);
        assert!(harness.copied()[1].to_lowercase().starts_with("hai"));
    });
}

#[test]
fn typing_after_copy_keeps_the_popup_open() {
    on_ui_thread(|| {
        let harness = Harness::new("keep-open");
        harness.app.open_popup(None);
        harness.type_text("1000");
        wait_for_phase(&harness, HubPhase::Results);
        press(harness.popup(), Key::Return);
        wait_for_notice(&harness);
        harness.type_text("5");
        advance(Duration::from_secs(3));
        assert!(harness.popup().is_visible());
        assert!(!hub(&harness).get_notice_shown());
    });
}

#[test]
fn busy_clipboard_shows_an_error_and_keeps_the_popup() {
    on_ui_thread(|| {
        let harness = Harness::new("busy");
        harness
            .desktop
            .clipboard_busy
            .store(true, Ordering::Relaxed);
        harness.app.open_popup(None);
        harness.type_text("1000");
        wait_for_phase(&harness, HubPhase::Results);
        press(harness.popup(), Key::Return);
        assert!(wait_for_notice(&harness).contains("clipboard"));
        assert_eq!(hub(&harness).get_notice_kind(), NoticeKind::Error);
        assert!(!hub(&harness).get_notice_hint().is_empty());
        advance(Duration::from_secs(3));
        assert!(harness.popup().is_visible());
    });
}

#[test]
fn escape_closes_the_action_list_before_the_popup() {
    on_ui_thread(|| {
        let harness = Harness::new("escape");
        harness.app.open_popup(None);
        harness.type_text("1000");
        wait_for_phase(&harness, HubPhase::Results);
        press(harness.popup(), Key::Tab);
        assert_eq!(hub(&harness).get_phase(), HubPhase::Actions);
        press(harness.popup(), Key::Escape);
        assert_eq!(hub(&harness).get_phase(), HubPhase::Results);
        assert!(harness.popup().is_visible());
        press(harness.popup(), Key::Escape);
        assert!(!harness.popup().is_visible());
    });
}

#[test]
fn reopening_selects_the_old_text_so_typing_replaces_it() {
    on_ui_thread(|| {
        let harness = Harness::new("reopen");
        harness.app.hotkey_pressed();
        harness.type_text("1000");
        harness.app.hotkey_pressed();
        assert!(!harness.popup().is_visible());
        harness.app.hotkey_pressed();
        assert_eq!(harness.app.popup().invoke_query(), "1000");
        harness.type_text("7");
        assert_eq!(harness.app.popup().invoke_query(), "7");
    });
}

#[test]
fn popup_hides_when_another_window_becomes_active() {
    on_ui_thread(|| {
        let harness = Harness::new("focus");
        harness.app.open_popup(None);
        advance(Duration::from_millis(100));
        assert!(harness.popup().is_visible());
        harness
            .popup()
            .dispatch_event(WindowEvent::WindowActiveChanged(false));
        advance(Duration::from_millis(40));
        assert!(!harness.popup().is_visible());
    });
}

#[test]
fn nothing_found_is_only_said_once_the_search_is_over() {
    on_ui_thread(|| {
        let harness = Harness::new("nothing");
        harness.app.open_popup(None);
        assert_eq!(hub(&harness).get_phase(), HubPhase::Idle);
        harness.type_text("xyz");
        assert_eq!(hub(&harness).get_phase(), HubPhase::Searching);
        wait_for_phase(&harness, HubPhase::NoResults);
    });
}

#[test]
fn every_suggestion_gives_a_result() {
    on_ui_thread(|| {
        let harness = Harness::new("suggestions");
        harness.app.open_popup(None);
        let count = hub(&harness).get_suggestions().row_count();
        assert_eq!(count, 3);
        for index in 0..count {
            hub(&harness).invoke_choose_suggestion(index as i32);
            wait_for_phase(&harness, HubPhase::Results);
            wait_until("kết quả của gợi ý", || {
                hub(&harness)
                    .get_rows()
                    .row_data(0)
                    .is_some_and(|row| row.answer)
            });
            harness.app.popup().invoke_set_query("".into());
            hub(&harness).invoke_edited("".into());
            assert_eq!(hub(&harness).get_phase(), HubPhase::Idle);
        }
    });
}

#[test]
fn destructive_action_runs_only_after_an_explicit_yes() {
    on_ui_thread(|| {
        let harness = Harness::new("destructive");
        harness.app.open_popup(None);
        harness.type_text("báo cáo");
        wait_for_phase(&harness, HubPhase::Results);
        press(harness.popup(), Key::Return);
        assert_eq!(hub(&harness).get_phase(), HubPhase::Confirm);
        // Nhấn Enter hai lần liền chỉ dẫn tới "Hủy".
        press(harness.popup(), Key::Return);
        assert_eq!(hub(&harness).get_phase(), HubPhase::Results);
        assert!(!hub(&harness).get_notice_shown());

        press(harness.popup(), Key::Return);
        press(harness.popup(), Key::RightArrow);
        assert!(hub(&harness).get_confirm_accept());
        press(harness.popup(), Key::Return);
        assert_eq!(wait_for_notice(&harness), "Đã chuyển vào Thùng rác");
        assert!(harness.copied().is_empty(), "thông báo không phải để dán");
    });
}

#[test]
fn started_job_shows_progress_and_can_be_cancelled() {
    on_ui_thread(|| {
        let harness = Harness::new("job");
        harness.app.open_popup(None);
        harness.type_text("báo cáo");
        wait_for_phase(&harness, HubPhase::Results);
        press(harness.popup(), Key::DownArrow);
        press(harness.popup(), Key::Return);
        wait_until("tiến độ 45%", || {
            hub(&harness).get_job_running() && hub(&harness).get_job_detail() == "45%"
        });
        hub(&harness).invoke_cancel_job();
        let notice = wait_for_notice(&harness);
        assert_eq!(notice, "Quét thư mục Tải xuống: Đã hủy");
        assert!(!hub(&harness).get_job_shown());
    });
}

#[test]
fn plugin_error_and_unknown_page_are_explained() {
    on_ui_thread(|| {
        let harness = Harness::new("errors");
        harness.app.open_popup(None);
        harness.type_text("báo cáo");
        wait_until("đủ kết quả", || {
            hub(&harness).get_rows().row_count() == 5
        });
        hub(&harness).invoke_run_row(2);
        assert!(wait_for_notice(&harness).contains("Z:"));
        assert!(hub(&harness).get_notice_hint().contains("ổ mạng"));
        hub(&harness).invoke_run_row(4);
        assert!(wait_for_notice(&harness).contains("chưa có"));
        assert!(harness.popup().is_visible());
    });
}

#[test]
fn navigate_opens_the_page_in_the_main_window() {
    on_ui_thread(|| {
        let harness = Harness::new("navigate");
        harness.app.open_popup(None);
        harness.type_text("báo cáo");
        wait_until("đủ kết quả", || {
            hub(&harness).get_rows().row_count() == 5
        });
        hub(&harness).invoke_run_row(3);
        wait_until("cửa sổ chính", || harness.app.main_window().is_some());
        assert!(!harness.popup().is_visible());
        assert!(harness.main().is_visible());
        let shell = Shell::get(harness.app.main_window().unwrap());
        assert_eq!(shell.get_page(), MainPage::DiskRadar);
    });
}

#[test]
fn recording_a_new_hotkey_saves_it() {
    on_ui_thread(|| {
        let harness = Harness::new("record");
        harness.app.open_main(Some(View::Settings));
        settings(&harness).invoke_start_recording();
        // Ô ghi phím nhận tiêu điểm khi được dựng.
        prepare_window(harness.main(), || LogicalSize::new(960.0, 640.0), 1.0);
        chord(harness.main(), &[Key::Control, Key::Alt], 'j');
        assert!(!settings(&harness).get_recording());
        assert_eq!(
            settings(&harness).get_hotkey_notice_kind(),
            NoticeKind::Success
        );
        assert_eq!(
            harness.desktop.registered.lock().unwrap().as_deref(),
            Some("Ctrl+Alt+J")
        );
        let saved = std::fs::read_to_string(harness.directory.join("settings.json")).unwrap();
        assert!(saved.contains("Ctrl+Alt+J"), "{saved}");
    });
}

#[test]
fn hotkey_owned_by_another_app_keeps_the_old_one() {
    on_ui_thread(|| {
        let harness = Harness::with("conflict", |_, desktop| {
            desktop
                .taken_hotkeys
                .lock()
                .unwrap()
                .insert("Alt+Space".into());
        });
        harness.app.open_main(Some(View::Settings));
        settings(&harness).invoke_start_recording();
        settings(&harness).invoke_choose_hotkey(1);
        assert!(
            settings(&harness).get_recording(),
            "mời thử tổ hợp khác ngay"
        );
        assert_eq!(
            settings(&harness).get_hotkey_notice_kind(),
            NoticeKind::Error
        );
        assert!(
            settings(&harness)
                .get_hotkey_message()
                .contains("Alt + Space")
        );
        assert_eq!(
            harness.desktop.registered.lock().unwrap().as_deref(),
            Some("Ctrl+Alt+Space")
        );
        let keys: Vec<_> = settings(&harness).get_hotkey().iter().collect();
        assert_eq!(keys, ["Ctrl", "Alt", "Space"]);
    });
}

#[test]
fn app_still_works_when_the_saved_hotkey_is_taken() {
    on_ui_thread(|| {
        let harness = Harness::with("taken", |_, desktop| {
            desktop
                .taken_hotkeys
                .lock()
                .unwrap()
                .insert("Ctrl+Alt+Space".into());
        });
        harness.app.open_main(None);
        let main = harness.app.main_window().unwrap();
        assert!(!QuickHubView::get(main).get_hotkey_problem().is_empty());
        assert!(!settings(&harness).get_hotkey_active());
        QuickHubView::get(main).invoke_open_popup();
        assert!(harness.popup().is_visible());
        settings(&harness).invoke_choose_hotkey(3);
        assert!(QuickHubView::get(main).get_hotkey_problem().is_empty());
        assert!(settings(&harness).get_hotkey_active());
    });
}

#[test]
fn theme_choice_reaches_every_window_and_is_saved() {
    on_ui_thread(|| {
        let harness = Harness::new("theme");
        harness.app.open_main(Some(View::Settings));
        settings(&harness).invoke_choose_theme(ThemeMode::Dark);
        assert!(Theme::get(harness.app.popup()).get_dark());
        assert!(Theme::get(harness.app.main_window().unwrap()).get_dark());
        let saved = std::fs::read_to_string(harness.directory.join("settings.json")).unwrap();
        assert!(saved.contains("dark"), "{saved}");
    });
}

#[test]
fn addresses_load_with_the_page_and_can_be_copied() {
    on_ui_thread(|| {
        let harness = Harness::new("addresses");
        harness.app.open_main(Some(View::Settings));
        wait_until("địa chỉ LAN", || {
            settings(&harness).get_addresses().row_count() == 2
        });
        settings(&harness).invoke_copy_address(0);
        let shell = Shell::get(harness.app.main_window().unwrap());
        wait_until("thông báo đã sao chép", || shell.get_toast_shown());
        assert_eq!(harness.copied(), ["192.168.1.24"]);
        advance(Duration::from_secs(5));
        assert!(!shell.get_toast_shown());
    });
}

#[test]
fn demo_job_appears_in_settings_and_can_be_cancelled() {
    on_ui_thread(|| {
        let harness = Harness::new("demo");
        harness.app.open_main(Some(View::Settings));
        settings(&harness).invoke_start_demo_job();
        wait_until("tác vụ đang chạy", || {
            settings(&harness)
                .get_jobs()
                .iter()
                .any(|job| job.state == JobState::Running)
        });
        let job = settings(&harness).get_jobs().row_data(0).unwrap();
        settings(&harness).invoke_cancel_job(job.id);
        wait_until("tác vụ đã hủy", || {
            settings(&harness)
                .get_jobs()
                .iter()
                .any(|job| job.state == JobState::Cancelled)
        });
    });
}

#[test]
fn closing_the_main_window_keeps_the_app_running() {
    on_ui_thread(|| {
        let harness = Harness::new("close");
        harness.app.open_main(None);
        harness.main().dispatch_event(WindowEvent::CloseRequested);
        assert!(!harness.main().is_visible());
        harness.app.hotkey_pressed();
        assert!(harness.popup().is_visible());
    });
}

#[test]
fn damaged_settings_are_reported_once_the_window_opens() {
    on_ui_thread(|| {
        let harness = Harness::with("damaged", |directory, _| {
            std::fs::write(directory.join("settings.json"), "{hỏng").unwrap();
        });
        harness.app.open_main(None);
        let shell = Shell::get(harness.app.main_window().unwrap());
        assert!(shell.get_toast_shown());
        assert!(shell.get_toast_message().contains(".bak"));
    });
}
