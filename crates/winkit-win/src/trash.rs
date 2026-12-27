//! Chuyển tệp vào Thùng rác với năm lớp phòng vệ, không bao giờ cố ý xóa vĩnh viễn.
//!
//! Windows vẫn có thể xóa thẳng một tệp dù đã yêu cầu Thùng rác (tệp quá hạn mức, ổ mạng). Vì vậy mã
//! ở đây từ chối ngay khi không chắc chắn, và chỉ báo thành công khi thấy mục mới trong Thùng rác.

use std::fmt;
use std::os::windows::ffi::OsStrExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::E_ABORT;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NO_CONNECTED_ELEMENTS, FOF_NOERRORUI, FOF_SILENT,
    FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE,
    FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
    IShellItem, SHCreateItemFromParsingName, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{Error, HRESULT, PCWSTR, Ref};

use crate::WinBridgeError;
use crate::fs_meta::{
    RecallRisk, has, inspect_handle, listed_info, open_for_metadata, recall_risk_of,
};
use crate::sta::LazyWorker;
use crate::util::{lock, strip_extended, wide};
use crate::volume::{Volume, recycle_bin_settings, volume_guid_of};

/// Kết quả cho từng tệp khi chuyển vào Thùng rác.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashItemOutcome {
    /// Đã nằm trong Thùng rác: Windows báo thành công **và** trả về mục mới tạo.
    Recycled { path: PathBuf, logical_bytes: u64 },
    /// Bị từ chối trước khi xóa; tệp gốc còn nguyên.
    Refused {
        path: PathBuf,
        reason: TrashRefuseReason,
    },
    /// Thao tác lỗi, ví dụ tệp đang bị khóa.
    Failed {
        path: PathBuf,
        hresult: i32,
        detail: String,
    },
    /// Chưa được xử lý, hoặc người dùng đã từ chối trong hộp thoại của Windows.
    Cancelled { path: PathBuf },
    /// NGHIÊM TRỌNG: Windows báo đã xóa nhưng không tạo mục nào trong Thùng rác.
    PermanentlyDeleted { path: PathBuf },
    /// Tín hiệu mâu thuẫn hoặc thiếu; không biết chắc tệp đang ở đâu.
    Indeterminate { path: PathBuf, detail: String },
}

/// Lý do từ chối chuyển tệp vào Thùng rác.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashRefuseReason {
    NotRegularFile,
    UnsupportedDriveOrUnc,
    ReparsePointOrSymlink,
    CloudPlaceholder,
    RecycleBinDisabled,
    ExceedsRecycleBinQuota {
        file_bytes: u64,
        max_bytes: u64,
    },
    /// Không đọc được thiết lập Thùng rác của ổ, nên không thể bảo đảm tệp sẽ vào đó.
    CapacityUnknown,
    PreDeleteVetoed,
}

/// Kết quả cả lô, `items` theo đúng thứ tự đường dẫn đầu vào.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashBatchReport {
    pub items: Vec<TrashItemOutcome>,
    /// Chỉ cộng các mục `Recycled`. Dung lượng ổ chưa được giải phóng cho tới khi làm trống Thùng rác.
    pub total_recycled_bytes: u64,
}

pub trait SafeTrash: Send + Sync {
    /// Chuyển từng tệp vào Thùng rác. Hàm chặn luồng gọi cho tới khi xong cả lô.
    fn move_to_trash(&self, paths: &[PathBuf]) -> TrashBatchReport;
}

/// [`SafeTrash`] dựa trên `IFileOperation`, chạy trên một luồng STA riêng.
///
/// Luồng được tạo ở lần dùng đầu tiên và được join khi drop.
pub struct WinFileOperationTrash {
    worker: LazyWorker,
}

impl Default for WinFileOperationTrash {
    fn default() -> Self {
        Self {
            worker: LazyWorker::new("winkit-win-trash"),
        }
    }
}

impl fmt::Debug for WinFileOperationTrash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WinFileOperationTrash")
            .finish_non_exhaustive()
    }
}

impl WinFileOperationTrash {
    pub fn new() -> Self {
        Self::default()
    }

