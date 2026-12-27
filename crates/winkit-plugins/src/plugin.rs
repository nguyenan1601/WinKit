//! Gắn các hàm thuần của crate vào hợp đồng plugin của `winkit-core`.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use winkit_core::{
    ActionDescriptor, ActionError, ActionHandler, ActionOutcome, ActionPayload, ActionRisk,
    CommandItem, CommandProvider, PluginContext, PluginError, PluginManifest, Query, ResultSink,
    WinKitPlugin,
};

use crate::legacy::{LegacyEncoding, detect_legacy_encoding, has_unicode_only_vietnamese};
use crate::money::{parse_amount, read_vnd_amount};

const PROVIDER_ID: &str = "viet-text.convert";
const READ_MONEY_ID: &str = "viet-text.read-money";
const FROM_VNI_ID: &str = "viet-text.from-vni";
const FROM_TCVN3_ID: &str = "viet-text.from-tcvn3";

const MONEY_ICON: &str = "money";
const CONVERT_ICON: &str = "text-convert";

/// Độ dài tối đa của đoạn xem trước trong danh sách; kết quả đầy đủ nằm ở `CopyText`.
const PREVIEW_CHARS: usize = 120;

static MANIFEST: PluginManifest = PluginManifest {
    id: "viet-text",
    name: "VietText",
    version: env!("CARGO_PKG_VERSION"),
    description: "Đọc số tiền thành chữ và chuyển mã VNI, TCVN3 sang Unicode",
};

/// Plugin `VietText`. Không giữ trạng thái và không có tài nguyên nền.
#[derive(Debug, Clone, Copy, Default)]
pub struct VietTextPlugin;

impl WinKitPlugin for VietTextPlugin {
    fn manifest(&self) -> &PluginManifest {
        &MANIFEST
    }

    fn start(&self, _ctx: &PluginContext) -> Result<(), PluginError> {
        Ok(())
    }

    fn stop(&self) {}

    fn commands(&self) -> Vec<Arc<dyn CommandProvider>> {
        vec![Arc::new(VietTextProvider)]
    }

    fn actions(&self) -> Vec<Arc<dyn ActionHandler>> {
        vec![
            Arc::new(ReadMoney),
            Arc::new(ConvertFrom(LegacyEncoding::Vni)),
            Arc::new(ConvertFrom(LegacyEncoding::Tcvn3)),
        ]
    }
}

impl LegacyEncoding {
    fn name(self) -> &'static str {
        match self {
            Self::Vni => "VNI",
            Self::Tcvn3 => "TCVN3 (ABC)",
        }
    }

    fn action_id(self) -> &'static str {
        match self {
            Self::Vni => FROM_VNI_ID,
            Self::Tcvn3 => FROM_TCVN3_ID,
        }
    }

    /// Có nên mời người dùng chuyển `text` từ bảng mã này không.
    ///
    /// Không đòi hỏi nhận diện được, vì bộ nhận diện cố ý bỏ qua chuỗi ngắn. Văn bản đã có chữ
    /// chỉ tồn tại trong Unicode thì chuyển mã chỉ làm hỏng nên bị loại.
    fn is_applicable(self, text: &str) -> bool {
        !text.is_ascii() && self.changes(text) && !has_unicode_only_vietnamese(text)
    }

    /// Đoạn đầu của kết quả trên một dòng.
    fn preview(self, text: &str) -> String {
        let head: String = text.chars().take(PREVIEW_CHARS * 2).collect();
        let words: Vec<String> = self
            .convert(&head)
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let line = words.join(" ");
        let mut preview: String = line.chars().take(PREVIEW_CHARS).collect();
        if preview.len() < line.len() || head.len() < text.len() {
            preview.push('…');
        }
        preview
    }
}

struct VietTextProvider;

