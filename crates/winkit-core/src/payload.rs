//! Dữ liệu chuyển giữa các hành động (Action Chaining).

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use crate::error::ActionError;
use crate::jobs::JobId;

/// Định danh màn hình, ví dụ `"quick-hub"`. Ứng dụng quyết định cách xử lý giá trị lạ.
pub type ViewId = &'static str;

/// Ảnh RGBA 8 bit mỗi kênh, không đệm cuối dòng.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "RawImageData")
)]
pub struct ImageData {
    width: u32,
    height: u32,
    rgba8: Arc<[u8]>,
}

impl ImageData {
    /// Kích thước bộ đệm lớn nhất được chấp nhận (32 MiB).
    pub const MAX_BYTES: usize = 32 * 1024 * 1024;

    /// Tạo ảnh sau khi kiểm tra bộ đệm dài đúng `width * height * 4` byte và không quá
    /// [`Self::MAX_BYTES`]. Ảnh có cạnh bằng 0 bị từ chối.
    pub fn new(width: u32, height: u32, rgba8: Arc<[u8]>) -> Result<Self, ActionError> {
        if width == 0 || height == 0 {
            return Err(ActionError::UnsupportedPayload("ảnh rỗng".into()));
        }
        let expected = usize::try_from(width)
            .ok()
            .zip(usize::try_from(height).ok())
            .and_then(|(w, h)| w.checked_mul(h))
            .and_then(|pixels| pixels.checked_mul(4))
            .filter(|bytes| *bytes <= Self::MAX_BYTES)
            .ok_or_else(|| {
                ActionError::UnsupportedPayload(format!(
                    "ảnh {width}×{height} vượt giới hạn {} MiB",
                    Self::MAX_BYTES / (1024 * 1024)
                ))
            })?;
        if rgba8.len() != expected {
            return Err(ActionError::UnsupportedPayload(format!(
                "ảnh {width}×{height} cần {expected} byte nhưng nhận được {}",
                rgba8.len()
            )));
        }
        Ok(Self {
            width,
            height,
            rgba8,
        })
    }

    /// Chiều rộng tính bằng pixel.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Chiều cao tính bằng pixel.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Dữ liệu điểm ảnh, từ trái sang phải, trên xuống dưới.
    pub fn rgba8(&self) -> &[u8] {
        &self.rgba8
    }
}

// Không derive: in cả bộ đệm có thể đổ hàng chục MiB vào log.
impl fmt::Debug for ImageData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageData")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.rgba8.len())
            .finish()
    }
}

#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[serde(rename = "ImageData")]
struct RawImageData {
    width: u32,
    height: u32,
    rgba8: Arc<[u8]>,
}

#[cfg(feature = "serde")]
impl TryFrom<RawImageData> for ImageData {
    type Error = ActionError;

    fn try_from(raw: RawImageData) -> Result<Self, Self::Error> {
        Self::new(raw.width, raw.height, raw.rgba8)
    }
}

/// Đầu vào của một hành động. Clone rẻ.
#[non_exhaustive]
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ActionPayload {
    /// Lệnh không kèm dữ liệu, ví dụ "Mở Thùng rác". Hành động kiểu này chỉ nên `describe` ra
    /// `Some` với `Empty` để không lẫn vào danh sách hành động của tệp hay văn bản.
    Empty,
    /// Danh sách tệp hoặc thư mục.
    Files(Arc<[PathBuf]>),
    /// Văn bản.
    Text(Arc<str>),
    /// Hình ảnh.
    Image(Arc<ImageData>),
    /// Tiến trình đang chạy.
    Process {
        /// Mã tiến trình.
        pid: u32,
        /// Windows FILETIME UTC (đơn vị 100 ns kể từ 1601-01-01), để không nhầm với tiến trình
        /// khác tái sử dụng cùng PID.
        started_at: u64,
    },
}

/// Mức độ rủi ro của hành động.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ActionRisk {
    /// Không thay đổi gì.
    Safe,
    /// Có thay đổi nhưng hoàn tác được.
    ModifiesState,
    /// Khó hoặc không thể hoàn tác; giao diện phải hỏi xác nhận, kể cả khi là hành động mặc định.
    Destructive,
}

/// Cách hiển thị một hành động với một payload cụ thể.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ActionDescriptor {
    /// Phải trùng [`ActionHandler::id`](crate::ActionHandler::id).
    pub id: &'static str,
    /// Nhãn hiển thị.
    pub label: String,
    /// Dòng mô tả phụ.
    pub subtitle: Option<String>,
    /// Khóa biểu tượng do ứng dụng ánh xạ.
    pub icon_key: &'static str,
    /// Mức độ rủi ro.
    pub risk: ActionRisk,
}

/// Kết quả của một hành động đã được chấp nhận.
#[non_exhaustive]
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum ActionOutcome {
    /// Đã xong ngay; ứng dụng chỉ hiện thông báo.
    Done {
        /// Nội dung thông báo.
        message: Option<String>,
    },
    /// Ứng dụng chép văn bản này vào clipboard. Dùng thay cho `Done` khi kết quả là thứ người dùng
    /// muốn dán đi nơi khác.
    CopyText(String),
    /// Yêu cầu ứng dụng chuyển màn hình.
    Navigate {
        /// Màn hình đích.
        view: ViewId,
        /// Dữ liệu mang theo.
        payload: Option<ActionPayload>,
    },
    /// Đã giao cho tác vụ nền; theo dõi qua [`JobManager`](crate::JobManager).
    Started(JobId),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(len: usize) -> Arc<[u8]> {
        vec![0u8; len].into()
    }

    #[test]
    fn image_accepts_exact_buffer() {
        let image = ImageData::new(2, 3, buffer(24)).unwrap();
        assert_eq!(
            (image.width(), image.height(), image.rgba8().len()),
            (2, 3, 24)
        );
    }

    #[test]
    fn image_rejects_wrong_length_and_zero_side() {
        for (w, h, len) in [(2, 3, 23), (2, 3, 25), (0, 3, 0), (3, 0, 0)] {
            assert!(
                matches!(
                    ImageData::new(w, h, buffer(len)),
                    Err(ActionError::UnsupportedPayload(_))
                ),
                "{w}x{h} với {len} byte phải bị từ chối"
            );
        }
    }

    #[test]
    fn image_size_limit_is_inclusive_and_overflow_safe() {
        // 4096 * 2048 * 4 = đúng 32 MiB.
        assert!(ImageData::new(4096, 2048, buffer(ImageData::MAX_BYTES)).is_ok());
        assert!(ImageData::new(4096, 2049, buffer(4096 * 2049 * 4)).is_err());
        assert!(ImageData::new(u32::MAX, u32::MAX, buffer(4)).is_err());
    }

    #[test]
    fn image_debug_does_not_dump_pixels() {
        let image = ImageData::new(64, 64, buffer(64 * 64 * 4)).unwrap();
        assert_eq!(
            format!("{image:?}"),
            "ImageData { width: 64, height: 64, bytes: 16384 }"
        );
    }
}
