//! Hộp thoại chọn tệp và thư mục của Windows.
//!
//! Hộp thoại chạy trên luồng STA riêng nên giao diện vẫn vẽ được trong lúc người dùng chọn.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use raw_window_handle::WindowHandle;
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
    FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    SIGDN_FILESYSPATH,
};
use windows::core::{Error, PCWSTR};

use crate::WinBridgeError;
use crate::error::error_code;
use crate::sta::LazyWorker;
use crate::util::{take_co_string, wide};
use crate::window_util::borrowed_hwnd;

static DIALOGS: LazyWorker = LazyWorker::new("winkit-win-dialog");

/// Mở hộp thoại chọn nhiều tệp và trả về ngay. Người dùng bấm Hủy thì nhận `Vec` rỗng.
///
/// `owner` chỉ được dùng làm cửa sổ cha; phải gọi trên luồng sở hữu nó. Receiver ngắt kết nối mà
/// không có giá trị nghĩa là hộp thoại gặp lỗi (đã ghi log).
pub fn pick_files(
    owner: WindowHandle<'_>,
    title: &str,
) -> Result<Receiver<Vec<PathBuf>>, WinBridgeError> {
    let options = FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST;
    pick(owner, title, options, |paths| paths)
}

/// Mở hộp thoại chọn một thư mục và trả về ngay. Người dùng bấm Hủy thì nhận `None`.
///
/// Các điều kiện giống [`pick_files`].
pub fn pick_folder(
    owner: WindowHandle<'_>,
    title: &str,
) -> Result<Receiver<Option<PathBuf>>, WinBridgeError> {
    pick(owner, title, FOS_PICKFOLDERS, |paths| {
        paths.into_iter().next()
    })
}

fn pick<T: Send + 'static>(
    owner: WindowHandle<'_>,
    title: &str,
    options: FILEOPENDIALOGOPTIONS,
    convert: fn(Vec<PathBuf>) -> T,
) -> Result<Receiver<T>, WinBridgeError> {
    // HWND không phải Send; chỉ chuyển giá trị số vì luồng kia không sở hữu cửa sổ.
    let owner = borrowed_hwnd(owner)?.0 as isize;
    let title = wide(OsStr::new(title))?;
    let (sender, receiver) = mpsc::channel();
    DIALOGS.submit(move || match show(HWND(owner as *mut _), &title, options) {
        Ok(paths) => {
            let _ = sender.send(convert(paths));
        }
        Err(error) => tracing::warn!(%error, "không mở được hộp thoại chọn tệp"),
    })?;
    Ok(receiver)
}

fn show(
    owner: HWND,
    title: &[u16],
    options: FILEOPENDIALOGOPTIONS,
) -> Result<Vec<PathBuf>, WinBridgeError> {
    let context = |e: Error| WinBridgeError::from_windows(&e, "hộp thoại chọn tệp");
    // SAFETY: COM đã ở chế độ STA trên luồng này; mọi interface là biến cục bộ; `title` kết thúc bằng
    // NUL và sống tới hết hàm; `owner` không còn hợp lệ thì Show trả lỗi.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).map_err(context)?;
        let options = dialog.GetOptions().map_err(context)?
            | options
            | FOS_FORCEFILESYSTEM
            | FOS_PATHMUSTEXIST
            | FOS_NOCHANGEDIR;
        dialog.SetOptions(options).map_err(context)?;
        dialog.SetTitle(PCWSTR(title.as_ptr())).map_err(context)?;
        match dialog.Show(Some(owner)) {
            Ok(()) => {}
            Err(error) if error_code(&error) == ERROR_CANCELLED.0 => return Ok(Vec::new()),
            Err(error) => return Err(context(error)),
        }
        let items = dialog.GetResults().map_err(context)?;
        let count = items.GetCount().map_err(context)?;
        Ok((0..count)
            .filter_map(|index| {
                let name = items
                    .GetItemAt(index)
                    .ok()?
                    .GetDisplayName(SIGDN_FILESYSPATH);
                Some(PathBuf::from(take_co_string(name.ok()?)))
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use raw_window_handle::{RawWindowHandle, Win32WindowHandle};
    use std::num::NonZeroIsize;

    // Chỉ kiểm tra lỗi thấy trước: chạy tới cùng sẽ mở hộp thoại trên máy người dùng.
    #[test]
    fn invalid_owner_is_rejected_before_any_dialog() {
        let raw = Win32WindowHandle::new(NonZeroIsize::MIN);
        // SAFETY: cố ý dùng handle không tồn tại; hàm được gọi phải tự phát hiện.
        let owner = || unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(raw)) };
        for error in [
            pick_files(owner(), "Chọn tệp").unwrap_err(),
            pick_folder(owner(), "Chọn thư mục").unwrap_err(),
        ] {
            assert!(
                matches!(error, WinBridgeError::Os { code: 1400, .. }),
                "{error:?}"
            );
        }
    }
}
