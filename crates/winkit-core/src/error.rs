//! Các kiểu lỗi công khai. Thông điệp viết cho người dùng cuối đọc được.

/// Lỗi khi thực thi một hành động.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ActionError {
    /// Hành động không nhận loại dữ liệu này.
    #[error("hành động không hỗ trợ dữ liệu đầu vào: {0}")]
    UnsupportedPayload(String),
    /// Người dùng có thể tự khắc phục, ví dụ tệp đang bị chương trình khác giữ.
    #[error("{message}")]
    UserRecoverable {
        /// Điều đã xảy ra.
        message: String,
        /// Gợi ý cách khắc phục.
        hint: Option<String>,
    },
    /// Lỗi trong mã hoặc hạ tầng.
    #[error("lỗi nội bộ khi thực thi hành động: {0}")]
    Internal(String),
    /// Mã của plug-in đã panic; ứng dụng vẫn chạy tiếp.
    #[error("hành động gặp sự cố bất ngờ (panic): {0}")]
    Panicked(String),
}

/// Lỗi làm cả tác vụ nền thất bại. Lỗi của từng mục nằm trong [`JobReport`](crate::JobReport).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum JobError {
    /// Người dùng có thể tự khắc phục.
    #[error("{message}")]
    UserRecoverable {
        /// Điều đã xảy ra.
        message: String,
        /// Gợi ý cách khắc phục.
        hint: Option<String>,
    },
    /// Lỗi trong mã hoặc hạ tầng.
    #[error("lỗi hạ tầng khi chạy tác vụ: {0}")]
    Internal(String),
    /// Mã của tác vụ đã panic; ứng dụng vẫn chạy tiếp.
    #[error("tác vụ gặp sự cố bất ngờ (panic): {0}")]
    Panicked(String),
}

/// Lý do [`JobManager`](crate::JobManager) từ chối nhận tác vụ.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SpawnError {
    /// Số tác vụ chưa hoàn tất đã chạm `max_active_jobs`.
    #[error("hàng đợi tác vụ đã đầy")]
    QueueFull,
    /// `shutdown` đã được gọi.
    #[error("hệ thống đang tắt, không nhận thêm tác vụ")]
    ShuttingDown,
}

/// Lỗi vòng đời plug-in.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PluginError {
    /// `start()` trả lỗi hoặc panic.
    #[error("khởi động plugin '{plugin_id}' thất bại: {reason}")]
    StartFailed {
        /// Plug-in gặp lỗi.
        plugin_id: String,
        /// Nguyên nhân.
        reason: String,
    },
}

/// Lỗi khi dựng registry.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RegistryError {
    /// Định danh sai định dạng.
    #[error("định danh không hợp lệ '{id}': {reason}")]
    InvalidId {
        /// Định danh bị từ chối.
        id: String,
        /// Quy tắc bị vi phạm.
        reason: String,
    },
    /// Định danh đã được đăng ký.
    #[error("trùng định danh '{id}'")]
    DuplicateId {
        /// Định danh bị trùng.
        id: String,
    },
    /// Tiền tố của lệnh/hành động khác định danh plug-in sở hữu nó.
    #[error("định danh '{member_id}' không khớp tiền tố plugin '{plugin_id}'")]
    NamespaceMismatch {
        /// Plug-in đang đăng ký.
        plugin_id: String,
        /// Lệnh hoặc hành động sai tiền tố.
        member_id: String,
    },
    /// Không có hành động mang định danh này.
    #[error("không tìm thấy hành động '{id}'")]
    ActionNotFound {
        /// Định danh được yêu cầu.
        id: String,
    },
    /// Plug-in panic khi đang được hỏi manifest, lệnh hoặc hành động.
    #[error("plugin '{plugin_id}' gặp sự cố khi đăng ký: {reason}")]
    PluginPanicked {
        /// Định danh plug-in, hoặc `"?"` nếu panic ngay trong `manifest()`.
        plugin_id: String,
        /// Thông điệp panic.
        reason: String,
    },
}
