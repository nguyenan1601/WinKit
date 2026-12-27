//! Kiểm thử siêu dữ liệu tệp trên hệ thống tệp thật. Chỉ tạo và xóa tệp trong thư mục tạm riêng.
#![cfg(windows)]

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tempfile::TempDir;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{FSCTL_SET_COMPRESSION, FSCTL_SET_SPARSE};
use winkit_win::{
    DirEntryInfo, EntryHint, KnownFolder, RecallRisk, WinPathMeta, entry_hint, inspect_file,
    inspect_path, known_folder, read_dir_entries,
};

const MIB: u64 = 1024 * 1024;

fn temp() -> TempDir {
    tempfile::Builder::new()
        .prefix("winkit-fs-")
        .tempdir()
        .unwrap()
}

fn inspect(path: &Path) -> WinPathMeta {
    inspect_path(path, EntryHint::default()).unwrap()
}

fn junction(link: &Path, target: &Path) {
    let status = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([link, target])
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "không tạo được junction");
}

fn control(file: &File, code: u32, input: Option<&u16>) {
    let mut returned = 0;
    // SAFETY: handle còn sống; bộ đệm vào là một u16 hoặc rỗng, không dùng OVERLAPPED.
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            code,
            input.map(|value| (&raw const *value).cast()),
            input.map_or(0, |_| 2),
            None,
            0,
            Some(&mut returned),
            None,
        )
    }
    .unwrap();
}

/// Thư mục có đường dẫn dài hơn 260 ký tự, trả về ở dạng thường (không có `\\?\`).
fn long_dir(root: &Path) -> PathBuf {
    let mut path = root.to_path_buf();
    while path.as_os_str().len() <= 300 {
        path.push("thư mục có tên khá dài để vượt giới hạn");
    }
    // `create_dir_all` của std tự dùng dạng mở rộng nên tạo được đường dẫn dài.
    fs::create_dir_all(&path).unwrap();
    path
}

fn names(entries: &[DirEntryInfo]) -> BTreeSet<OsString> {
    entries.iter().map(|entry| entry.name.clone()).collect()
}

fn entry<'a>(entries: &'a [DirEntryInfo], name: &str) -> &'a DirEntryInfo {
    entries.iter().find(|entry| entry.name == name).unwrap()
}

#[test]
#[ignore = "cần hệ thống tệp Windows thật"]
fn hardlinks_share_identity_everywhere() {
    let dir = temp();
    let (a, b, c) = (
        dir.path().join("a.txt"),
        dir.path().join("b.txt"),
        dir.path().join("c.txt"),
    );
    fs::write(&a, b"noi dung").unwrap();
    fs::hard_link(&a, &b).unwrap();
    fs::write(&c, b"noi dung").unwrap();

    let [a_id, b_id, c_id] = [&a, &b, &c].map(|p| inspect(p).identity.unwrap());
    assert_eq!(a_id.unique_id, b_id.unique_id);
    assert_eq!(
        (a_id.link_count, b_id.link_count, c_id.link_count),
        (2, 2, 1)
    );
    assert_ne!(a_id.unique_id, c_id.unique_id);

    let entries = read_dir_entries(dir.path()).unwrap();
    let listed = |name| entry(&entries, name).file_id.unwrap();
    assert_eq!(listed("a.txt"), listed("b.txt"));
    assert_ne!(listed("a.txt"), listed("c.txt"));
    // ID khi liệt kê phải so được với ID khi mở tệp.
    assert_eq!(listed("a.txt"), a_id.unique_id.file_id);
}

#[test]
#[ignore = "cần hệ thống tệp Windows thật"]
fn junction_is_name_surrogate_and_not_followed() {
    let dir = temp();
    let target = dir.path().join("đích");
    let link = dir.path().join("liên kết");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("bên trong.txt"), b"x").unwrap();
    junction(&link, &target);

    let meta = inspect(&link);
    assert!(meta.is_reparse_point && meta.is_name_surrogate);
    assert_ne!(meta.identity, inspect(&target).identity);
    assert!(!inspect(&target).is_name_surrogate);

    let entries = read_dir_entries(dir.path()).unwrap();
    let listed = entry(&entries, "liên kết");
    assert!(listed.is_dir() && listed.is_name_surrogate());
    let plain = entry(&entries, "đích");
    assert!(plain.is_dir() && !plain.is_name_surrogate());
    assert_eq!(plain.reparse_tag, 0);
    assert_eq!(
        entry_hint(&link).unwrap().reparse_tag,
        Some(listed.reparse_tag)
    );
    assert_eq!(entry_hint(&target).unwrap().reparse_tag, None);

    // Khi người dùng chủ động mở junction thì phải thấy nội dung đích.
    let inside = read_dir_entries(&link).unwrap();
    assert_eq!(names(&inside), BTreeSet::from(["bên trong.txt".into()]));
}