    fn run_batch(
        &self,
        paths: &[PathBuf],
        process: impl FnMut(&Path) -> TrashItemOutcome + Send + 'static,
    ) -> TrashBatchReport {
        if paths.is_empty() {
            return report(Vec::new());
        }
        let (progress, received) = mpsc::channel();
        let batch = paths.to_vec();
        match self
            .worker
            .submit(move || process_batch(&batch, &progress, process))
        {
            Ok(()) => {
                let (report, completed) = collect_batch(paths, &received);
                if !completed {
                    // Kênh đóng trước khi luồng kịp thoát hẳn; join nó để lô sau không gửi nhầm vào đó.
                    self.worker.retire();
                }
                report
            }
            // Chưa tệp nào được động tới.
            Err(error) => report(paths.iter().map(|path| failed(path, &error)).collect()),
        }
    }
}

impl SafeTrash for WinFileOperationTrash {
    fn move_to_trash(&self, paths: &[PathBuf]) -> TrashBatchReport {
        self.run_batch(paths, trash_one)
    }
}

// ---------------------------------------------------------------------------------------------
// Điều phối lô

enum Progress {
    Started,
    Finished(TrashItemOutcome),
}

fn process_batch(
    paths: &[PathBuf],
    progress: &Sender<Progress>,
    mut process: impl FnMut(&Path) -> TrashItemOutcome,
) {
    let mut stopped = false;
    for path in paths {
        let outcome = if stopped {
            TrashItemOutcome::Cancelled { path: path.clone() }
        } else {
            // Báo trước khi bắt đầu để bên gọi biết tệp nào dở dang nếu luồng này chết.
            let _ = progress.send(Progress::Started);
            process(path)
        };
        stopped |= matches!(
            outcome,
            TrashItemOutcome::PermanentlyDeleted { .. } | TrashItemOutcome::Indeterminate { .. }
        );
        let _ = progress.send(Progress::Finished(outcome));
    }
}

/// `false` ở phần tử thứ hai nghĩa là luồng xóa đã dừng trước khi xong lô.
fn collect_batch(paths: &[PathBuf], received: &Receiver<Progress>) -> (TrashBatchReport, bool) {
    let mut items = Vec::with_capacity(paths.len());
    let mut in_flight = false;
    for progress in received {
        match progress {
            Progress::Started => in_flight = true,
            Progress::Finished(outcome) => {
                in_flight = false;
                items.push(outcome);
            }
        }
    }
    let completed = items.len() == paths.len();
    // Kênh đóng sớm nghĩa là luồng xóa đã chết.
    if in_flight && let Some(path) = paths.get(items.len()) {
        tracing::error!("luồng xóa dừng giữa chừng, không rõ tệp cuối đã được chuyển hay chưa");
        items.push(TrashItemOutcome::Indeterminate {
            path: path.clone(),
            detail: "luồng xóa dừng giữa chừng".into(),
        });
    }
    for path in &paths[items.len()..] {
        items.push(TrashItemOutcome::Cancelled { path: path.clone() });
    }
    (report(items), completed)
}

fn report(items: Vec<TrashItemOutcome>) -> TrashBatchReport {
    let total_recycled_bytes = items
        .iter()
        .map(|item| match item {
            TrashItemOutcome::Recycled { logical_bytes, .. } => *logical_bytes,
            _ => 0,
        })
        .sum();
    TrashBatchReport {
        items,
        total_recycled_bytes,
    }
}

fn failed(path: &Path, error: &WinBridgeError) -> TrashItemOutcome {
    let hresult = match error {
        // Mã Win32 thuần được đổi về HRESULT; HRESULT có sẵn thì giữ nguyên.
        WinBridgeError::Os { code, .. } if *code <= 0xFFFF => HRESULT::from_win32(*code),
        WinBridgeError::Os { code, .. } => HRESULT(*code as i32),
        _ => E_ABORT,
    };
    TrashItemOutcome::Failed {
        path: path.to_path_buf(),
        hresult: hresult.0,
        detail: error.to_string(),
    }
}

// ---------------------------------------------------------------------------------------------
// Lớp 1 và 2: tiền kiểm

enum Rejection {
    Refused(TrashRefuseReason),
    Failed(WinBridgeError),
}

