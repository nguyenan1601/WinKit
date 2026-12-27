//! Chạy hành động của plugin ngoài luồng giao diện và quy kết quả về dạng giao diện hiểu được.

use winkit_core::{
    ActionError, ActionOutcome, ActionPayload, JobError, JobId, PluginContext, PluginRegistry,
    ViewId,
};
use winkit_win::WinBridgeError;

use crate::hub::Execution;

/// Ghi văn bản vào clipboard.
pub type CopyText = dyn Fn(&str) -> Result<(), WinBridgeError> + Send + Sync;

/// Thông báo lỗi: điều gì xảy ra và cần làm gì (có thể rỗng).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub hint: String,
}

#[derive(Debug, Clone)]
pub enum Finished {
    Copied,
    /// Xong, kèm thông báo nếu hành động có điều cần nói.
    Done(Option<String>),
    Navigate {
        view: ViewId,
        payload: Option<ActionPayload>,
    },
    Started(JobId),
    Failed(Failure),
}

/// Có thể chặn (mở clipboard phải chờ ứng dụng khác), nên không gọi trên luồng giao diện.
pub fn run(
    registry: &PluginRegistry,
    ctx: &PluginContext,
    execution: Execution,
    copy: &CopyText,
) -> Finished {
    match registry.execute_action(execution.action_id, ctx, execution.payload) {
        Ok(ActionOutcome::CopyText(text)) => match copy(&text) {
            Ok(()) => Finished::Copied,
            Err(error) => Finished::Failed(clipboard_failure(&error)),
        },
        Ok(ActionOutcome::Done { message }) => Finished::Done(message),
        Ok(ActionOutcome::Navigate { view, payload }) => Finished::Navigate { view, payload },
        Ok(ActionOutcome::Started(id)) => Finished::Started(id),
        Ok(other) => {
            tracing::error!(?other, "kết quả hành động chưa được hỗ trợ");
            Finished::Failed(unexpected())
        }
        Err(error) => Finished::Failed(action_failure(execution.action_id, error)),
    }
}

pub fn clipboard_failure(error: &WinBridgeError) -> Failure {
    tracing::warn!(%error, "không ghi được clipboard");
    Failure {
        message: "Chưa sao chép được vì ứng dụng khác đang dùng clipboard".into(),
        hint: "Đợi một chút rồi thử lại.".into(),
    }
}

fn action_failure(action_id: &str, error: ActionError) -> Failure {
    tracing::warn!(%error, action_id, "hành động thất bại");
    match error {
        ActionError::UserRecoverable { message, hint } => Failure {
            message,
            hint: hint.unwrap_or_default(),
        },
        ActionError::UnsupportedPayload(reason) => Failure {
            message: "Hành động này không dùng được với nội dung đang chọn".into(),
            hint: sentence(&reason),
        },
        _ => unexpected(),
    }
}

pub fn job_failure(error: &JobError) -> Failure {
    match error {
        JobError::UserRecoverable { message, hint } => Failure {
            message: message.clone(),
            hint: hint.clone().unwrap_or_default(),
        },
        _ => unexpected(),
    }
}

fn unexpected() -> Failure {
    Failure {
        message: "Hành động dừng giữa chừng vì lỗi trong WinKit".into(),
        hint: "Thử lại một lần. Nếu vẫn lỗi, hãy thoát rồi mở lại WinKit.".into(),
    }
}