#[test]
#[ignore = "cần hệ thống tệp Windows thật"]
fn sparse_and_compressed_files_report_real_allocation() {
    let dir = temp();
    let sparse = dir.path().join("sparse.bin");
    let mut file = File::create(&sparse).unwrap();
    control(&file, FSCTL_SET_SPARSE, None);
    file.seek(SeekFrom::Start(64 * MIB - 1)).unwrap();
    file.write_all(&[1]).unwrap();
    // NTFS chỉ cấp phát cụm khi dữ liệu rời bộ nhớ đệm.
    file.sync_all().unwrap();
    drop(file);

    let compressed = dir.path().join("compressed.bin");
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&compressed)
        .unwrap();
    // COMPRESSION_FORMAT_DEFAULT
    control(&file, FSCTL_SET_COMPRESSION, Some(&1));
    file.write_all(&vec![0x41; 4 * MIB as usize]).unwrap();
    file.sync_all().unwrap();
    drop(file);

    let entries = read_dir_entries(dir.path()).unwrap();
    for (path, name, logical) in [
        (&sparse, "sparse.bin", 64 * MIB),
        (&compressed, "compressed.bin", 4 * MIB),
    ] {
        let meta = inspect(path);
        let allocated = meta.allocated_size.unwrap();
        assert_eq!(meta.logical_size, logical, "{name}");
        assert!(
            allocated > 0 && allocated < logical / 2,
            "{name}: {allocated}"
        );
        let listed = entry(&entries, name);
        assert_eq!(listed.logical_size, logical, "{name}");
        assert_eq!(listed.allocated_size, Some(allocated), "{name}");
    }
}

#[test]
#[ignore = "cần hệ thống tệp Windows thật"]
fn read_dir_entries_accepts_long_paths() {
    let root = temp();
    let dir = long_dir(root.path());
    fs::write(dir.join("tệp.txt"), b"12345").unwrap();
    let entries = read_dir_entries(&dir).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "tệp.txt");
    assert_eq!(entries[0].logical_size, 5);
}

#[test]
#[ignore = "cần hệ thống tệp Windows thật"]
fn entry_hint_accepts_long_paths() {
    let root = temp();
    let path = long_dir(root.path()).join("tệp.txt");
    fs::write(&path, b"12345").unwrap();
    let hint = entry_hint(&path).unwrap();
    assert_eq!(hint.logical_size, Some(5));
    assert!(hint.known_attributes.is_some());
}

#[test]
#[ignore = "cần hệ thống tệp Windows thật"]
fn inspect_path_accepts_long_paths() {
    let root = temp();
    let path = long_dir(root.path()).join("tệp.txt");
    fs::write(&path, b"12345").unwrap();
    let meta = inspect(&path);
    assert_eq!(meta.logical_size, 5);
    assert!(meta.identity.is_some());
    let extended = PathBuf::from(format!(r"\\?\{}", path.display()));
    assert_eq!(inspect(&extended), meta);
}

#[test]
#[ignore = "cần hệ thống tệp Windows thật"]
fn exclusively_locked_file_still_has_metadata() {
    let dir = temp();
    let path = dir.path().join("khóa.bin");
    fs::write(&path, vec![0; 5000]).unwrap();
    let locked = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    assert!(File::open(&path).is_err(), "tệp phải đang bị khóa");
    assert_eq!(inspect(&path).logical_size, 5000);
    drop(locked);
}

