//! Cài đặt người dùng trong `settings.json`.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+Space";
/// Đổi thư mục dữ liệu, dùng cho kiểm thử và bản chạy thử song song.
pub const DATA_DIR_VARIABLE: &str = "WINKIT_DATA_DIR";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hotkey: String,
    pub theme: ThemePreference,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: DEFAULT_HOTKEY.to_owned(),
            theme: ThemePreference::System,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoadStatus {
    /// Chưa có tệp cài đặt.
    FirstRun,
    Loaded,
    /// Tệp hỏng: dùng mặc định và giữ bản hỏng tại `backup` (nếu đổi tên được).
    Recovered {
        backup: Option<PathBuf>,
    },
    /// Có tệp nhưng không đọc được, ví dụ đang bị khóa. Tệp cũ được để nguyên.
    Unreadable,
}

#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(directory: &Path) -> Self {
        Self {
            path: directory.join("settings.json"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> (Settings, LoadStatus) {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return (Settings::default(), LoadStatus::FirstRun);
            }
            Err(error) => {
                tracing::warn!(%error, "không đọc được tệp cài đặt");
                return (Settings::default(), LoadStatus::Unreadable);
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(settings) => (settings, LoadStatus::Loaded),
            Err(error) => {
                tracing::warn!(%error, "tệp cài đặt hỏng, dùng mặc định");
                let backup = self.path.with_extension("json.bak");
                let kept = fs::rename(&self.path, &backup).is_ok();
                (
                    Settings::default(),
                    LoadStatus::Recovered {
                        backup: kept.then_some(backup),
                    },
                )
            }
        }
    }

    /// Ghi ra tệp tạm cùng thư mục rồi đổi tên, để mất điện giữa chừng không làm hỏng bản cũ.
    pub fn save(&self, settings: &Settings) -> io::Result<()> {
        if let Some(directory) = self.path.parent() {
            fs::create_dir_all(directory)?;
        }
        let temporary = self.path.with_extension("json.tmp");
        let mut json = serde_json::to_vec_pretty(settings)?;
        json.push(b'\n');
        let written = File::create(&temporary)
            .and_then(|mut file| {
                file.write_all(&json)?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&temporary, &self.path));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written
    }
}

/// Thư mục dữ liệu: `override_directory` nếu có, ngược lại `%LOCALAPPDATA%\WinKit`.
pub fn data_directory(
    override_directory: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
) -> Option<PathBuf> {
    override_directory
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| {
            local_app_data
                .filter(|path| !path.as_os_str().is_empty())
                .map(|path| path.join("WinKit"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn missing_file_means_first_run_with_defaults() {
        let dir = TempDir::new("settings-first-run");
        let (settings, status) = SettingsStore::new(dir.path()).load();
        assert_eq!(status, LoadStatus::FirstRun);
        assert_eq!(settings.hotkey, "Ctrl+Alt+Space");
        assert_eq!(settings.theme, ThemePreference::System);
    }

    #[test]
    fn saved_settings_come_back_and_replace_the_old_file() {
        let dir = TempDir::new("settings-round-trip");
        let store = SettingsStore::new(&dir.path().join("chưa có"));
        store.save(&Settings::default()).unwrap();
        let changed = Settings {
            hotkey: "Alt+Space".into(),
            theme: ThemePreference::Dark,
        };
        store.save(&changed).unwrap();
        assert_eq!(store.load(), (changed, LoadStatus::Loaded));
        let names: Vec<_> = fs::read_dir(store.path().parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["settings.json"], "không được để lại tệp tạm");
    }

    #[test]
    fn corrupt_file_is_kept_as_bak() {
        let dir = TempDir::new("settings-corrupt");
        let store = SettingsStore::new(dir.path());
        fs::write(store.path(), b"{\"hotkey\": \"Ctrl+").unwrap();
        let (settings, status) = store.load();
        assert_eq!(settings, Settings::default());
        let backup = dir.path().join("settings.json.bak");
        assert_eq!(
            status,
            LoadStatus::Recovered {
                backup: Some(backup.clone())
            }
        );
        assert_eq!(fs::read(backup).unwrap(), b"{\"hotkey\": \"Ctrl+");
        assert!(!store.path().exists());
    }

    #[test]
    fn unknown_and_missing_fields_do_not_count_as_corruption() {
        let dir = TempDir::new("settings-fields");
        let store = SettingsStore::new(dir.path());
        fs::write(store.path(), br#"{"theme":"dark","tuong-lai":1}"#).unwrap();
        let (settings, status) = store.load();
        assert_eq!(status, LoadStatus::Loaded);
        assert_eq!(settings.theme, ThemePreference::Dark);
        assert_eq!(settings.hotkey, DEFAULT_HOTKEY);
    }

    #[test]
    fn unreadable_path_is_left_alone() {
        let dir = TempDir::new("settings-unreadable");
        let store = SettingsStore::new(dir.path());
        // Thư mục trùng tên làm việc đọc tệp thất bại với lỗi khác NotFound.
        fs::create_dir(store.path()).unwrap();
        assert_eq!(store.load().1, LoadStatus::Unreadable);
        assert!(store.path().is_dir());
    }

    #[test]
    fn override_wins_over_local_app_data() {
        let pick = |a: Option<&str>, b: Option<&str>| {
            data_directory(a.map(PathBuf::from), b.map(PathBuf::from))
        };
        assert_eq!(pick(Some("D:/thu"), Some("C:/L")), Some("D:/thu".into()));
        assert_eq!(
            pick(None, Some("C:/L")),
            Some(Path::new("C:/L").join("WinKit"))
        );
        assert_eq!(
            pick(Some(""), Some("C:/L")),
            Some(Path::new("C:/L").join("WinKit"))
        );
        assert_eq!(pick(None, None), None);
    }
}
