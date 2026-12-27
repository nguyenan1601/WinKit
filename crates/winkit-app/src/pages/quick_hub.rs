//! Trang giới thiệu Quick Hub, kèm các ví dụ chạy thật bằng plugin VietText.

use winkit_plugins::{
    convert_tcvn3_to_unicode, convert_vni_to_unicode, parse_amount, read_vnd_amount,
};

pub const VIEW_ID: &str = "quick-hub";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Example {
    pub input: &'static str,
    pub description: &'static str,
    /// Kết quả thật của plugin, không phải chữ viết sẵn.
    pub output: String,
}

/// Những nội dung mà Quick Hub xử lý được ngay trong bản này.
pub fn examples() -> Vec<Example> {
    const AMOUNT: &str = "1.250.000";
    const VNI: &str = "Tieáng Vieät coù daáu";
    const TCVN3: &str = "TiÕng ViÖt cã dÊu";
    vec![
        Example {
            input: AMOUNT,
            description: "Đọc số tiền thành chữ",
            output: parse_amount(AMOUNT).map_or_else(String::new, read_vnd_amount),
        },
        Example {
            input: VNI,
            description: "Chuyển mã VNI sang Unicode",
            output: convert_vni_to_unicode(VNI),
        },
        Example {
            input: TCVN3,
            description: "Chuyển mã TCVN3 sang Unicode",
            output: convert_tcvn3_to_unicode(TCVN3),
        },
    ]
}

#[cfg(test)]
mod tests {
    use winkit_plugins::{LegacyEncoding, detect_legacy_encoding};

    use super::*;

    #[test]
    fn examples_show_real_results() {
        let outputs: Vec<_> = examples().into_iter().map(|e| e.output).collect();
        assert_eq!(
            outputs[0].to_lowercase(),
            "một triệu hai trăm năm mươi nghìn đồng"
        );
        assert_eq!(outputs[1], "Tiếng Việt có dấu");
        assert_eq!(outputs[2], "Tiếng Việt có dấu");
    }

    #[test]
    fn suggested_legacy_text_is_recognised_by_the_plugin() {
        let examples = examples();
        assert_eq!(
            detect_legacy_encoding(examples[1].input),
            Some(LegacyEncoding::Vni)
        );
        assert_eq!(
            detect_legacy_encoding(examples[2].input),
            Some(LegacyEncoding::Tcvn3)
        );
    }
}
