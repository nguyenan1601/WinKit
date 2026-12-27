//! Ổ đĩa chứa một đường dẫn và thiết lập Thùng rác của nó.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HANDLE,
    WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetFinalPathNameByHandleW, GetVolumeNameForVolumeMountPointW,
    GetVolumePathNameW, GetVolumePathNamesForVolumeNameW, VOLUME_NAME_GUID,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
use windows::core::{PCWSTR, w};

use crate::WinBridgeError;
use crate::util::{extended, from_wide, strip_extended, until_nul, wide};

const DRIVE_FIXED: u32 = 3;

/// Ổ chứa một đường dẫn. Ổ có thể được gắn vào một thư mục nên không suy ra từ chữ cái ổ đĩa.
#[derive(Debug)]
pub(crate) struct Volume {
    /// Điểm gắn, luôn có `\` ở cuối: `C:\` hoặc `C:\Mount\Data\`.
    root: PathBuf,
}

impl Volume {
    pub(crate) fn containing(path: &Path) -> Result<Self, WinBridgeError> {
        let name = wide(extended(path)?.as_os_str())?;
        // Điểm gắn không bao giờ dài hơn chính đường dẫn (cộng `\` cuối).
        let mut root = vec![0u16; name.len() + 8];
        // SAFETY: `name` kết thúc bằng NUL; `root` là vùng nhớ ghi được kèm độ dài.
        unsafe { GetVolumePathNameW(PCWSTR(name.as_ptr()), &mut root) }
            .map_err(|e| WinBridgeError::from_windows(&e, "xác định ổ đĩa"))?;
        let mut root = strip_extended(Path::new(&from_wide(&root))).into_os_string();
        if !root.to_string_lossy().ends_with('\\') {
            root.push(r"\");
        }
        Ok(Self { root: root.into() })
    }

    /// Chỉ ổ cố định trong máy; ổ mạng ánh xạ, ổ rời và ổ RAM đều không tính.
    pub(crate) fn is_fixed(&self) -> bool {
        let Ok(root) = wide(self.root.as_os_str()) else {
            return false;
        };
        // SAFETY: `root` kết thúc bằng NUL và còn sống trong lời gọi.
        unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
    }

    /// `\\?\Volume{...}\`
    fn guid_path(&self) -> Result<String, WinBridgeError> {
        let root = wide(self.root.as_os_str())?;
        let mut name = [0u16; 64];
        // SAFETY: `root` kết thúc bằng NUL và có `\` cuối; tên ổ dài tối đa 50 ký tự.
        unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut name) }
            .map_err(|e| WinBridgeError::from_windows(&e, "đọc định danh ổ đĩa"))?;
        Ok(String::from_utf16_lossy(until_nul(&name)))
    }

    /// `{...}`, đúng dạng khóa registry của Thùng rác.
    pub(crate) fn guid(&self) -> Result<String, WinBridgeError> {
        let path = self.guid_path()?;
        extract_guid(&path).ok_or_else(|| {
            WinBridgeError::from_code(ERROR_NOT_SUPPORTED, "ổ đĩa không có định danh")
        })
    }

    /// Gốc dạng `X:\` của ổ. Shell chỉ hiểu chữ cái ổ đĩa: đưa điểm gắn dạng thư mục vào, nó sẽ âm
    /// thầm trả số liệu của ổ chứa thư mục đó.
    fn drive_letter_root(&self) -> Result<Vec<u16>, WinBridgeError> {
        if is_drive_root(self.root.as_os_str()) {
            return wide(self.root.as_os_str());
        }
        let volume = wide(OsStr::new(&self.guid_path()?))?;
        let mut names = vec![0u16; 4096];
        let mut length = 0;
        // SAFETY: `volume` kết thúc bằng NUL; `names` và `length` là vùng nhớ ghi được.
        unsafe {
            GetVolumePathNamesForVolumeNameW(PCWSTR(volume.as_ptr()), Some(&mut names), &mut length)
        }
        .map_err(|e| WinBridgeError::from_windows(&e, "đọc các điểm gắn của ổ đĩa"))?;
        names
            .split(|&unit| unit == 0)
            .map(from_wide)
            .find(|name| is_drive_root(name))
            .ok_or_else(|| WinBridgeError::from_code(ERROR_NOT_SUPPORTED, "ổ đĩa không có chữ cái"))
            .and_then(|name| wide(&name))
    }
}

fn is_drive_root(name: &OsStr) -> bool {
    let text = name.to_string_lossy();
    matches!(text.as_bytes(), [letter, b':', b'\\'] if letter.is_ascii_alphabetic())
}

fn extract_guid(text: &str) -> Option<String> {
    let start = text.find("Volume{")? + "Volume".len();
    let end = start + text[start..].find('}')?;
    Some(text[start..=end].to_ascii_lowercase())
}

/// Định danh ổ thật sự chứa tệp đang mở, đã đi hết mọi junction ở các thư mục cha.
pub(crate) fn volume_guid_of(
    file: &std::os::windows::io::OwnedHandle,
) -> Result<String, WinBridgeError> {
    use std::os::windows::io::AsRawHandle;
    let mut buffer = vec![0u16; 1024];
    loop {
        // SAFETY: handle được mượn nên còn sống; `buffer` là vùng nhớ ghi được kèm độ dài.
        let length = unsafe {
            GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut buffer, VOLUME_NAME_GUID)
        } as usize;
        if length == 0 {
            return Err(WinBridgeError::last_os("xác định ổ thật của tệp"));
        }
        if length < buffer.len() {
            let path = String::from_utf16_lossy(&buffer[..length]);
            return extract_guid(&path).ok_or_else(|| {
                WinBridgeError::from_code(ERROR_NOT_SUPPORTED, "ổ đĩa không có định danh")
            });
        }
        buffer.resize(length + 1, 0);
    }
}

