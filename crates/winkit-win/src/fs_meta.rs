//! Siêu dữ liệu tệp và liệt kê thư mục mà không vô tình kéo tệp đám mây về máy.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::mem::offset_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_NAME, ERROR_NO_MORE_FILES, ERROR_SHARING_VIOLATION,
    FILETIME, HANDLE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_ID_EXTD_DIR_INFO, FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_LIST_DIRECTORY,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FIND_FIRST_EX_FLAGS,
    FIND_FIRST_EX_LARGE_FETCH, FileAttributeTagInfo, FileBasicInfo, FileIdExtdDirectoryInfo,
    FileIdInfo, FileStandardInfo, FindClose, FindExInfoBasic, FindExSearchNameMatch,
    FindFirstFileExW, FindNextFileW, GetFileAttributesW, GetFileInformationByHandleEx,
    INVALID_FILE_ATTRIBUTES, OPEN_EXISTING, WIN32_FIND_DATAW,
};
use windows::core::PCWSTR;

use crate::WinBridgeError;
use crate::error::error_code;
use crate::util::{extended, from_wide, wide};

/// Bit cho biết reparse point trỏ sang tên khác (symlink, junction) thay vì là tệp đám mây.
const NAME_SURROGATE_BIT: u32 = 0x2000_0000;

/// Gợi ý thu từ lượt duyệt thư mục cha, giúp khỏi phải mở handle vào tệp chỉ có trên đám mây.
#[derive(Debug, Clone, Copy, Default)]
pub struct EntryHint {
    pub known_attributes: Option<u32>,
    pub reparse_tag: Option<u32>,
    pub logical_size: Option<u64>,
}

/// Nguy cơ thao tác trên tệp sẽ kích hoạt tải dữ liệu từ đám mây.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecallRisk {
    NoneKnown,
    /// Có cờ `RECALL_ON_OPEN`, `RECALL_ON_DATA_ACCESS` hoặc `OFFLINE`.
    Possible,
    Unknown,
}

/// Định danh tệp trên máy, dùng để nhận ra các hardlink của cùng một tệp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileUniqueId {
    pub volume_serial: u64,
    pub file_id: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    pub unique_id: FileUniqueId,
    pub link_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinPathMeta {
    /// Luôn là 0 với thư mục.
    pub logical_size: u64,
    /// `None` khi không mở được handle.
    pub allocated_size: Option<u64>,
    pub is_reparse_point: bool,
    /// Junction hoặc symlink: phải bỏ qua khi duyệt cây thư mục.
    pub is_name_surrogate: bool,
    pub recall_risk: RecallRisk,
    pub identity: Option<FileIdentity>,
    /// Các cờ `FILE_ATTRIBUTE_*`.
    pub file_attributes: u32,
    /// Lần ghi cuối, đơn vị 100 ns kể từ 1601-01-01 UTC.
    pub last_write_100ns: u64,
}

/// Một mục trong thư mục.
///
/// Với tệp có nhiều hardlink, NTFS có thể để kích thước trong danh sách cũ hơn thực tế; dùng
/// [`inspect_path`] khi cần số chính xác.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntryInfo {
    pub name: OsString,
    pub attributes: u32,
    /// 0 nếu không phải reparse point.
    pub reparse_tag: u32,
    pub logical_size: u64,
    /// `None` khi hệ thống tệp không hỗ trợ cách liệt kê đầy đủ.
    pub allocated_size: Option<u64>,
    pub last_write_100ns: u64,
    /// `None` khi hệ thống tệp không hỗ trợ cách liệt kê đầy đủ.
    pub file_id: Option<u128>,
}

impl DirEntryInfo {
    pub fn is_dir(&self) -> bool {
        has(self.attributes, FILE_ATTRIBUTE_DIRECTORY)
    }

    pub fn is_name_surrogate(&self) -> bool {
        is_surrogate_tag(self.reparse_tag)
    }

    pub fn recall_risk(&self) -> RecallRisk {
        recall_risk_of(self.attributes)
    }
}

pub(crate) fn has(attributes: u32, flag: FILE_FLAGS_AND_ATTRIBUTES) -> bool {
    attributes & flag.0 != 0
}

