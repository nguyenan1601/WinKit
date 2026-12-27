//! Kiểm thử Thùng rác thật. Mỗi bài chỉ đụng tới tệp do chính nó tạo, tìm lại đúng mục đó theo đường
//! dẫn gốc và tên duy nhất rồi khôi phục. Không bao giờ làm trống Thùng rác hay in tên mục khác.
#![cfg(windows)]

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tempfile::TempDir;
use windows::Win32::Foundation::{HANDLE, PROPERTYKEY};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::FSCTL_SET_SPARSE;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOF_NO_UI, FOLDERID_RecycleBinFolder, FileOperation, IEnumShellItems,
    IFileOperation, IShellItem, IShellItem2, KF_FLAG_DEFAULT, PID_DISPLACED_FROM, PSGUID_DISPLACED,
    SHCreateItemFromParsingName, SHELLSTATEA, SHGetKnownFolderItem, SHGetSetSettings,
    SIGDN_PARENTRELATIVEEDITING, SSF_NOCONFIRMRECYCLE,
};
use windows::core::{Interface, PCWSTR, PWSTR};
use winkit_win::{
    SafeTrash, TrashItemOutcome, TrashRefuseReason, WinBridgeError, WinFileOperationTrash,
    recycle_bin_status,
};

fn temp() -> TempDir {
    tempfile::Builder::new()
        .prefix("winkit-trash-")
        .tempdir()
        .unwrap()
}

fn trash_one(path: &Path) -> TrashItemOutcome {
    let report = WinFileOperationTrash::new().move_to_trash(&[path.to_path_buf()]);
    assert_eq!(report.items.len(), 1);
    report.items.into_iter().next().unwrap()
}

/// `Some(lý do)` nếu máy này không cho phép chạy ca dương mà không hiện hộp thoại hay hạ mức an toàn.
fn positive_case_blocker(path: &Path) -> Option<String> {
    let mut state = SHELLSTATEA::default();
    // SAFETY: chỉ đọc (tham số cuối là false) vào biến cục bộ.
    unsafe { SHGetSetSettings(Some(&mut state), SSF_NOCONFIRMRECYCLE, false) };
    let bits = state._bitfield1;
    // Bit thứ ba của SHELLSTATE là fNoConfirmRecycle.
    if bits & 0b100 == 0 {
        return Some("người dùng bật hộp thoại xác nhận xóa, chạy tiếp sẽ hiện cửa sổ".into());
    }
    match recycle_bin_status(path) {
        Ok(status) if status.max_bytes.is_some() => None,
        Ok(_) => {
            // Kết quả đúng của sản phẩm khi thiếu thiết lập là từ chối, và tệp phải còn nguyên.
            let outcome = trash_one(path);
            assert!(
                matches!(
                    outcome,
                    TrashItemOutcome::Refused {
                        reason: TrashRefuseReason::CapacityUnknown,
                        ..
                    }
                ),
                "{outcome:?}"
            );
            assert!(path.exists());
            Some("ổ chưa có thiết lập BitBucket; đã xác nhận sản phẩm trả CapacityUnknown".into())
        }
        Err(error) => Some(format!("không đọc được Thùng rác: {error}")),
    }
}

macro_rules! skip_if_blocked {
    ($path:expr) => {
        if let Some(reason) = positive_case_blocker($path) {
            eprintln!("BỎ QUA CA DƯƠNG: {reason}");
            return;
        }
    };
}

struct Com;