impl From<TrashRefuseReason> for Rejection {
    fn from(reason: TrashRefuseReason) -> Self {
        Self::Refused(reason)
    }
}

/// Tệp đã qua tiền kiểm, với đường dẫn ở dạng shell hiểu được.
struct Candidate {
    shell_path: PathBuf,
    logical_bytes: u64,
}

/// Kiểm tra chỉ dựa trên chữ của đường dẫn, không chạm vào ổ đĩa.
fn check_path_text(path: &Path) -> Result<PathBuf, TrashRefuseReason> {
    let is_verbatim = match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => false,
            Prefix::VerbatimDisk(_) => true,
            _ => return Err(TrashRefuseReason::UnsupportedDriveOrUnc),
        },
        _ => return Err(TrashRefuseReason::UnsupportedDriveOrUnc),
    };
    let stripped = strip_extended(path);
    if !stripped.has_root() {
        // Dạng "C:tệp" phụ thuộc thư mục hiện tại của từng ổ.
        return Err(TrashRefuseReason::UnsupportedDriveOrUnc);
    }
    let units: Vec<u16> = stripped.as_os_str().encode_wide().collect();
    let contains = |c: char| units[2..].contains(&(c as u16));
    // Dấu hai chấm sau ký tự ổ đĩa là alternate data stream; NUL sẽ cắt cụt đường dẫn.
    if contains(':') || contains('\0') || (is_verbatim && contains('/')) {
        return Err(TrashRefuseReason::NotRegularFile);
    }
    let clean: PathBuf = stripped.components().collect();
    if clean.file_name().is_none() {
        return Err(TrashRefuseReason::NotRegularFile);
    }
    // Shell sẽ tự chuẩn hóa ("a." thành "a", "..", tên thiết bị). Nếu kết quả khác với đường dẫn được
    // yêu cầu thì có thể xóa nhầm tệp khác, nên từ chối.
    match std::path::absolute(&clean) {
        Ok(absolute) if absolute.as_os_str() == clean.as_os_str() => Ok(clean),
        _ => Err(TrashRefuseReason::NotRegularFile),
    }
}

/// `IO_REPARSE_TAG_CLOUD` và 15 biến thể của nó.
fn is_cloud_tag(tag: u32) -> bool {
    tag & 0xFFFF_0FFF == 0x9000_001A
}

fn check_attributes(attributes: u32, reparse_tag: u32) -> Result<(), TrashRefuseReason> {
    if recall_risk_of(attributes) != RecallRisk::NoneKnown {
        Err(TrashRefuseReason::CloudPlaceholder)
    } else if has(attributes, FILE_ATTRIBUTE_REPARSE_POINT) {
        if is_cloud_tag(reparse_tag) {
            Err(TrashRefuseReason::CloudPlaceholder)
        } else {
            Err(TrashRefuseReason::ReparsePointOrSymlink)
        }
    } else if has(attributes, FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_DEVICE) {
        Err(TrashRefuseReason::NotRegularFile)
    } else {
        Ok(())
    }
}

fn precheck(path: &Path) -> Result<Candidate, Rejection> {
    let shell_path = check_path_text(path)?;
    let volume =
        Volume::containing(&shell_path).map_err(|_| TrashRefuseReason::UnsupportedDriveOrUnc)?;
    if !volume.is_fixed() {
        return Err(TrashRefuseReason::UnsupportedDriveOrUnc.into());
    }

    // Xem thuộc tính từ thư mục cha trước: mở handle vào tệp đám mây có thể kéo nó về máy.
    let listed = listed_info(&shell_path).map_err(Rejection::Failed)?;
    check_attributes(listed.attributes, listed.reparse_tag)?;
    let file = open_for_metadata(&shell_path).map_err(|e| {
        Rejection::Failed(WinBridgeError::from_windows(
            &e,
            "mở tệp để kiểm tra trước khi xóa",
        ))
    })?;
    // Kiểm lại trên chính handle, phòng khi tệp vừa bị thay.
    let meta = inspect_handle(&file).map_err(Rejection::Failed)?;
    check_attributes(meta.file_attributes, listed.reparse_tag)?;

    // Nếu một thư mục cha là junction sang ổ khác, không rõ Windows sẽ dùng Thùng rác của ổ nào.
    let guid = volume
        .guid()
        .map_err(|_| TrashRefuseReason::CapacityUnknown)?;
    let actual = volume_guid_of(&file).map_err(|_| TrashRefuseReason::CapacityUnknown)?;
    if guid != actual {
        return Err(TrashRefuseReason::CapacityUnknown.into());
    }
    let settings = recycle_bin_settings(&guid).ok_or(TrashRefuseReason::CapacityUnknown)?;
    if settings.disabled {
        return Err(TrashRefuseReason::RecycleBinDisabled.into());
    }
    let file_bytes = meta.logical_size.max(meta.allocated_size.unwrap_or(0));
    if file_bytes >= settings.max_bytes {
        return Err(TrashRefuseReason::ExceedsRecycleBinQuota {
            file_bytes,
            max_bytes: settings.max_bytes,
        }
        .into());
    }
    Ok(Candidate {
        shell_path,
        logical_bytes: meta.logical_size,
    })
}