fn is_surrogate_tag(tag: u32) -> bool {
    tag & NAME_SURROGATE_BIT != 0
}

pub(crate) fn recall_risk_of(attributes: u32) -> RecallRisk {
    let recall = FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_OFFLINE;
    if has(attributes, recall) {
        RecallRisk::Possible
    } else {
        RecallRisk::NoneKnown
    }
}

/// Kích thước và thời gian của Win32 có dấu nhưng không bao giờ âm trên thực tế.
fn unsigned(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// FindFirstFileExW: đọc từ mục lục thư mục cha, không mở tệp

/// Thông tin đọc được từ mục lục của thư mục cha.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ListedInfo {
    pub(crate) attributes: u32,
    pub(crate) reparse_tag: u32,
    size: u64,
    last_write_100ns: u64,
}

impl ListedInfo {
    fn from_find_data(data: &WIN32_FIND_DATAW) -> Self {
        let is_reparse = has(data.dwFileAttributes, FILE_ATTRIBUTE_REPARSE_POINT);
        Self {
            attributes: data.dwFileAttributes,
            reparse_tag: if is_reparse { data.dwReserved0 } else { 0 },
            size: (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow),
            last_write_100ns: filetime(data.ftLastWriteTime),
        }
    }

    fn into_meta(self) -> WinPathMeta {
        WinPathMeta {
            logical_size: self.size,
            allocated_size: None,
            is_reparse_point: has(self.attributes, FILE_ATTRIBUTE_REPARSE_POINT),
            is_name_surrogate: is_surrogate_tag(self.reparse_tag),
            recall_risk: recall_risk_of(self.attributes),
            identity: None,
            file_attributes: self.attributes,
            last_write_100ns: self.last_write_100ns,
        }
    }
}