impl Com {
    fn new() -> Self {
        // SAFETY: cân bằng bằng CoUninitialize trong Drop trên cùng luồng.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
        Self
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: chỉ chạy sau CoInitializeEx thành công trên luồng này.
        unsafe { CoUninitialize() };
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn take(text: PWSTR) -> OsString {
    // SAFETY: chuỗi do shell cấp phát, kết thúc bằng NUL, thuộc về mình.
    unsafe {
        let owned = OsString::from_wide(text.as_wide());
        CoTaskMemFree(Some(text.0.cast()));
        owned
    }
}

/// Tìm mục trong Thùng rác có đúng thư mục gốc và đúng tên. Tên các mục khác không rời khỏi hàm này.
fn find_in_bin(original: &Path) -> Vec<IShellItem> {
    let displaced_from = PROPERTYKEY {
        fmtid: PSGUID_DISPLACED,
        pid: PID_DISPLACED_FROM,
    };
    let parent = original.parent().unwrap().as_os_str();
    let name = original.file_name().unwrap();
    let mut found = Vec::new();
    // SAFETY: COM đã khởi tạo trên luồng này; mọi interface là biến cục bộ; chỉ đọc.
    unsafe {
        let bin: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None).unwrap();
        let items: IEnumShellItems = bin.BindToHandler(None, &BHID_EnumItems).unwrap();
        loop {
            let mut slot = [None];
            let mut fetched = 0;
            if items.Next(&mut slot, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = slot[0].take() else { break };
            let Ok(details) = item.cast::<IShellItem2>() else {
                continue;
            };
            let Ok(from) = details.GetString(&displaced_from).map(take) else {
                continue;
            };
            // Tên hiển thị có thể thiếu phần mở rộng tùy thiết lập Explorer; dạng "editing" thì không.
            let Ok(display) = item.GetDisplayName(SIGDN_PARENTRELATIVEEDITING).map(take) else {
                continue;
            };
            let same_name = display == name || Path::new(name).file_stem() == Some(&display);
            if from == parent && same_name {
                found.push(item);
            }
        }
    }
    found
}

/// Khôi phục đúng một mục do bài kiểm thử tạo về chỗ cũ.
fn restore(original: &Path) {
    let _com = Com::new();
    let items = find_in_bin(original);
    assert_eq!(items.len(), 1, "phải thấy đúng một mục trong Thùng rác");
    assert!(!original.exists(), "không được ghi đè tệp đang có");
    let parent = wide(original.parent().unwrap());
    let name = wide(Path::new(original.file_name().unwrap()));
    // SAFETY: COM đã khởi tạo; các chuỗi kết thúc bằng NUL và sống tới hết khối; chỉ di chuyển đúng
    // mục vừa đối chiếu, về thư mục tạm của bài kiểm thử.
    unsafe {
        let folder: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(parent.as_ptr()), None).unwrap();
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).unwrap();
        operation.SetOperationFlags(FOF_NO_UI).unwrap();
        operation
            .MoveItem(&items[0], &folder, PCWSTR(name.as_ptr()), None)
            .unwrap();
        operation.PerformOperations().unwrap();
        assert!(!operation.GetAnyOperationsAborted().unwrap().as_bool());
    }
    drop(items);
    assert!(
        find_in_bin(original).is_empty(),
        "mục vẫn còn trong Thùng rác"
    );
}

#[test]
#[ignore = "dùng Thùng rác thật"]
fn recycled_file_can_be_restored_byte_for_byte() {
    let dir = temp();
    let path = dir
        .path()
        .join(format!("winkit khôi phục {}.bin", std::process::id()));
    let content: Vec<u8> = (0..100_000u32).flat_map(|i| i.to_le_bytes()).collect();
    fs::write(&path, &content).unwrap();
    skip_if_blocked!(&path);

    let outcome = trash_one(&path);
    assert_eq!(
        outcome,
        TrashItemOutcome::Recycled {
            path: path.clone(),
            logical_bytes: content.len() as u64
        }
    );
    assert!(!path.exists());
    restore(&path);
    assert_eq!(fs::read(&path).unwrap(), content);
}

#[test]
#[ignore = "dùng Thùng rác thật"]
fn extended_prefix_is_accepted() {
    let dir = temp();
    let path = dir
        .path()
        .join(format!("winkit-extended-{}.txt", std::process::id()));
    fs::write(&path, b"abc").unwrap();
    skip_if_blocked!(&path);
    let extended = PathBuf::from(format!(r"\\?\{}", path.display()));
    let outcome = trash_one(&extended);
    let expected = TrashItemOutcome::Recycled {
        path: extended,
        logical_bytes: 3,
    };
    assert_eq!(outcome, expected);
    restore(&path);
    assert_eq!(fs::read(&path).unwrap(), b"abc");
}

#[test]
#[ignore = "dùng Thùng rác thật"]
fn html_companion_folder_survives() {
    let dir = temp();
    let page = dir.path().join("page.htm");
    let companion = dir.path().join("page_files");
    fs::create_dir(&companion).unwrap();
    fs::write(companion.join("style.css"), b"body{}").unwrap();
    fs::write(&page, b"<html></html>").unwrap();
    skip_if_blocked!(&page);

    let outcome = trash_one(&page);
    let survived = fs::read(companion.join("style.css"));
    if matches!(outcome, TrashItemOutcome::Recycled { .. }) {
        restore(&page);
    }
    assert!(
        matches!(outcome, TrashItemOutcome::Recycled { .. }),
        "{outcome:?}"
    );
    assert_eq!(survived.unwrap(), b"body{}");
}