// ---------------------------------------------------------------------------------------------
// Lớp 3, 4 và 5: IFileOperation

/// Cố ý KHÔNG có `FOF_NOCONFIRMATION`: cờ đó tự trả lời "Có" cho cảnh báo xóa vĩnh viễn.
const OPERATION_FLAGS: FILEOPERATION_FLAGS = FILEOPERATION_FLAGS(
    FOFX_RECYCLEONDELETE.0
        | FOFX_ADDUNDORECORD.0
        | FOF_ALLOWUNDO.0
        | FOF_NO_CONNECTED_ELEMENTS.0
        | FOF_WANTNUKEWARNING.0
        | FOF_SILENT.0
        | FOF_NOERRORUI.0
        | FOFX_EARLYFAILURE.0,
);

/// `COPYENGINE_E_USER_CANCELLED`: người dùng bấm "Không" trong hộp thoại xác nhận.
const USER_CANCELLED: HRESULT = HRESULT(0x8027_0000_u32 as i32);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SinkLog {
    vetoed: bool,
    panicked: bool,
    /// `(hrDelete, có mục mới trong Thùng rác)` của từng lần `PostDeleteItem`.
    post_delete: Vec<(HRESULT, bool)>,
}

#[windows::core::implement(IFileOperationProgressSink)]
struct DeleteSink {
    log: Arc<Mutex<SinkLog>>,
}

impl DeleteSink {
    /// Panic không được vượt qua biên COM; nếu xảy ra thì hủy thao tác.
    fn guarded(
        &self,
        body: impl FnOnce(&mut SinkLog) -> windows::core::Result<()>,
    ) -> windows::core::Result<()> {
        catch_unwind(AssertUnwindSafe(|| body(&mut lock(&self.log)))).unwrap_or_else(|_| {
            lock(&self.log).panicked = true;
            Err(E_ABORT.into())
        })
    }
}

/// Windows chỉ đặt cờ này khi tệp thật sự sẽ vào Thùng rác.
fn will_recycle(flags: u32) -> bool {
    flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0
}

impl IFileOperationProgressSink_Impl for DeleteSink_Impl {
    fn PreDeleteItem(&self, flags: u32, _item: Ref<IShellItem>) -> windows::core::Result<()> {
        self.guarded(|log| {
            if will_recycle(flags) {
                Ok(())
            } else {
                log.vetoed = true;
                Err(E_ABORT.into())
            }
        })
    }

    fn PostDeleteItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        result: HRESULT,
        created: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        self.guarded(|log| {
            log.post_delete.push((result, created.is_some()));
            Ok(())
        })
    }

    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _result: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Mọi tín hiệu thu được sau khi `PerformOperations` đã chạy.
#[derive(Debug)]
struct Signals {
    log: SinkLog,
    performed: Result<(), Error>,
    aborted: Option<bool>,
    /// `None` khi không kiểm tra được.
    source_exists: Option<bool>,
}