// ---------------------------------------------------------------------------------------------
// Thiết lập Thùng rác

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RecycleBinSettings {
    /// Người dùng hoặc chính sách yêu cầu xóa thẳng, bỏ qua Thùng rác.
    pub(crate) disabled: bool,
    pub(crate) max_bytes: u64,
}

/// `None` khi không đọc được chắc chắn; bên gọi phải coi đó là "không biết", không phải "không giới hạn".
pub(crate) fn recycle_bin_settings(volume_guid: &str) -> Option<RecycleBinSettings> {
    let key = format!(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{volume_guid}"
    );
    let key = wide(OsStr::new(&key)).ok()?;
    let key = PCWSTR(key.as_ptr());
    let nuke_on_delete = read_dword(HKEY_CURRENT_USER, key, w!("NukeOnDelete")).ok()??;
    let max_megabytes = read_dword(HKEY_CURRENT_USER, key, w!("MaxCapacity")).ok()??;
    let policies = w!(r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer");
    let mut disabled = nuke_on_delete != 0;
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let policy = read_dword(hive, policies, w!("NoRecycleFiles")).ok()?;
        disabled |= policy.is_some_and(|value| value != 0);
    }
    Some(RecycleBinSettings {
        disabled,
        max_bytes: u64::from(max_megabytes) * 1024 * 1024,
    })
}

/// `Ok(None)` nếu giá trị không tồn tại.
fn read_dword(hive: HKEY, key: PCWSTR, value: PCWSTR) -> Result<Option<u32>, WIN32_ERROR> {
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: hai chuỗi kết thúc bằng NUL; `data` đủ 4 byte và cờ chỉ chấp nhận kiểu DWORD.
    let status = unsafe {
        RegGetValueW(
            hive,
            key,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut data).cast()),
            Some(&mut size),
        )
    };
    match status {
        ERROR_SUCCESS => Ok(Some(data)),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        other => Err(other),
    }
}

/// Mức sử dụng Thùng rác của người dùng hiện tại trên một ổ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecycleBinStatus {
    pub used_bytes: u64,
    pub item_count: u64,
    /// `None` khi không đọc được hạn mức.
    pub max_bytes: Option<u64>,
}

/// Mức sử dụng Thùng rác của ổ chứa `path`. Chỉ đọc, không thay đổi gì.
pub fn recycle_bin_status(path: &Path) -> Result<RecycleBinStatus, WinBridgeError> {
    let volume = Volume::containing(path)?;
    if !volume.is_fixed() {
        return Err(WinBridgeError::from_code(
            ERROR_NOT_SUPPORTED,
            "ổ đĩa này không có Thùng rác",
        ));
    }
    // Tên rỗng sẽ khiến Windows cộng dồn mọi ổ, nên luôn truyền gốc ổ cụ thể.
    let root = volume.drive_letter_root()?;
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `root` kết thúc bằng NUL; `info` đã đặt cbSize.
    unsafe { SHQueryRecycleBinW(PCWSTR(root.as_ptr()), &mut info) }
        .map_err(|e| WinBridgeError::from_windows(&e, "đọc mức sử dụng Thùng rác"))?;
    let max_bytes = volume
        .guid()
        .ok()
        .and_then(|guid| recycle_bin_settings(&guid))
        .map(|settings| settings.max_bytes);
    Ok(RecycleBinStatus {
        used_bytes: u64::try_from(info.i64Size).unwrap_or(0),
        item_count: u64::try_from(info.i64NumItems).unwrap_or(0),
        max_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guid_is_extracted_in_registry_form() {
        let path = r"\\?\Volume{571C439B-acd8-4910-9d05-b13ec88ab798}\a\{b}";
        assert_eq!(
            extract_guid(path).as_deref(),
            Some("{571c439b-acd8-4910-9d05-b13ec88ab798}")
        );
        assert_eq!(extract_guid(r"C:\Volume"), None);
    }

    #[test]
    fn only_plain_drive_roots_are_accepted_for_shell_queries() {
        assert!(is_drive_root(OsStr::new(r"G:\")));
        for bad in [r"G:", r"G:\Mount\", r"\\server\share\", ""] {
            assert!(!is_drive_root(OsStr::new(bad)), "{bad}");
        }
    }

    #[test]
    fn unknown_volume_has_no_settings() {
        assert_eq!(
            recycle_bin_settings("{00000000-0000-0000-0000-000000000000}"),
            None
        );
    }

    #[test]
    fn volume_of_open_file_matches_volume_of_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, b"x").unwrap();
        let volume = Volume::containing(&path).unwrap();
        assert!(is_drive_root(volume.root.as_os_str()), "{volume:?}");
        let handle = crate::fs_meta::open_for_metadata(&path).unwrap();
        assert_eq!(volume_guid_of(&handle).unwrap(), volume.guid().unwrap());
    }
}
