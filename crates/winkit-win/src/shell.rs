//! Mở tệp, thư mục và Thùng rác bằng Windows Explorer.
//!
//! Mọi lời gọi shell chạy trên luồng STA riêng `winkit-win-shell`: phần mở rộng của Explorer có thể
//! treo lâu, không được để chúng chặn giao diện hay luồng xóa tệp.

use std::ffi::OsStr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::ERROR_DIRECTORY;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems,
    SHParseDisplayName, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

use crate::WinBridgeError;
use crate::fs_meta::{has, listed_info};
use crate::sta::LazyWorker;
use crate::util::{extended, strip_extended, wide};

/// Mở tệp bằng ứng dụng mặc định, hoặc mở thư mục trong Explorer.
///
/// Trả về ngay sau khi gửi lệnh; lỗi phát sinh sau đó chỉ được ghi log.
pub fn open_path(path: &Path) -> Result<(), WinBridgeError> {
    let (path, _) = existing(path)?;
    submit("mở tệp", move || execute(path.as_os_str()))
}

/// Mở thư mục trong Explorer. Lỗi nếu `dir` không phải thư mục.
pub fn open_folder(dir: &Path) -> Result<(), WinBridgeError> {
    let (path, attributes) = existing(dir)?;
    if !has(attributes, FILE_ATTRIBUTE_DIRECTORY) {
        return Err(WinBridgeError::from_code(
            ERROR_DIRECTORY,
            "đường dẫn không phải thư mục",
        ));
    }
    submit("mở thư mục", move || execute(path.as_os_str()))
}

/// Mở thư mục cha trong Explorer và chọn sẵn `path`.
pub fn reveal_in_explorer(path: &Path) -> Result<(), WinBridgeError> {
    let (path, _) = existing(path)?;
    submit("hiện tệp trong Explorer", move || reveal(&path))
}

/// Mở cửa sổ Thùng rác của Windows.
pub fn open_recycle_bin() -> Result<(), WinBridgeError> {
    submit("mở Thùng rác", || {
        execute(OsStr::new("shell:RecycleBinFolder"))
    })
}

/// Đường dẫn tuyệt đối ở dạng shell hiểu được, kèm thuộc tính của mục đang tồn tại.
fn existing(path: &Path) -> Result<(PathBuf, u32), WinBridgeError> {
    let path = extended(path)?;
    let attributes = listed_info(&path)?.attributes;
    Ok((strip_extended(&path), attributes))
}

fn submit(
    action: &'static str,
    job: impl FnOnce() -> Result<(), WinBridgeError> + Send + 'static,
) -> Result<(), WinBridgeError> {
    static SHELL: LazyWorker = LazyWorker::new("winkit-win-shell");
    SHELL.submit(move || match catch_unwind(AssertUnwindSafe(job)) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, action, "shell không thực hiện được yêu cầu"),
        Err(_) => tracing::error!(action, "yêu cầu shell bị panic"),
    })
}

fn execute(target: &OsStr) -> Result<(), WinBridgeError> {
    let file = wide(target)?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // NOASYNC: chờ shell bàn giao xong ngay trên luồng này. NO_UI: không hiện hộp thoại lỗi.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` đã đặt cbSize; `file` kết thúc bằng NUL và sống tới hết lời gọi (NOASYNC).
    unsafe { ShellExecuteExW(&mut info) }
        .map_err(|e| WinBridgeError::from_windows(&e, "ShellExecuteExW"))
}

/// Danh sách ID do shell cấp phát.
struct ItemIdList(*mut ITEMIDLIST);

impl Drop for ItemIdList {
    fn drop(&mut self) {
        // SAFETY: con trỏ do SHParseDisplayName cấp phát bằng CoTaskMemAlloc, chỉ thả một lần.
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

fn reveal(path: &Path) -> Result<(), WinBridgeError> {
    let name = wide(path.as_os_str())?;
    let mut list = std::ptr::null_mut();
    // SAFETY: `name` kết thúc bằng NUL; `list` nhận con trỏ mà mình sở hữu.
    unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut list, 0, None) }
        .map_err(|e| WinBridgeError::from_windows(&e, "SHParseDisplayName"))?;
    let list = ItemIdList(list);
    // SAFETY: `list` là PIDL tuyệt đối còn sống. Khi không đưa danh sách con, shell mở thư mục cha và
    // chọn chính mục này.
    unsafe { SHOpenFolderAndSelectItems(list.0, None, 0) }
        .map_err(|e| WinBridgeError::from_windows(&e, "SHOpenFolderAndSelectItems"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Chỉ kiểm tra lỗi thấy trước: chạy tới cùng sẽ mở cửa sổ trên máy người dùng.
    #[test]
    fn missing_or_wrong_targets_fail_before_reaching_the_shell() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("không có.txt");
        for result in [
            open_path(&missing),
            open_folder(&missing),
            reveal_in_explorer(&missing),
        ] {
            assert!(
                matches!(result, Err(WinBridgeError::Os { code: 2, .. })),
                "{result:?}"
            );
        }
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let result = open_folder(&file);
        assert!(
            matches!(result, Err(WinBridgeError::Os { code: 267, .. })),
            "{result:?}"
        );
    }

    #[test]
    fn existing_strips_extended_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let (path, attributes) = existing(&extended(dir.path()).unwrap()).unwrap();
        assert_eq!(path, dir.path());
        assert!(has(attributes, FILE_ATTRIBUTE_DIRECTORY));
    }
}
