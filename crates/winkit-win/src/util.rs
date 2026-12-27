//! Tiện ích dùng chung nội bộ: khóa, chuỗi rộng, chuẩn hóa đường dẫn.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Foundation::{ERROR_INVALID_NAME, WIN32_ERROR};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::PWSTR;

use crate::WinBridgeError;

/// Khóa mutex, bỏ qua trạng thái "poisoned": dữ liệu bên trong luôn nhất quán sau mỗi lần ghi.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Chuỗi UTF-16 kết thúc bằng NUL. Từ chối NUL ở giữa vì Win32 sẽ âm thầm cắt cụt.
pub(crate) fn wide(text: &OsStr) -> Result<Vec<u16>, WinBridgeError> {
    let mut units: Vec<u16> = text.encode_wide().collect();
    if units.contains(&0) {
        return Err(WinBridgeError::from_code(
            ERROR_INVALID_NAME,
            "chuỗi chứa ký tự NUL",
        ));
    }
    units.push(0);
    Ok(units)
}

/// Phần trước ký tự NUL đầu tiên.
pub(crate) fn until_nul(units: &[u16]) -> &[u16] {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    &units[..end]
}

pub(crate) fn from_wide(units: &[u16]) -> OsString {
    OsString::from_wide(until_nul(units))
}

/// Chép rồi giải phóng một chuỗi do COM cấp phát.
///
/// # Safety
/// `text` phải là chuỗi kết thúc bằng NUL cấp phát bằng `CoTaskMemAlloc` và thuộc về bên gọi; sau lời
/// gọi không được dùng lại.
pub(crate) unsafe fn take_co_string(text: PWSTR) -> OsString {
    // SAFETY: theo điều kiện của hàm.
    unsafe {
        let owned = OsString::from_wide(text.as_wide());
        CoTaskMemFree(Some(text.0.cast()));
        owned
    }
}

/// Dạng mở rộng `\\?\` của một đường dẫn.
///
/// Áp dụng cho mọi độ dài chứ không chỉ khi vượt `MAX_PATH`: dạng này cũng tắt việc Win32 tự cắt
/// dấu chấm, dấu cách cuối tên, nhờ đó luôn chạm đúng tệp mà lượt duyệt thư mục đã thấy.
pub(crate) fn extended(path: &Path) -> Result<PathBuf, WinBridgeError> {
    let invalid = |error: std::io::Error| {
        let code = error
            .raw_os_error()
            .map_or(ERROR_INVALID_NAME, |code| WIN32_ERROR(code as u32));
        WinBridgeError::from_code(code, "đường dẫn không hợp lệ")
    };
    let needs_resolving =
        !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir));
    let absolute = if needs_resolving && !is_verbatim(path) {
        std::path::absolute(path).map_err(invalid)?
    } else {
        path.to_path_buf()
    };

    let mut components = absolute.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Ok(absolute);
    };
    let mut result = match prefix.kind() {
        Prefix::Disk(letter) => OsString::from(format!(r"\\?\{}:", letter as char)),
        Prefix::UNC(server, share) => {
            let mut text = OsString::from(r"\\?\UNC\");
            text.push(server);
            text.push(r"\");
            text.push(share);
            text
        }
        Prefix::Verbatim(_)
        | Prefix::VerbatimUNC(..)
        | Prefix::VerbatimDisk(_)
        | Prefix::DeviceNS(_) => return Ok(absolute),
    };
    let mut has_name = false;
    for component in components {
        if let Component::Normal(name) = component {
            result.push(r"\");
            result.push(name);
            has_name = true;
        }
    }
    if !has_name {
        result.push(r"\");
    }
    Ok(PathBuf::from(result))
}

fn is_verbatim(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(p)) if p.kind().is_verbatim())
}

/// Bỏ tiền tố `\\?\` vì các hàm phân tích tên của shell không hiểu nó (`0x80070057`).
pub(crate) fn strip_extended(path: &Path) -> PathBuf {
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    let starts_with = |prefix: &str| {
        let prefix: Vec<u16> = prefix.encode_utf16().collect();
        units.len() >= prefix.len()
            && units
                .iter()
                .zip(&prefix)
                .all(|(&a, &b)| to_ascii_upper(a) == to_ascii_upper(b))
    };
    if starts_with(r"\\?\UNC\") {
        let mut stripped: Vec<u16> = r"\\".encode_utf16().collect();
        stripped.extend_from_slice(&units[8..]);
        PathBuf::from(OsString::from_wide(&stripped))
    } else if starts_with(r"\\?\") && units.get(5) == Some(&u16::from(b':')) {
        PathBuf::from(OsString::from_wide(&units[4..]))
    } else {
        path.to_path_buf()
    }
}

fn to_ascii_upper(unit: u16) -> u16 {
    if (u16::from(b'a')..=u16::from(b'z')).contains(&unit) {
        unit - 32
    } else {
        unit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ext(path: &str) -> String {
        extended(Path::new(path)).unwrap().display().to_string()
    }

    #[test]
    fn extended_covers_disk_unc_and_verbatim() {
        assert_eq!(ext(r"C:\a\b"), r"\\?\C:\a\b");
        assert_eq!(ext(r"C:/a/./b"), r"\\?\C:\a\b");
        assert_eq!(ext(r"C:\a\..\b"), r"\\?\C:\b");
        assert_eq!(ext(r"C:\"), r"\\?\C:\");
        assert_eq!(ext(r"\\server\share\x"), r"\\?\UNC\server\share\x");
        assert_eq!(ext(r"\\?\C:\a\.."), r"\\?\C:\a\..");
    }

    #[test]
    fn extended_keeps_trailing_dot_and_space() {
        assert_eq!(ext(r"C:\a\ten."), r"\\?\C:\a\ten.");
        assert_eq!(ext(r"C:\a\ten "), r"\\?\C:\a\ten ");
    }

    #[test]
    fn extended_resolves_relative_paths() {
        let result = ext("con.txt.bak");
        assert!(result.starts_with(r"\\?\") && result.ends_with(r"\con.txt.bak"));
    }

    #[test]
    fn strip_extended_restores_shell_form() {
        let strip = |p: &str| strip_extended(Path::new(p)).display().to_string();
        assert_eq!(strip(r"\\?\C:\a"), r"C:\a");
        assert_eq!(strip(r"\\?\unc\server\share\a"), r"\\server\share\a");
        assert_eq!(strip(r"C:\a"), r"C:\a");
        // Tên theo GUID ổ không có dạng ngắn, phải giữ nguyên.
        assert_eq!(strip(r"\\?\Volume{0}\a"), r"\\?\Volume{0}\a");
    }

    #[test]
    fn wide_rejects_interior_nul() {
        assert!(wide(OsStr::new("a\0b")).is_err());
        assert_eq!(wide(OsStr::new("ab")).unwrap(), [97, 98, 0]);
    }
}
