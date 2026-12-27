//! Lớp bọc Win32 an toàn của WinKit.
//!
//! Toàn bộ mã `unsafe` gọi Windows API nằm trong crate này. API công khai không để lộ con trỏ
//! thô; handle do crate tự tạo được giải phóng bằng RAII, còn handle mượn thì không bao giờ.

#![cfg(windows)]

mod clipboard;
mod dialogs;
mod dos_time;
mod error;
mod fs_meta;
mod hotkey;
mod known_folders;
mod msg_loop;
mod network;
mod power;
mod shell;
mod single_instance;
mod sta;
mod trash;
mod util;
mod volume;
mod window_util;

pub use clipboard::{ClipboardEvent, ClipboardMonitor, write_clipboard_text};
pub use dialogs::{pick_files, pick_folder};
pub use dos_time::filetime_to_local_dos;
pub use error::WinBridgeError;
pub use fs_meta::{
    DirEntryInfo, EntryHint, FileIdentity, FileUniqueId, RecallRisk, WinPathMeta, entry_hint,
    inspect_file, inspect_path, read_dir_entries,
};
pub use hotkey::{HotkeyEvent, HotkeyManager, HotkeySpec, Modifiers, VirtualKey};
pub use known_folders::{KnownFolder, known_folder};
pub use msg_loop::MessageLoop;
pub use network::{AdapterKind, LanInterface, list_lan_interfaces};
pub use power::{PowerEvent, PowerMonitor};
pub use shell::{open_folder, open_path, open_recycle_bin, reveal_in_explorer};
pub use single_instance::SingleInstance;
pub use trash::{
    SafeTrash, TrashBatchReport, TrashItemOutcome, TrashRefuseReason, WinFileOperationTrash,
};
pub use volume::{RecycleBinStatus, recycle_bin_status};
pub use window_util::{
    ScreenRect, WindowChrome, activate_window, apply_chrome, configure_popup, work_area_at_cursor,
};