fn filetime(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

struct FindHandle(HANDLE);

impl Drop for FindHandle {
    fn drop(&mut self) {
        // SAFETY: handle do FindFirstFileExW trả về thành công và chỉ đóng một lần.
        let _ = unsafe { FindClose(self.0) };
    }
}

fn find_first(
    pattern: &Path,
    flags: FIND_FIRST_EX_FLAGS,
) -> Result<(FindHandle, WIN32_FIND_DATAW), windows::core::Error> {
    let name =
        wide(pattern.as_os_str()).map_err(|_| windows::core::Error::from(ERROR_INVALID_NAME))?;
    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: `name` kết thúc bằng NUL; `data` đúng kiểu mà FindExInfoBasic yêu cầu.
    let handle = unsafe {
        FindFirstFileExW(
            PCWSTR(name.as_ptr()),
            FindExInfoBasic,
            (&raw mut data).cast(),
            FindExSearchNameMatch,
            None,
            flags,
        )
    }?;
    Ok((FindHandle(handle), data))
}

pub(crate) fn listed_info(path: &Path) -> Result<ListedInfo, WinBridgeError> {
    let path = extended(path)?;
    let mut names = path.components().filter_map(|component| match component {
        Component::Normal(name) => Some(name),
        _ => None,
    });
    let has_wildcard = |name: &OsStr| name.encode_wide().any(|unit| matches!(unit, 0x2A | 0x3F));
    match names.next_back() {
        // Gốc ổ đĩa không nằm trong thư mục nào nên không tìm được, và cũng không thể là tệp đám mây.
        None => root_info(&path),
        // Ký tự đại diện sẽ khiến Windows trả về một tệp khác.
        Some(name) if has_wildcard(name) => Err(WinBridgeError::from_code(
            ERROR_INVALID_NAME,
            "tên tệp chứa ký tự đại diện",
        )),
        Some(_) => find_first(&path, FIND_FIRST_EX_FLAGS(0))
            .map(|(_, data)| ListedInfo::from_find_data(&data))
            .map_err(|e| WinBridgeError::from_windows(&e, "đọc thông tin tệp từ thư mục cha")),
    }
}

fn root_info(path: &Path) -> Result<ListedInfo, WinBridgeError> {
    let name = wide(path.as_os_str())?;
    // SAFETY: `name` kết thúc bằng NUL và còn sống trong lời gọi.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(name.as_ptr())) };
    if attributes == INVALID_FILE_ATTRIBUTES {
        return Err(WinBridgeError::last_os("đọc thông tin gốc ổ đĩa"));
    }
    Ok(ListedInfo {
        attributes,
        reparse_tag: 0,
        size: 0,
        last_write_100ns: 0,
    })
}

/// Đọc gợi ý cho một đường dẫn không đến từ lượt duyệt thư mục. Không mở tệp.
///
/// `reparse_tag` là `None` nếu mục này không phải reparse point.
pub fn entry_hint(path: &Path) -> Result<EntryHint, WinBridgeError> {
    let info = listed_info(path)?;
    let is_reparse = has(info.attributes, FILE_ATTRIBUTE_REPARSE_POINT);
    Ok(EntryHint {
        known_attributes: Some(info.attributes),
        reparse_tag: is_reparse.then_some(info.reparse_tag),
        logical_size: Some(info.size),
    })
}

// ---------------------------------------------------------------------------------------------
// Đọc qua handle

/// Mở `path` (đã ở dạng mở rộng) mà không giữ khóa nào cản ứng dụng khác.
fn open_shared(
    path: &Path,
    access: u32,
    flags: FILE_FLAGS_AND_ATTRIBUTES,
) -> Result<OwnedHandle, windows::core::Error> {
    let name =
        wide(path.as_os_str()).map_err(|_| windows::core::Error::from(ERROR_INVALID_NAME))?;
    // SAFETY: `name` kết thúc bằng NUL và còn sống trong lời gọi; các tùy chọn khác để trống.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            flags | FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }?;
    // SAFETY: CreateFileW vừa trả handle hợp lệ, chưa có chủ sở hữu khác.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

/// Mở chỉ để đọc siêu dữ liệu, không đi theo symlink hay junction.
pub(crate) fn open_for_metadata(path: &Path) -> Result<OwnedHandle, windows::core::Error> {
    let path = extended(path).map_err(|_| windows::core::Error::from(ERROR_INVALID_NAME))?;
    open_shared(&path, 0, FILE_FLAG_OPEN_REPARSE_POINT)
}

/// Kiểu dữ liệu ứng với một lớp thông tin của `GetFileInformationByHandleEx`.
trait FileInfo: Default {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS;
}

impl FileInfo for FILE_BASIC_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileBasicInfo;
}
impl FileInfo for FILE_STANDARD_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileStandardInfo;
}
impl FileInfo for FILE_ATTRIBUTE_TAG_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileAttributeTagInfo;
}
impl FileInfo for FILE_ID_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileIdInfo;
}

fn query<T: FileInfo>(file: &impl AsRawHandle) -> Result<T, windows::core::Error> {
    let mut info = T::default();
    // SAFETY: handle được mượn nên còn sống; `T::CLASS` đi đôi với đúng kiểu và kích thước của `T`.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            T::CLASS,
            (&raw mut info).cast(),
            size_of::<T>() as u32,
        )
    }?;
    Ok(info)
}

pub(crate) fn inspect_handle(file: &impl AsRawHandle) -> Result<WinPathMeta, WinBridgeError> {
    let context = |e: windows::core::Error| WinBridgeError::from_windows(&e, "đọc thông tin tệp");
    let basic: FILE_BASIC_INFO = query(file).map_err(context)?;
    let standard: FILE_STANDARD_INFO = query(file).map_err(context)?;
    let is_reparse_point = has(basic.FileAttributes, FILE_ATTRIBUTE_REPARSE_POINT);
    let reparse_tag = if is_reparse_point {
        // Không biết tag thì không được đoán: coi nhầm junction là thư mục thường sẽ gây duyệt vòng.
        query::<FILE_ATTRIBUTE_TAG_INFO>(file)
            .map_err(context)?
            .ReparseTag
    } else {
        0
    };
    // FAT32 và một số ổ mạng không có định danh 128 bit.
    let identity = query::<FILE_ID_INFO>(file)
        .ok()
        .and_then(|info| {
            Some(FileUniqueId {
                volume_serial: info.VolumeSerialNumber,
                file_id: valid_file_id(info.FileId.Identifier)?,
            })
        })
        .map(|unique_id| FileIdentity {
            unique_id,
            link_count: standard.NumberOfLinks,
        });
    Ok(WinPathMeta {
        logical_size: if standard.Directory {
            0
        } else {
            unsigned(standard.EndOfFile)
        },
        allocated_size: Some(unsigned(standard.AllocationSize)),
        is_reparse_point,
        is_name_surrogate: is_surrogate_tag(reparse_tag),
        recall_risk: recall_risk_of(basic.FileAttributes),
        identity,
        file_attributes: basic.FileAttributes,
        last_write_100ns: unsigned(basic.LastWriteTime),
    })
}