/// Lỗi trả về ở đây luôn xảy ra trước `PerformOperations`, tức là chưa có gì bị xóa.
fn delete_with_shell(path: &Path) -> Result<Signals, WinBridgeError> {
    let context = |step: &'static str| move |e: Error| WinBridgeError::from_windows(&e, step);
    let name = wide(path.as_os_str())?;
    let log = Arc::new(Mutex::new(SinkLog::default()));
    // Mọi con trỏ COM bên dưới là biến cục bộ, nên được thả trước khi luồng STA gọi CoUninitialize.
    let sink: IFileOperationProgressSink = DeleteSink {
        log: Arc::clone(&log),
    }
    .into();
    // SAFETY: COM đã ở chế độ STA trên luồng này; mọi interface được tạo, dùng và thả tại đây; `name`
    // kết thúc bằng NUL và sống tới hết hàm.
    let (performed, aborted) = unsafe {
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
            .map_err(context("tạo IFileOperation"))?;
        operation
            .SetOperationFlags(OPERATION_FLAGS)
            .map_err(context("đặt cờ an toàn"))?;
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)
            .map_err(context("tìm tệp trong shell"))?;
        let cookie = operation
            .Advise(&sink)
            .map_err(context("gắn bộ theo dõi xóa"))?;
        operation
            .DeleteItem(&item, None)
            .map_err(context("xếp lệnh xóa"))?;
        let performed = operation.PerformOperations();
        let aborted = operation
            .GetAnyOperationsAborted()
            .ok()
            .map(|b| b.as_bool());
        let _ = operation.Unadvise(cookie);
        (performed, aborted)
    };
    let source_exists = match listed_info(path) {
        Ok(_) => Some(true),
        Err(WinBridgeError::Os { code: 2 | 3, .. }) => Some(false),
        Err(_) => None,
    };
    let log = lock(&log).clone();
    Ok(Signals {
        log,
        performed,
        aborted,
        source_exists,
    })
}

/// Chỉ kết luận `Recycled` khi mọi tín hiệu đều khớp.
fn classify(path: &Path, logical_bytes: u64, signals: &Signals) -> TrashItemOutcome {
    let path = path.to_path_buf();
    let indeterminate = |path, why: &str| TrashItemOutcome::Indeterminate {
        path,
        detail: format!("{why}: {signals:?}"),
    };
    if signals.log.panicked {
        return indeterminate(path, "bộ theo dõi xóa gặp lỗi nội bộ");
    }
    match signals.log.post_delete.as_slice() {
        [(result, true)] if result.is_ok() => {
            if !signals.log.vetoed
                && signals.performed.is_ok()
                && signals.aborted == Some(false)
                && signals.source_exists != Some(true)
            {
                TrashItemOutcome::Recycled {
                    path,
                    logical_bytes,
                }
            } else {
                indeterminate(path, "tín hiệu mâu thuẫn dù đã có mục trong Thùng rác")
            }
        }
        [(result, false)] if result.is_ok() => {
            // Shell có mã "thành công" cho cả trường hợp bỏ qua tệp; tệp còn đó thì chưa bị xóa.
            if signals.source_exists == Some(true) {
                indeterminate(path, "Windows báo đã xóa nhưng tệp vẫn còn")
            } else {
                TrashItemOutcome::PermanentlyDeleted { path }
            }
        }
        [] | [_] if signals.source_exists != Some(true) => indeterminate(
            path,
            "thao tác không thành công nhưng không còn thấy tệp gốc",
        ),
        [] | [_] if signals.log.vetoed => TrashItemOutcome::Refused {
            path,
            reason: TrashRefuseReason::PreDeleteVetoed,
        },
        [(USER_CANCELLED, _)] => TrashItemOutcome::Cancelled { path },
        [(result, _)] => failed_with(path, *result),
        [] => match &signals.performed {
            Err(error) if error.code() == USER_CANCELLED => TrashItemOutcome::Cancelled { path },
            Err(error) => failed_with(path, error.code()),
            Ok(()) => indeterminate(path, "Windows không báo kết quả xóa"),
        },
        _ => indeterminate(path, "Windows báo kết quả nhiều lần cho một tệp"),
    }
}

fn failed_with(path: PathBuf, result: HRESULT) -> TrashItemOutcome {
    TrashItemOutcome::Failed {
        path,
        hresult: result.0,
        detail: result.message(),
    }
}

