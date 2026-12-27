#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(clippy::unwrap_used, clippy::expect_used)]

use std::error::Error;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use winkit_app::app::{App, on_ui};
use winkit_app::desktop::WindowsDesktop;
use winkit_app::services::Services;
use winkit_app::settings::{DATA_DIR_VARIABLE, SettingsStore, data_directory};
use winkit_plugins::VietTextPlugin;
use winkit_win::{HotkeyEvent, SingleInstance};

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "WinKit dừng vì lỗi");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let hidden = std::env::args_os().any(|argument| argument == "--hidden");
    let custom_directory = std::env::var_os(DATA_DIR_VARIABLE).map(PathBuf::from);
    let directory = data_directory(
        custom_directory.clone(),
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
    )
    .ok_or("không xác định được thư mục dữ liệu")?;

    let _instance = match SingleInstance::acquire(&instance_name(custom_directory), || {
        on_ui(|app| app.open_main(None));
    }) {
        Ok(Some(instance)) => Some(instance),
        Ok(None) => return Ok(()),
        Err(error) => {
            tracing::warn!(%error, "không kiểm tra được bản đang chạy");
            None
        }
    };

    let services = Services::start(
        vec![Arc::new(VietTextPlugin)],
        Arc::new(|event| on_ui(move |app| app.query_event(event))),
    )?;
    let (desktop, hotkeys) = WindowsDesktop::new()?;
    let app = App::new(Box::new(desktop), services, SettingsStore::new(&directory))?;
    forward_hotkeys(hotkeys)?;
    app.show_tray()?;
    // Chờ vòng lặp chạy rồi mới đăng ký phím và hiện cửa sổ, vì cả hai cần cửa sổ hệ thống.
    on_ui(move |app| {
        app.activate_saved_hotkey();
        if !hidden {
            app.open_main(None);
        }
    });
    slint::run_event_loop_until_quit()?;
    Ok(())
}

/// Bản chạy với thư mục dữ liệu riêng không được coi là trùng với bản thường.
fn instance_name(custom_directory: Option<PathBuf>) -> String {
    match custom_directory {
        Some(directory) => {
            let mut hasher = DefaultHasher::new();
            directory.hash(&mut hasher);
            format!("WinKit-{:016x}", hasher.finish())
        }
        None => "WinKit".to_owned(),
    }
}

/// Luồng này tự kết thúc khi `HotkeyManager` bị hủy và kênh đóng lại.
fn forward_hotkeys(events: Receiver<HotkeyEvent>) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("winkit-hotkey".into())
        .spawn(move || {
            for event in events {
                if let HotkeyEvent::Pressed { .. } = event {
                    on_ui(|app| app.hotkey_pressed());
                }
            }
        })?;
    Ok(())
}