#[test]
#[ignore = "cần hệ thống tệp Windows thật"]
fn inspect_file_agrees_with_path_and_std() {
    let dir = temp();
    let path = dir.path().join("a.txt");
    fs::write(&path, b"xin chao").unwrap();
    let file = File::open(&path).unwrap();
    let by_handle = inspect_file(&file).unwrap();
    assert_eq!(by_handle, inspect(&path));

    let std_meta = file.metadata().unwrap();
    assert_eq!(by_handle.logical_size, 8);
    assert_eq!(by_handle.file_attributes, std_meta.file_attributes());
    assert_eq!(by_handle.last_write_100ns, std_meta.last_write_time());
    assert_eq!(by_handle.recall_risk, RecallRisk::NoneKnown);

    // Đường dẫn bị thay bằng tệp khác: handle vẫn nói về tệp cũ.
    fs::rename(&path, dir.path().join("cũ.txt")).unwrap();
    fs::write(&path, b"tep moi dai hon").unwrap();
    assert_eq!(inspect_file(&file).unwrap().identity, by_handle.identity);
    assert_ne!(inspect(&path).identity, by_handle.identity);
}

#[test]
#[ignore = "cần hệ thống tệp Windows thật"]
fn entry_hint_agrees_with_std_and_handles_roots() {
    let dir = temp();
    let path = dir.path().join("ẩn.txt");
    fs::write(&path, b"123").unwrap();
    let hint = entry_hint(&path).unwrap();
    let std_meta = fs::metadata(&path).unwrap();
    assert_eq!(hint.known_attributes, Some(std_meta.file_attributes()));
    assert_eq!(hint.logical_size, Some(3));

    let root: PathBuf = dir.path().components().take(2).collect();
    let directory_flag = 0x10;
    assert_ne!(
        entry_hint(&root).unwrap().known_attributes.unwrap() & directory_flag,
        0
    );
    // Ký tự đại diện không được khớp với tệp khác.
    assert!(entry_hint(&dir.path().join("*.txt")).is_err());
    assert!(entry_hint(&dir.path().join("không có")).is_err());
}

#[test]
#[ignore = "tạo 3000 tệp tạm"]
fn large_unicode_directory_is_listed_completely() {
    let dir = temp();
    let mut expected = BTreeSet::new();
    for i in 0..3000 {
        let name = format!("ảnh chụp 日本 🇻🇳 số {i:04} với tên đủ dài để tràn vùng đệm.txt");
        fs::write(dir.path().join(&name), b"").unwrap();
        expected.insert(OsString::from(name));
    }
    let entries = read_dir_entries(dir.path()).unwrap();
    assert_eq!(entries.len(), 3000, "không được trùng hay sót mục");
    assert_eq!(names(&entries), expected);
    let ids: BTreeSet<_> = entries.iter().map(|e| e.file_id.unwrap()).collect();
    assert_eq!(ids.len(), 3000);
}

#[test]
#[ignore = "cần hệ thống tệp Windows thật"]
fn empty_directory_and_drive_root_are_listable() {
    let dir = temp();
    assert_eq!(read_dir_entries(dir.path()).unwrap(), []);
    let root: PathBuf = dir.path().components().take(2).collect();
    assert!(!read_dir_entries(&root).unwrap().is_empty());
}

#[test]
#[ignore = "đọc vị trí thư mục của người dùng thật"]
fn known_folders_resolve_to_absolute_paths() {
    let mut seen = BTreeSet::new();
    for id in [
        KnownFolder::Desktop,
        KnownFolder::Documents,
        KnownFolder::Downloads,
        KnownFolder::Pictures,
        KnownFolder::Music,
        KnownFolder::Videos,
        KnownFolder::LocalAppData,
        KnownFolder::RoamingAppData,
    ] {
        let path = known_folder(id).unwrap();
        assert!(path.is_absolute(), "{id:?}");
        assert!(seen.insert(path), "{id:?} trùng với thư mục khác");
    }
    let expected = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    assert_eq!(known_folder(KnownFolder::LocalAppData).unwrap(), expected);
}

/// Quick Hub tự dựng `DirEntryInfo` trong kiểm thử, nên kiểu này không được là `#[non_exhaustive]`.
#[test]
fn dir_entry_info_can_be_built_outside_the_crate() {
    let cloud = DirEntryInfo {
        name: "a".into(),
        attributes: 0x0040_0400,
        reparse_tag: 0x9000_701A,
        logical_size: 1,
        allocated_size: None,
        last_write_100ns: 0,
        file_id: None,
    };
    assert_eq!(cloud.recall_risk(), RecallRisk::Possible);
    assert!(!cloud.is_dir() && !cloud.is_name_surrogate());
}
