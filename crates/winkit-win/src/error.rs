use windows::Win32::Foundation::{E_FAIL, GetLastError, WIN32_ERROR};
use windows::core::Error;

/// Lỗi chung của lớp Win32.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WinBridgeError {
    #[error("phím nóng đã bị ứng dụng khác đăng ký")]
    HotkeyAlreadyRegistered,
    #[error("tổ hợp phím nóng không hợp lệ: {0}")]
    InvalidHotkey(String),
    #[error("luồng Win32 đã dừng hoặc mất kết nối")]
    LoopDisconnected,
    /// `code` là mã Win32 (ví dụ `5`), hoặc nguyên HRESULT nếu lỗi không bắt nguồn từ Win32.
    #[error("lỗi Win32 ({code:#010x}): {context}")]
    Os { code: u32, context: String },
}

impl WinBridgeError {
    pub(crate) fn from_code(code: WIN32_ERROR, context: impl Into<String>) -> Self {
        Self::Os {
            code: code.0,
            context: context.into(),
        }
    }

    pub(crate) fn from_windows(error: &Error, context: impl Into<String>) -> Self {
        Self::Os {
            code: error_code(error),
            context: context.into(),
        }
    }

    /// Lỗi từ `GetLastError`, dùng cho các hàm không trả `Result`.
    pub(crate) fn last_os(context: impl Into<String>) -> Self {
        // SAFETY: hàm chỉ đọc mã lỗi của luồng hiện tại, không có tiền điều kiện.
        let code = unsafe { GetLastError() };
        if code.0 == 0 {
            // Một số hàm báo thất bại mà không đặt mã lỗi; không được để mã 0 trông như thành công.
            Self::Os {
                code: E_FAIL.0 as u32,
                context: context.into(),
            }
        } else {
            Self::from_code(code, context)
        }
    }
}

/// Mã Win32 nếu HRESULT thuộc `FACILITY_WIN32`, ngược lại là nguyên HRESULT.
pub(crate) fn error_code(error: &Error) -> u32 {
    WIN32_ERROR::from_error(error).map_or(error.code().0 as u32, |code| code.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{E_INVALIDARG, ERROR_ACCESS_DENIED};

    #[test]
    fn win32_hresult_is_unwrapped_but_com_hresult_is_kept() {
        let win32 = Error::from(ERROR_ACCESS_DENIED);
        assert_eq!(error_code(&win32), 5);
        let com = Error::from(E_FAIL);
        assert_eq!(error_code(&com), 0x8000_4005);
        // E_INVALIDARG thực chất là HRESULT của ERROR_INVALID_PARAMETER.
        assert_eq!(error_code(&Error::from(E_INVALIDARG)), 87);
    }

    #[test]
    fn display_is_vietnamese_with_hex_code() {
        let error = WinBridgeError::from_code(ERROR_ACCESS_DENIED, "mở tệp");
        assert_eq!(error.to_string(), "lỗi Win32 (0x00000005): mở tệp");
    }
}