/// 0 và toàn bit 1 là cách hệ thống tệp báo "không có định danh".
fn valid_file_id(bytes: [u8; 16]) -> Option<u128> {
    let id = u128::from_le_bytes(bytes);
    (id != 0 && id != u128::MAX).then_some(id)
}

/// Đọc siêu dữ liệu của đúng handle đang mở, tránh việc đường dẫn bị thay bằng tệp khác.
pub fn inspect_file(file: &File) -> Result<WinPathMeta, WinBridgeError> {
    inspect_handle(file)
}

/// Đọc siêu dữ liệu của `path`, không đi theo symlink hay junction.
///
/// Không bao giờ mở tệp nếu `hint` cho thấy việc đó có thể kích hoạt tải về từ đám mây. Khi thiếu
/// `hint.known_attributes`, hàm tự đọc trước từ thư mục cha.
pub fn inspect_path(path: &Path, hint: EntryHint) -> Result<WinPathMeta, WinBridgeError> {
    let known = match hint.known_attributes {
        Some(attributes) => attributes,
        None => match listed_info(path) {
            Ok(info) => info.attributes,
            // Thư mục cha có thể cấm liệt kê nhưng vẫn cho mở đích danh tệp bên trong.
            Err(WinBridgeError::Os { code, .. }) if code == ERROR_ACCESS_DENIED.0 => 0,
            Err(error) => return Err(error),
        },
    };
    if recall_risk_of(known) == RecallRisk::Possible {
        return inspect_without_opening(path, known, hint);
    }
    match open_for_metadata(path) {
        Ok(file) => inspect_handle(&file),
        // Ví dụ swapfile.sys: không mở được nhưng thư mục cha vẫn cho biết kích thước.
        Err(error) if error_code(&error) == ERROR_SHARING_VIOLATION.0 => {
            listed_info(path).map(ListedInfo::into_meta)
        }
        Err(error) => Err(WinBridgeError::from_windows(
            &error,
            "mở tệp để đọc thông tin",
        )),
    }
}

fn inspect_without_opening(
    path: &Path,
    known_attributes: u32,
    hint: EntryHint,
) -> Result<WinPathMeta, WinBridgeError> {
    let mut info = listed_info(path)?;
    // Giữ cả cờ của lần thấy trước: thà báo thừa nguy cơ còn hơn bỏ sót.
    info.attributes |= known_attributes;
    if info.reparse_tag == 0 {
        info.reparse_tag = hint.reparse_tag.unwrap_or(0);
    }
    Ok(info.into_meta())
}

// ---------------------------------------------------------------------------------------------
// Liệt kê thư mục

const DIR_BUFFER_BYTES: usize = 64 * 1024;

/// Liệt kê một thư mục, bỏ `.` và `..`. Thứ tự do hệ thống tệp quyết định.
pub fn read_dir_entries(dir: &Path) -> Result<Vec<DirEntryInfo>, WinBridgeError> {
    let dir = extended(dir)?;
    // Cố ý đi theo reparse point: khi người dùng chọn một junction, họ muốn xem nội dung đích.
    let handle = open_shared(&dir, FILE_LIST_DIRECTORY.0, FILE_FLAGS_AND_ATTRIBUTES(0))
        .map_err(|e| WinBridgeError::from_windows(&e, "mở thư mục"))?;
    match list_by_handle(&handle, DIR_BUFFER_BYTES) {
        Ok(entries) => Ok(entries),
        Err(error) => {
            tracing::debug!(%error, "liệt kê đầy đủ không được hỗ trợ, dùng FindFirstFileExW");
            drop(handle);
            list_by_find(&dir)
        }
    }
}

