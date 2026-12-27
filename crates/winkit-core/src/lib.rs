//! Lõi hợp đồng của WinKit: kiểu dữ liệu trao đổi, vòng đời plug-in, tìm kiếm và tác vụ nền.
//!
//! Crate này theo mẫu microkernel chạy trong cùng tiến trình: mỗi tính năng là một
//! [`WinKitPlugin`] đăng ký tĩnh qua [`PluginRegistryBuilder`], và các tính năng chỉ nói chuyện
//! với nhau bằng [`ActionPayload`] / [`ActionOutcome`], không import lẫn nhau. Crate không phụ
//! thuộc Slint hay Windows API nên toàn bộ hành vi kiểm thử được khi không có giao diện.
//!
//! | Mô-đun | Vai trò |
//! |---|---|
//! | [`payload`] | Dữ liệu chuyển giữa các hành động |
//! | [`error`] | Kiểu lỗi, thông điệp tiếng Việt |
//! | [`plugin`] | Trait mà plug-in hiện thực |
//! | [`registry`] | Đăng ký, khởi động/dừng, thực thi hành động |
//! | [`query`] | Điều phối tìm kiếm, gộp top-K |
//! | [`jobs`] | Tác vụ nền: tiến độ, hủy, cô lập panic |
//! | [`vietnamese`] | Gập dấu và chấm điểm tìm kiếm tiếng Việt |
//!
//! Workspace bắt buộc dùng `panic = "unwind"`: mọi lời gọi sang plug-in, provider và tác vụ đều
//! được bọc `catch_unwind` để một lỗi không kéo sập cả ứng dụng.
//!
//! # Ví dụ
//!
//! ```
//! use std::sync::Arc;
//! use winkit_core::*;
//!
//! struct Shout;
//!
//! impl ActionHandler for Shout {
//!     fn id(&self) -> &'static str {
//!         "demo.shout"
//!     }
//!     fn describe(&self, payload: &ActionPayload) -> Option<ActionDescriptor> {
//!         matches!(payload, ActionPayload::Text(_)).then(|| ActionDescriptor {
//!             id: self.id(),
//!             label: "Viết hoa".into(),
//!             subtitle: None,
//!             icon_key: "text",
//!             risk: ActionRisk::Safe,
//!         })
//!     }
//!     fn execute(
//!         &self,
//!         _ctx: &PluginContext,
//!         payload: ActionPayload,
//!     ) -> Result<ActionOutcome, ActionError> {
//!         match payload {
//!             ActionPayload::Text(text) => Ok(ActionOutcome::Done {
//!                 message: Some(text.to_uppercase()),
//!             }),
//!             _ => Err(ActionError::UnsupportedPayload("cần văn bản".into())),
//!         }
//!     }
//! }
//!
//! struct Demo;
//!
//! impl WinKitPlugin for Demo {
//!     fn manifest(&self) -> &PluginManifest {
//!         const MANIFEST: PluginManifest = PluginManifest {
//!             id: "demo",
//!             name: "Demo",
//!             version: "0.1.0",
//!             description: "Ví dụ",
//!         };
//!         &MANIFEST
//!     }
//!     fn start(&self, _ctx: &PluginContext) -> Result<(), PluginError> {
//!         Ok(())
//!     }
//!     fn stop(&self) {}
//!     fn commands(&self) -> Vec<Arc<dyn CommandProvider>> {
//!         Vec::new()
//!     }
//!     fn actions(&self) -> Vec<Arc<dyn ActionHandler>> {
//!         vec![Arc::new(Shout)]
//!     }
//! }
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let runtime = tokio::runtime::Builder::new_multi_thread()
//!     .enable_time()
//!     .build()?;
//! let jobs = Arc::new(JobManager::new(
//!     runtime.handle().clone(),
//!     JobManagerConfig::default(),
//! ));
//! let ctx = PluginContext::new(jobs, Default::default());
//! let registry = PluginRegistryBuilder::new().register(Arc::new(Demo)).build()?;
//! registry.start_all(&ctx)?;
//!
//! let payload = ActionPayload::Text("xin chào".into());
//! let action = &registry.actions_for(&payload)[0];
//! let outcome = registry.execute_action(action.id, &ctx, payload)?;
//! assert!(matches!(outcome, ActionOutcome::Done { message: Some(m) } if m == "XIN CHÀO"));
//!
//! registry.stop_all();
//! # Ok(())
//! # }
//! ```

#![deny(clippy::unwrap_used, clippy::expect_used)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod error;
pub mod jobs;
pub mod payload;
pub mod plugin;
pub mod query;
pub mod registry;
pub mod vietnamese;

mod sync;

pub use error::{ActionError, JobError, PluginError, RegistryError, SpawnError};
pub use jobs::{
    JobContext, JobFailedItem, JobId, JobManager, JobManagerConfig, JobProgress, JobReport,
    JobSnapshot, JobStatus,
};
pub use payload::{ActionDescriptor, ActionOutcome, ActionPayload, ActionRisk, ImageData, ViewId};
pub use plugin::{ActionHandler, CommandProvider, PluginContext, PluginManifest, WinKitPlugin};
pub use query::{
    CommandItem, Query, QueryCoordinator, QueryEvent, QueryEventSink, QueryId, ResultSink,
};
pub use registry::{PluginRegistry, PluginRegistryBuilder};
pub use vietnamese::{
    PreparedQuery, accent_key, fold_into, fold_vietnamese, score_vietnamese_match,
};