impl CommandProvider for VietTextProvider {
    fn id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn query(&self, q: &Query, sink: &ResultSink, cancel: &CancellationToken) {
        if cancel.is_cancelled() {
            return;
        }
        // Phải đọc `raw`: bản gập dấu làm mất "đ", "tỷ" và mọi ký tự của bảng mã cũ.
        if let Some(amount) = parse_amount(&q.raw) {
            sink.push(CommandItem {
                key: format!("{PROVIDER_ID}:money"),
                provider_id: PROVIDER_ID,
                title: read_vnd_amount(amount),
                subtitle: Some("Đọc số tiền thành chữ".to_owned()),
                icon_key: MONEY_ICON,
                score: money_score(&q.raw),
                payload: Some(ActionPayload::Text(Arc::clone(&q.raw))),
                default_action_id: Some(READ_MONEY_ID),
            });
            return;
        }
        if let Some(encoding) = detect_legacy_encoding(&q.raw) {
            sink.push(CommandItem {
                key: format!("{PROVIDER_ID}:legacy"),
                provider_id: PROVIDER_ID,
                title: encoding.preview(&q.raw),
                subtitle: Some(format!("Chuyển mã {} sang Unicode", encoding.name())),
                icon_key: CONVERT_ICON,
                score: SCORE_EXPLICIT,
                payload: Some(ActionPayload::Text(Arc::clone(&q.raw))),
                default_action_id: Some(encoding.action_id()),
            });
        }
    }
}

/// Ngang mức trùng toàn bộ và đúng dấu trong thang điểm của `winkit-core`.
const SCORE_EXPLICIT: u32 = 850;
/// Ngang mức trùng toàn bộ nhưng không dấu.
const SCORE_PLAIN_NUMBER: u32 = 400;
/// Ngang mức chuỗi con, để tên tệp và ứng dụng đứng trên.
const SCORE_WEAK: u32 = 100;

/// Chuỗi ngắn như "2026" hay "4k" thường là một phần tên tệp hơn là số tiền.
fn money_score(raw: &str) -> u32 {
    let raw = raw.trim();
    if raw.chars().count() <= 4 {
        SCORE_WEAK
    } else if raw.bytes().all(|b| b.is_ascii_digit()) {
        SCORE_PLAIN_NUMBER
    } else {
        SCORE_EXPLICIT
    }
}

struct ReadMoney;

impl ActionHandler for ReadMoney {
    fn id(&self) -> &'static str {
        READ_MONEY_ID
    }

    fn describe(&self, payload: &ActionPayload) -> Option<ActionDescriptor> {
        let ActionPayload::Text(text) = payload else {
            return None;
        };
        Some(ActionDescriptor {
            id: READ_MONEY_ID,
            label: "Đọc số tiền thành chữ".to_owned(),
            subtitle: Some(read_vnd_amount(parse_amount(text)?)),
            icon_key: MONEY_ICON,
            risk: ActionRisk::Safe,
        })
    }

    fn execute(
        &self,
        _ctx: &PluginContext,
        payload: ActionPayload,
    ) -> Result<ActionOutcome, ActionError> {
        let amount = match &payload {
            ActionPayload::Text(text) => parse_amount(text),
            _ => None,
        };
        match amount {
            Some(amount) => Ok(ActionOutcome::CopyText(read_vnd_amount(amount))),
            None => Err(ActionError::UnsupportedPayload(
                "cần một số tiền, ví dụ 1.200.000 hoặc 1,5 triệu".to_owned(),
            )),
        }
    }
}

struct ConvertFrom(LegacyEncoding);

impl ActionHandler for ConvertFrom {
    fn id(&self) -> &'static str {
        self.0.action_id()
    }

    fn describe(&self, payload: &ActionPayload) -> Option<ActionDescriptor> {
        let encoding = self.0;
        let ActionPayload::Text(text) = payload else {
            return None;
        };
        if !encoding.is_applicable(text) {
            return None;
        }
        let preview = encoding.preview(text);
        let subtitle = if detect_legacy_encoding(text) == Some(encoding) {
            preview
        } else {
            format!("Chưa chắc đúng bảng mã, hãy xem trước: {preview}")
        };
        Some(ActionDescriptor {
            id: encoding.action_id(),
            label: format!("Chuyển mã {} sang Unicode", encoding.name()),
            subtitle: Some(subtitle),
            icon_key: CONVERT_ICON,
            risk: ActionRisk::Safe,
        })
    }

    fn execute(
        &self,
        _ctx: &PluginContext,
        payload: ActionPayload,
    ) -> Result<ActionOutcome, ActionError> {
        match &payload {
            ActionPayload::Text(text) if self.0.is_applicable(text) => {
                Ok(ActionOutcome::CopyText(self.0.convert(text)))
            }
            _ => Err(ActionError::UnsupportedPayload(format!(
                "cần văn bản mã {}",
                self.0.name()
            ))),
        }
    }
}