fn list_by_handle(
    dir: &OwnedHandle,
    buffer_bytes: usize,
) -> Result<Vec<DirEntryInfo>, windows::core::Error> {
    // u64 để bảo đảm căn 8 byte mà FILE_ID_EXTD_DIR_INFO yêu cầu.
    let mut buffer = vec![0u64; buffer_bytes.div_ceil(8)];
    let mut entries = Vec::new();
    loop {
        // SAFETY: handle còn sống; kích thước truyền vào đúng bằng số byte của `buffer`.
        let result = unsafe {
            GetFileInformationByHandleEx(
                HANDLE(dir.as_raw_handle()),
                FileIdExtdDirectoryInfo,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
            )
        };
        match result {
            Ok(()) => parse_directory_buffer(&buffer, &mut entries)?,
            Err(error) if error_code(&error) == ERROR_NO_MORE_FILES.0 => return Ok(entries),
            Err(error) => return Err(error),
        }
    }
}

fn parse_directory_buffer(
    buffer: &[u64],
    entries: &mut Vec<DirEntryInfo>,
) -> Result<(), windows::core::Error> {
    const NAME_OFFSET: usize = offset_of!(FILE_ID_EXTD_DIR_INFO, FileName);
    let corrupt = || windows::core::Error::from(windows::Win32::Foundation::ERROR_INVALID_DATA);
    let total = size_of_val(buffer);
    let base = buffer.as_ptr().cast::<u8>();
    let mut offset = 0usize;
    loop {
        if !offset.is_multiple_of(align_of::<FILE_ID_EXTD_DIR_INFO>())
            || offset + size_of::<FILE_ID_EXTD_DIR_INFO>() > total
        {
            return Err(corrupt());
        }
        // SAFETY: vừa kiểm tra căn lề và giới hạn; kiểu chỉ gồm số nguyên nên mọi bit đều hợp lệ.
        let entry = unsafe { &*base.add(offset).cast::<FILE_ID_EXTD_DIR_INFO>() };
        let name_units = entry.FileNameLength as usize / 2;
        if offset + NAME_OFFSET + name_units * 2 > total {
            return Err(corrupt());
        }
        // SAFETY: tên nằm trọn trong `buffer` theo kiểm tra trên; FileName căn 2 byte.
        let name = unsafe {
            std::slice::from_raw_parts(base.add(offset + NAME_OFFSET).cast::<u16>(), name_units)
        };
        if !is_dot_entry(name) {
            let is_reparse = has(entry.FileAttributes, FILE_ATTRIBUTE_REPARSE_POINT);
            entries.push(DirEntryInfo {
                name: OsString::from_wide(name),
                attributes: entry.FileAttributes,
                reparse_tag: if is_reparse { entry.ReparsePointTag } else { 0 },
                logical_size: unsigned(entry.EndOfFile),
                allocated_size: Some(unsigned(entry.AllocationSize)),
                last_write_100ns: unsigned(entry.LastWriteTime),
                file_id: valid_file_id(entry.FileId.Identifier),
            });
        }
        if entry.NextEntryOffset == 0 {
            return Ok(());
        }
        offset += entry.NextEntryOffset as usize;
    }
}

fn is_dot_entry(name: &[u16]) -> bool {
    const DOT: u16 = b'.' as u16;
    matches!(name, [DOT] | [DOT, DOT])
}