#[test]
#[ignore = "dùng Thùng rác thật"]
fn mixed_batch_reports_each_file_and_keeps_order() {
    let dir = temp();
    let local = dir
        .path()
        .join(format!("winkit-mixed-{}.txt", std::process::id()));
    fs::write(&local, b"local").unwrap();
    skip_if_blocked!(&local);
    let unc = PathBuf::from(r"\\localhost\winkit-khong-ton-tai\a.txt");
    let missing = dir.path().join("không có.txt");

    let report =
        WinFileOperationTrash::new().move_to_trash(&[unc.clone(), local.clone(), missing.clone()]);
    if matches!(report.items[1], TrashItemOutcome::Recycled { .. }) {
        restore(&local);
    }
    assert_eq!(
        report.items[0],
        TrashItemOutcome::Refused {
            path: unc,
            reason: TrashRefuseReason::UnsupportedDriveOrUnc
        }
    );
    let recycled = TrashItemOutcome::Recycled {
        path: local.clone(),
        logical_bytes: 5,
    };
    assert_eq!(report.items[1], recycled);
    assert!(
        matches!(&report.items[2], TrashItemOutcome::Failed { path, hresult, .. }
            if *path == missing && *hresult as u32 == 0x8007_0002),
        "{:?}",
        report.items[2]
    );
    assert_eq!(report.total_recycled_bytes, 5);
    assert_eq!(fs::read(&local).unwrap(), b"local");
}

#[test]
#[ignore = "tạo tệp sparse lớn hơn hạn mức Thùng rác"]
fn over_quota_sparse_file_is_refused_and_survives() {
    let dir = temp();
    let path = dir.path().join("quá hạn mức.bin");
    let file = File::create(&path).unwrap();
    // SAFETY: handle còn sống, FSCTL_SET_SPARSE không cần bộ đệm.
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            FSCTL_SET_SPARSE,
            None,
            0,
            None,
            0,
            Some(&mut 0),
            None,
        )
    }
    .unwrap();
    let Some(max_bytes) = recycle_bin_status(&path).unwrap().max_bytes else {
        drop(file);
        let reason = positive_case_blocker(&path);
        eprintln!("BỎ QUA: không biết hạn mức nên không tạo được ca vượt mức ({reason:?})");
        return;
    };
    file.set_len(max_bytes).unwrap();
    drop(file);

    assert_eq!(
        trash_one(&path),
        TrashItemOutcome::Refused {
            path: path.clone(),
            reason: TrashRefuseReason::ExceedsRecycleBinQuota {
                file_bytes: max_bytes,
                max_bytes
            }
        }
    );
    assert_eq!(fs::metadata(&path).unwrap().len(), max_bytes);
}

#[test]
#[ignore = "dùng IFileOperation thật"]
fn locked_file_fails_and_survives() {
    let dir = temp();
    let path = dir.path().join("đang khóa.txt");
    fs::write(&path, b"giu nguyen").unwrap();
    skip_if_blocked!(&path);
    let locked = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let outcome = trash_one(&path);
    drop(locked);
    assert!(
        matches!(outcome, TrashItemOutcome::Failed { .. }),
        "{outcome:?}"
    );
    assert_eq!(fs::read(&path).unwrap(), b"giu nguyen");
}

#[test]
#[ignore = "tạo junction thật"]
fn directories_and_links_are_refused_and_untouched() {
    let dir = temp();
    let target = dir.path().join("target");
    let link = dir.path().join("link");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("a.txt"), b"a").unwrap();
    let status = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([&link, &target])
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());

    let report = WinFileOperationTrash::new().move_to_trash(&[target.clone(), link.clone()]);
    let refused = |path: &Path, reason| TrashItemOutcome::Refused {
        path: path.to_path_buf(),
        reason,
    };
    assert_eq!(
        report.items,
        [
            refused(&target, TrashRefuseReason::NotRegularFile),
            refused(&link, TrashRefuseReason::ReparsePointOrSymlink)
        ]
    );
    assert_eq!(fs::read(link.join("a.txt")).unwrap(), b"a");
}

#[test]
#[ignore = "đọc mức sử dụng Thùng rác thật"]
fn recycle_bin_status_reads_real_volume() {
    let dir = temp();
    let status = recycle_bin_status(dir.path()).unwrap();
    // Đường dẫn dài và tệp chưa tồn tại vẫn phải quy về đúng ổ.
    let deep = dir.path().join("x".repeat(200)).join("y".repeat(200));
    assert_eq!(recycle_bin_status(&deep).unwrap(), status);
    match status.max_bytes {
        Some(max) => assert!(max > 0),
        None => eprintln!("LƯU Ý: ổ này chưa có thiết lập BitBucket nên không rõ hạn mức"),
    }
    if status.item_count == 0 {
        assert_eq!(status.used_bytes, 0);
    }
    let unc = recycle_bin_status(Path::new(r"\\localhost\winkit-khong-ton-tai\a"));
    assert!(matches!(unc, Err(WinBridgeError::Os { .. })), "{unc:?}");
}
