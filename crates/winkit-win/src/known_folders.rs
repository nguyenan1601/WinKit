//! Thư mục chuẩn của người dùng.

use std::path::PathBuf;

use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData,
    FOLDERID_Music, FOLDERID_Pictures, FOLDERID_RoamingAppData, FOLDERID_Videos, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath,
};

use crate::WinBridgeError;
use crate::util::take_co_string;

/// Thư mục chuẩn mà Windows biết vị trí thật, kể cả khi OneDrive đã chuyển hướng.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KnownFolder {
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    LocalAppData,
    RoamingAppData,
}

/// Vị trí thật của một thư mục chuẩn.
pub fn known_folder(id: KnownFolder) -> Result<PathBuf, WinBridgeError> {
    let guid = match id {
        KnownFolder::Desktop => FOLDERID_Desktop,
        KnownFolder::Documents => FOLDERID_Documents,
        KnownFolder::Downloads => FOLDERID_Downloads,
        KnownFolder::Pictures => FOLDERID_Pictures,
        KnownFolder::Music => FOLDERID_Music,
        KnownFolder::Videos => FOLDERID_Videos,
        KnownFolder::LocalAppData => FOLDERID_LocalAppData,
        KnownFolder::RoamingAppData => FOLDERID_RoamingAppData,
    };
    // SAFETY: `guid` là biến cục bộ hợp lệ; không truyền token nên dùng người dùng hiện tại.
    let text = unsafe { SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None) }
        .map_err(|e| WinBridgeError::from_windows(&e, format!("tìm thư mục {id:?}")))?;
    // SAFETY: khi thành công, `text` do shell cấp phát và thuộc về mình.
    Ok(unsafe { take_co_string(text) }.into())
}