fn list_by_find(dir: &Path) -> Result<Vec<DirEntryInfo>, WinBridgeError> {
    let context = |e: windows::core::Error| WinBridgeError::from_windows(&e, "liệt kê thư mục");
    let pattern: PathBuf = dir.join("*");
    let (handle, mut data) = find_first(&pattern, FIND_FIRST_EX_LARGE_FETCH).map_err(context)?;
    let mut entries = Vec::new();
    loop {
        let name = from_wide(&data.cFileName);
        if name != "." && name != ".." {
            let info = ListedInfo::from_find_data(&data);
            entries.push(DirEntryInfo {
                name,
                attributes: info.attributes,
                reparse_tag: info.reparse_tag,
                logical_size: info.size,
                allocated_size: None,
                last_write_100ns: info.last_write_100ns,
                file_id: None,
            });
        }
        // SAFETY: handle tìm kiếm còn sống; `data` là vùng nhớ hợp lệ.
        if let Err(error) = unsafe { FindNextFileW(handle.0, &mut data) } {
            return if WIN32_ERROR(error_code(&error)) == ERROR_NO_MORE_FILES {
                Ok(entries)
            } else {
                Err(context(error))
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn recall_flags_mean_possible_risk() {
        for flag in [
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_OFFLINE,
        ] {
            assert_eq!(recall_risk_of(flag.0 | 0x20), RecallRisk::Possible);
        }
        assert_eq!(recall_risk_of(0x20), RecallRisk::NoneKnown);
    }

    #[test]
    fn surrogate_bit_separates_links_from_cloud_files() {
        assert!(is_surrogate_tag(0xA000_0003)); // junction
        assert!(is_surrogate_tag(0xA000_000C)); // symlink
        assert!(!is_surrogate_tag(0x9000_701A)); // OneDrive
        assert!(!is_surrogate_tag(0));
    }

    /// Nếu mã lỡ mở handle, kết quả sẽ có `identity` và `allocated_size`.
    #[test]
    fn recall_hint_never_opens_a_handle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("đám mây.txt");
        std::fs::write(&path, b"12345").unwrap();
        for flag in [
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_OFFLINE,
        ] {
            let hint = EntryHint {
                known_attributes: Some(flag.0),
                ..EntryHint::default()
            };
            let meta = inspect_path(&path, hint).unwrap();
            assert_eq!(meta.recall_risk, RecallRisk::Possible);
            assert_eq!(meta.logical_size, 5);
            assert_eq!((meta.allocated_size, meta.identity), (None, None));
            assert_ne!(meta.last_write_100ns, 0);
        }
    }

    #[test]
    fn small_buffer_needs_many_refills_and_matches_fallback() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..150 {
            let body = vec![b'x'; i];
            std::fs::write(dir.path().join(format!("tệp số {i:03}.txt")), body).unwrap();
        }
        std::fs::create_dir(dir.path().join("thư mục con")).unwrap();

        let handle = open_shared(
            dir.path(),
            FILE_LIST_DIRECTORY.0,
            FILE_FLAGS_AND_ATTRIBUTES(0),
        );
        // 1 KiB chỉ chứa được vài mục nên buộc phải nạp lại hàng chục lần.
        let full = list_by_handle(&handle.unwrap(), 1024).unwrap();
        let fallback = list_by_find(dir.path()).unwrap();
        let by_name = |entries: &[DirEntryInfo]| -> BTreeMap<OsString, (u64, bool, u64)> {
            let key = |e: &DirEntryInfo| (e.logical_size, e.is_dir(), e.last_write_100ns);
            entries.iter().map(|e| (e.name.clone(), key(e))).collect()
        };
        assert_eq!(full.len(), 151);
        assert_eq!(by_name(&full), by_name(&fallback));
        assert!(
            fallback
                .iter()
                .all(|e| e.file_id.is_none() && e.allocated_size.is_none())
        );
    }

    #[test]
    fn failures_carry_plain_win32_codes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let code = |result: Result<Vec<DirEntryInfo>, WinBridgeError>| match result {
            Err(WinBridgeError::Os { code, .. }) => code,
            other => panic!("{other:?}"),
        };
        assert_eq!(code(read_dir_entries(&dir.path().join("không có"))), 2);
        assert_eq!(code(read_dir_entries(&dir.path().join(r"không có\con"))), 3);
        assert_eq!(code(read_dir_entries(&file)), 267);
    }

    #[test]
    fn corrupt_directory_buffer_is_rejected() {
        let mut buffer = vec![0u64; 32];
        let name_length_word = offset_of!(FILE_ID_EXTD_DIR_INFO, FileNameLength) / 8;
        buffer[name_length_word] = u64::MAX;
        assert!(parse_directory_buffer(&buffer, &mut Vec::new()).is_err());
        // Độ lệch tới mục kế tiếp trỏ ra ngoài vùng đệm.
        let mut buffer = vec![0u64; 32];
        buffer[0] = 0x1000;
        assert!(parse_directory_buffer(&buffer, &mut Vec::new()).is_err());
    }
}