/// Viết hoa chữ đầu và thêm dấu chấm cho lý do ngắn do plugin trả về.
fn sentence(reason: &str) -> String {
    let mut characters = reason.trim().chars();
    let Some(first) = characters.next() else {
        return String::new();
    };
    let mut text: String = first.to_uppercase().chain(characters).collect();
    if !text.ends_with(['.', '!', '?', '…']) {
        text.push('.');
    }
    text
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio_util::sync::CancellationToken;
    use winkit_core::{
        ActionDescriptor, ActionHandler, ActionRisk, CommandProvider, JobManager, JobManagerConfig,
        PluginError, PluginManifest, PluginRegistryBuilder, WinKitPlugin,
    };

    use super::*;

    type Behaviour = fn(&PluginContext) -> Result<ActionOutcome, ActionError>;

    struct Fake(Behaviour);

    impl WinKitPlugin for Fake {
        fn manifest(&self) -> &PluginManifest {
            &PluginManifest {
                id: "fake",
                name: "Fake",
                version: "1",
                description: "",
            }
        }
        fn start(&self, _: &PluginContext) -> Result<(), PluginError> {
            Ok(())
        }
        fn stop(&self) {}
        fn commands(&self) -> Vec<Arc<dyn CommandProvider>> {
            Vec::new()
        }
        fn actions(&self) -> Vec<Arc<dyn ActionHandler>> {
            vec![Arc::new(FakeAction(self.0))]
        }
    }

    struct FakeAction(Behaviour);

    impl ActionHandler for FakeAction {
        fn id(&self) -> &'static str {
            "fake.run"
        }
        fn describe(&self, _: &ActionPayload) -> Option<ActionDescriptor> {
            Some(ActionDescriptor {
                id: "fake.run",
                label: "Chạy".into(),
                subtitle: None,
                icon_key: "",
                risk: ActionRisk::Safe,
            })
        }
        fn execute(
            &self,
            ctx: &PluginContext,
            _: ActionPayload,
        ) -> Result<ActionOutcome, ActionError> {
            (self.0)(ctx)
        }
    }

    /// Chạy một hành động giả và trả kèm những gì đã được ghi vào clipboard.
    fn finish(behaviour: Behaviour, copy_works: bool) -> (Finished, Vec<String>) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .unwrap();
        let jobs = Arc::new(JobManager::new(
            runtime.handle().clone(),
            JobManagerConfig::default(),
        ));
        let ctx = PluginContext::new(jobs, CancellationToken::new());
        let registry = PluginRegistryBuilder::new()
            .register(Arc::new(Fake(behaviour)))
            .build()
            .unwrap();
        let copied = Mutex::new(Vec::new());
        // `CopyText` đòi hỏi 'static, nên giữ danh sách trong Arc.
        let copied = Arc::new(copied);
        let sink = Arc::clone(&copied);
        let copy = move |text: &str| {
            sink.lock().unwrap().push(text.to_owned());
            if copy_works {
                Ok(())
            } else {
                Err(WinBridgeError::LoopDisconnected)
            }
        };
        let execution = Execution {
            action_id: "fake.run",
            payload: ActionPayload::Empty,
        };
        let finished = run(&registry, &ctx, execution, &copy);
        let copied = copied.lock().unwrap().clone();
        (finished, copied)
    }

    #[test]
    fn copy_text_reaches_the_clipboard() {
        let (finished, copied) = finish(|_| Ok(ActionOutcome::CopyText("một đồng".into())), true);
        assert!(matches!(finished, Finished::Copied));
        assert_eq!(copied, ["một đồng"]);
    }

    #[test]
    fn done_message_never_touches_the_clipboard() {
        let (finished, copied) = finish(
            |_| {
                Ok(ActionOutcome::Done {
                    message: Some("Đã mở".into()),
                })
            },
            true,
        );
        assert!(matches!(finished, Finished::Done(Some(message)) if message == "Đã mở"));
        assert!(copied.is_empty());
    }

    #[test]
    fn busy_clipboard_is_reported_with_a_way_out() {
        let (finished, _) = finish(|_| Ok(ActionOutcome::CopyText("a".into())), false);
        let Finished::Failed(failure) = finished else {
            panic!("phải báo lỗi");
        };
        assert!(failure.message.contains("clipboard"));
        assert!(!failure.hint.is_empty());
    }

    #[test]
    fn recoverable_error_keeps_the_plugin_wording() {
        let (finished, _) = finish(
            |_| {
                Err(ActionError::UserRecoverable {
                    message: "Ổ đĩa đầy".into(),
                    hint: Some("Dọn bớt tệp.".into()),
                })
            },
            true,
        );
        assert!(matches!(
            finished,
            Finished::Failed(Failure { message, hint }) if message == "Ổ đĩa đầy" && hint == "Dọn bớt tệp."
        ));
    }

    #[test]
    fn panic_and_internal_errors_do_not_leak_details() {
        for behaviour in [
            (|_: &PluginContext| panic!("bí mật")) as Behaviour,
            |_| Err(ActionError::Internal("bí mật".into())),
        ] {
            let Finished::Failed(failure) = finish(behaviour, true).0 else {
                panic!("phải báo lỗi");
            };
            assert!(!failure.message.contains("bí mật") && !failure.hint.contains("bí mật"));
        }
    }

    #[test]
    fn short_reasons_become_sentences() {
        assert_eq!(sentence("cần một số tiền"), "Cần một số tiền.");
        assert_eq!(sentence("đã xong."), "Đã xong.");
        assert_eq!(sentence(""), "");
    }
}