fn trash_one(path: &Path) -> TrashItemOutcome {
    let candidate = match precheck(path) {
        Ok(candidate) => candidate,
        Err(Rejection::Refused(reason)) => {
            return TrashItemOutcome::Refused {
                path: path.to_path_buf(),
                reason,
            };
        }
        Err(Rejection::Failed(error)) => return failed(path, &error),
    };
    let outcome = match delete_with_shell(&candidate.shell_path) {
        Ok(signals) => classify(path, candidate.logical_bytes, &signals),
        Err(error) => failed(path, &error),
    };
    match &outcome {
        TrashItemOutcome::PermanentlyDeleted { path } => {
            tracing::error!(path = %path.display(), "Windows đã xóa vĩnh viễn tệp, dừng cả lô");
        }
        TrashItemOutcome::Indeterminate { path, detail } => {
            tracing::error!(path = %path.display(), detail, "không rõ kết quả xóa, dừng cả lô");
        }
        _ => {}
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{E_FAIL, S_OK, WIN32_ERROR};
    use windows::Win32::UI::Shell::FOF_NOCONFIRMATION;

    const P: &str = r"C:\a\b.txt";

    fn text(path: &str) -> Result<String, TrashRefuseReason> {
        check_path_text(Path::new(path)).map(|p| p.display().to_string())
    }

    #[test]
    fn local_paths_are_accepted_and_stripped() {
        assert_eq!(text(P).unwrap(), P);
        assert_eq!(text(r"\\?\C:\a\b.txt").unwrap(), P);
        assert_eq!(text("C:/a/b.txt").unwrap(), P);
        let long = format!(r"C:\{}\b.txt", vec!["thư mục dài"; 40].join(r"\"));
        assert_eq!(text(&format!(r"\\?\{long}")).unwrap(), long);
    }

    #[test]
    fn non_local_paths_are_refused() {
        for path in [
            r"\\server\share\a.txt",
            r"\\?\UNC\server\share\a.txt",
            r"\\?\unc\server\share\a.txt",
            "//server/share/a.txt",
            r"\\.\PhysicalDrive0",
            r"\\?\Volume{571c439b-acd8-4910-9d05-b13ec88ab798}\a.txt",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\a.txt",
            r"\??\C:\a.txt",
            "a.txt",
            r"..\a.txt",
            r"\a.txt",
            "C:a.txt",
            "",
        ] {
            assert_eq!(
                text(path),
                Err(TrashRefuseReason::UnsupportedDriveOrUnc),
                "{path}"
            );
        }
    }

    #[test]
    fn streams_roots_and_ambiguous_names_are_refused() {
        for path in [
            r"C:\a.txt:stream",
            r"C:\a.txt::$DATA",
            r"\\?\C:\a.txt:stream",
            r"C:\",
            r"\\?\C:\",
            "C:\\a\0b.txt",
            r"C:\a\..\b.txt",
            // Shell sẽ hiểu thành "C:\a\b", tức là một tệp khác.
            r"\\?\C:\a\b.",
            r"\\?\C:\a\b ",
            r"\\?\C:\a/b",
        ] {
            assert_eq!(
                text(path),
                Err(TrashRefuseReason::NotRegularFile),
                "{path:?}"
            );
        }
    }

    #[test]
    fn attributes_decide_refusal_reason() {
        const REPARSE: u32 = 0x400;
        assert_eq!(check_attributes(0x20, 0), Ok(()));
        assert_eq!(
            check_attributes(0x10, 0),
            Err(TrashRefuseReason::NotRegularFile)
        );
        // Junction là thư mục nhưng lý do chính xác phải là reparse point.
        for (attributes, tag) in [(REPARSE | 0x10, 0xA000_0003), (REPARSE, 0xA000_000C)] {
            assert_eq!(
                check_attributes(attributes, tag),
                Err(TrashRefuseReason::ReparsePointOrSymlink)
            );
        }
        for (attributes, tag) in [
            (REPARSE, 0x9000_701A),
            (0x40_0000, 0),
            (0x4_0000, 0),
            (0x1000, 0),
        ] {
            assert_eq!(
                check_attributes(attributes, tag),
                Err(TrashRefuseReason::CloudPlaceholder)
            );
        }
    }

    #[test]
    fn directories_and_missing_files_never_reach_the_shell() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            precheck(dir.path()),
            Err(Rejection::Refused(TrashRefuseReason::NotRegularFile))
        ));
        assert!(matches!(
            precheck(&dir.path().join("không có")),
            Err(Rejection::Failed(WinBridgeError::Os { code: 2, .. }))
        ));
    }

    #[test]
    fn operation_flags_never_suppress_confirmation() {
        assert_eq!(OPERATION_FLAGS.0 & FOF_NOCONFIRMATION.0, 0);
        for flag in [
            FOFX_RECYCLEONDELETE,
            FOF_WANTNUKEWARNING,
            FOF_NO_CONNECTED_ELEMENTS,
        ] {
            assert_ne!(OPERATION_FLAGS.0 & flag.0, 0);
        }
    }

    #[test]
    fn sink_vetoes_when_recycle_flag_is_missing() {
        let log = Arc::new(Mutex::new(SinkLog::default()));
        let sink: IFileOperationProgressSink = DeleteSink {
            log: Arc::clone(&log),
        }
        .into();
        // SAFETY: gọi trực tiếp lên đối tượng COM cục bộ, tham số null hợp lệ với sink này.
        unsafe {
            assert!(sink.PreDeleteItem(0x80, None).is_ok());
            assert!(!lock(&log).vetoed);
            assert_eq!(sink.PreDeleteItem(0x2, None).unwrap_err().code(), E_ABORT);
            sink.PostDeleteItem(0, None, E_ABORT, None).unwrap();
        }
        let log = lock(&log).clone();
        assert!(log.vetoed);
        assert_eq!(log.post_delete, [(E_ABORT, false)]);
    }

    fn signals(post_delete: &[(HRESULT, bool)], source_exists: bool) -> Signals {
        Signals {
            log: SinkLog {
                post_delete: post_delete.to_vec(),
                ..SinkLog::default()
            },
            performed: Ok(()),
            aborted: Some(false),
            source_exists: Some(source_exists),
        }
    }

    fn outcome(signals: &Signals) -> TrashItemOutcome {
        classify(Path::new(P), 9, signals)
    }

    #[test]
    fn recycled_requires_every_signal_to_agree() {
        let good = || signals(&[(S_OK, true)], false);
        assert_eq!(
            outcome(&good()),
            TrashItemOutcome::Recycled {
                path: P.into(),
                logical_bytes: 9
            }
        );
        let contradictions = [
            Signals {
                aborted: Some(true),
                ..good()
            },
            Signals {
                aborted: None,
                ..good()
            },
            Signals {
                performed: Err(E_FAIL.into()),
                ..good()
            },
            Signals {
                source_exists: Some(true),
                ..good()
            },
            Signals {
                log: SinkLog {
                    vetoed: true,
                    ..good().log
                },
                ..good()
            },
            Signals {
                log: SinkLog {
                    panicked: true,
                    ..good().log
                },
                ..good()
            },
            signals(&[(S_OK, true), (S_OK, true)], false),
        ];
        for signals in &contradictions {
            let outcome = outcome(signals);
            assert!(
                matches!(outcome, TrashItemOutcome::Indeterminate { .. }),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn success_without_recycle_bin_item_is_reported_as_permanent() {
        let gone = outcome(&signals(&[(S_OK, false)], false));
        assert_eq!(
            gone,
            TrashItemOutcome::PermanentlyDeleted { path: P.into() }
        );
        let still_there = outcome(&signals(&[(S_OK, false)], true));
        assert!(matches!(
            still_there,
            TrashItemOutcome::Indeterminate { .. }
        ));
    }

    #[test]
    fn veto_failure_and_cancel_are_distinguished() {
        // Windows vẫn có thể báo `aborted == false` khi PreDeleteItem đã phủ quyết.
        for post in [&[][..], &[(E_ABORT, false)]] {
            let mut vetoed = signals(post, true);
            vetoed.log.vetoed = true;
            assert_eq!(
                outcome(&vetoed),
                TrashItemOutcome::Refused {
                    path: P.into(),
                    reason: TrashRefuseReason::PreDeleteVetoed
                }
            );
        }
        let locked = outcome(&signals(&[(E_FAIL, false)], true));
        assert!(matches!(locked, TrashItemOutcome::Failed { hresult, .. } if hresult == E_FAIL.0));
        let cancelled = outcome(&signals(&[(USER_CANCELLED, false)], true));
        assert_eq!(cancelled, TrashItemOutcome::Cancelled { path: P.into() });
        let silent = outcome(&signals(&[], true));
        assert!(matches!(silent, TrashItemOutcome::Indeterminate { .. }));
        // Báo lỗi nhưng tệp biến mất: không được nói là "chưa xóa".
        let vanished = outcome(&signals(&[(E_FAIL, false)], false));
        assert!(matches!(vanished, TrashItemOutcome::Indeterminate { .. }));
    }

    fn batch() -> Vec<PathBuf> {
        ["1", "2", "3", "4"].map(PathBuf::from).to_vec()
    }

    fn recycled(path: &Path) -> TrashItemOutcome {
        TrashItemOutcome::Recycled {
            path: path.to_path_buf(),
            logical_bytes: 10,
        }
    }

    #[test]
    fn severe_outcome_stops_the_rest_of_the_batch() {
        let severe: [fn(PathBuf) -> TrashItemOutcome; 2] = [
            |path| TrashItemOutcome::PermanentlyDeleted { path },
            |path| TrashItemOutcome::Indeterminate {
                path,
                detail: String::new(),
            },
        ];
        for make in severe {
            let trash = WinFileOperationTrash::new();
            let report = trash.run_batch(&batch(), move |path| {
                if path == Path::new("2") {
                    make(path.into())
                } else {
                    recycled(path)
                }
            });
            assert_eq!(report.items[0], recycled(Path::new("1")));
            assert_eq!(report.items[1], make("2".into()));
            for (item, path) in report.items[2..].iter().zip(["3", "4"]) {
                assert_eq!(*item, TrashItemOutcome::Cancelled { path: path.into() });
            }
            assert_eq!(report.total_recycled_bytes, 10);
        }
    }

    #[test]
    fn worker_death_is_indeterminate_and_next_batch_recovers() {
        let trash = WinFileOperationTrash::new();
        let report = trash.run_batch(&batch(), |path| {
            assert_ne!(path, Path::new("2"), "cố ý");
            recycled(path)
        });
        assert_eq!(report.items[0], recycled(Path::new("1")));
        assert!(
            matches!(&report.items[1], TrashItemOutcome::Indeterminate { path, .. } if path == Path::new("2"))
        );
        assert_eq!(
            report.items[2],
            TrashItemOutcome::Cancelled { path: "3".into() }
        );
        assert_eq!(report.items.len(), 4);

        let report = trash.run_batch(&batch(), recycled);
        assert_eq!(report.total_recycled_bytes, 40);
    }

    #[test]
    fn whole_batch_runs_on_one_dedicated_thread() {
        let trash = WinFileOperationTrash::default();
        let names = Arc::new(Mutex::new(Vec::new()));
        for _ in 0..2 {
            let names = Arc::clone(&names);
            trash.run_batch(&batch(), move |path| {
                let thread = std::thread::current();
                lock(&names).push((thread.id(), thread.name().map(str::to_owned)));
                recycled(path)
            });
        }
        drop(trash);
        let names = lock(&names);
        assert_eq!(names.len(), 8);
        assert!(names.iter().all(|n| *n == names[0]));
        assert_eq!(names[0].1.as_deref(), Some("winkit-win-trash"));
    }

    #[test]
    fn error_codes_become_hresults() {
        let code = |error: WinBridgeError| match failed(Path::new(P), &error) {
            TrashItemOutcome::Failed { hresult, .. } => hresult as u32,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            code(WinBridgeError::from_code(WIN32_ERROR(32), "")),
            0x8007_0020
        );
        assert_eq!(
            code(WinBridgeError::from_code(WIN32_ERROR(0x8000_4005), "")),
            0x8000_4005
        );
    }
}
