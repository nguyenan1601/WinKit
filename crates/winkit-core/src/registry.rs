//! Đăng ký plug-in, điều phối vòng đời và thực thi hành động.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex};

use crate::error::{ActionError, PluginError, RegistryError};
use crate::payload::{ActionDescriptor, ActionOutcome, ActionPayload};
use crate::plugin::{ActionHandler, CommandProvider, PluginContext, PluginManifest, WinKitPlugin};
use crate::sync::{catch_panic, lock};

/// Thu thập plug-in trước khi dựng [`PluginRegistry`].
#[derive(Default)]
pub struct PluginRegistryBuilder {
    plugins: Vec<Arc<dyn WinKitPlugin>>,
}

impl PluginRegistryBuilder {
    /// Tạo builder rỗng.
    pub fn new() -> Self {
        Self::default()
    }

    /// Thêm plug-in. Thứ tự đăng ký quyết định thứ tự khởi động, hiển thị và xếp hạng khi bằng điểm.
    #[must_use]
    pub fn register(mut self, plugin: Arc<dyn WinKitPlugin>) -> Self {
        self.plugins.push(plugin);
        self
    }

    /// Đọc khai báo của từng plug-in đúng một lần, kiểm tra định danh và trả registry bất biến.
    pub fn build(self) -> Result<Arc<PluginRegistry>, RegistryError> {
        let mut seen = HashSet::new();
        let mut manifests = Vec::with_capacity(self.plugins.len());
        let mut providers = Vec::new();
        let mut actions = Vec::new();

        for plugin in &self.plugins {
            let manifest = catch_panic(|| plugin.manifest().clone())
                .map_err(|reason| plugin_panicked("?", reason))?;
            let plugin_id = manifest.id;
            if !is_valid_segment(plugin_id) {
                return Err(RegistryError::InvalidId {
                    id: plugin_id.to_owned(),
                    reason: "định danh plugin phải khớp ^[a-z][a-z0-9_-]*$".to_owned(),
                });
            }
            claim(&mut seen, plugin_id)?;

            let commands = catch_panic(|| {
                let commands = plugin.commands();
                commands
                    .into_iter()
                    .map(|c| (c.id(), c))
                    .collect::<Vec<_>>()
            })
            .map_err(|reason| plugin_panicked(plugin_id, reason))?;
            for (id, provider) in commands {
                check_member(&mut seen, plugin_id, id)?;
                providers.push(provider);
            }

            let handlers = catch_panic(|| {
                let handlers = plugin.actions();
                handlers
                    .into_iter()
                    .map(|h| (h.id(), h))
                    .collect::<Vec<_>>()
            })
            .map_err(|reason| plugin_panicked(plugin_id, reason))?;
            for (id, handler) in handlers {
                check_member(&mut seen, plugin_id, id)?;
                actions.push(RegisteredAction { id, handler });
            }

            manifests.push(manifest);
        }

        let action_index = actions.iter().enumerate().map(|(i, a)| (a.id, i)).collect();
        Ok(Arc::new(PluginRegistry {
            plugins: self.plugins,
            manifests,
            providers,
            actions,
            action_index,
            started: Mutex::new(0),
        }))
    }
}

struct RegisteredAction {
    id: &'static str,
    handler: Arc<dyn ActionHandler>,
}

/// Tập plug-in bất biến sau khi dựng.
pub struct PluginRegistry {
    plugins: Vec<Arc<dyn WinKitPlugin>>,
    manifests: Vec<PluginManifest>,
    providers: Vec<Arc<dyn CommandProvider>>,
    actions: Vec<RegisteredAction>,
    action_index: HashMap<&'static str, usize>,
    /// Số plug-in đầu danh sách đang chạy. Giữ khóa suốt `start_all`/`stop_all` để hai lời gọi
    /// đồng thời không xen kẽ `start` với `stop`.
    started: Mutex<usize>,
}

impl PluginRegistry {
    /// Manifest theo thứ tự đăng ký.
    pub fn manifests(&self) -> &[PluginManifest] {
        &self.manifests
    }

    /// Mọi nguồn tìm kiếm theo thứ tự đăng ký.
    pub fn command_providers(&self) -> &[Arc<dyn CommandProvider>] {
        &self.providers
    }

    /// Khởi động tuần tự theo thứ tự đăng ký. Không làm gì nếu đã khởi động.
    ///
    /// Khi một plug-in lỗi hoặc panic, mọi tác vụ được tạo từ lúc bắt đầu `start_all` bị hủy, các
    /// plug-in đã khởi động được dừng theo thứ tự ngược, rồi lỗi được trả về.
    pub fn start_all(&self, ctx: &PluginContext) -> Result<(), PluginError> {
        let mut started = lock(&self.started);
        if *started == self.plugins.len() {
            return Ok(());
        }
        let first_new_job = ctx.jobs().next_job_id();
        for (plugin, manifest) in self.plugins.iter().zip(&self.manifests) {
            let result = catch_panic(|| plugin.start(ctx)).unwrap_or_else(|reason| {
                Err(PluginError::StartFailed {
                    plugin_id: manifest.id.to_owned(),
                    reason: format!("panic: {reason}"),
                })
            });
            if let Err(error) = result {
                tracing::error!(plugin = manifest.id, %error, "khởi động thất bại, đang hoàn tác");
                ctx.jobs().cancel_from(first_new_job);
                self.stop_started(&mut started);
                return Err(error);
            }
            *started += 1;
        }
        Ok(())
    }

    /// Dừng các plug-in đang chạy theo thứ tự ngược. Gọi lại nhiều lần không có tác dụng thêm.
    pub fn stop_all(&self) {
        self.stop_started(&mut lock(&self.started));
    }

    fn stop_started(&self, started: &mut usize) {
        while *started > 0 {
            *started -= 1;
            let index = *started;
            if let Err(reason) = catch_panic(|| self.plugins[index].stop()) {
                tracing::error!(
                    plugin = self.manifests[index].id,
                    reason,
                    "plugin panic khi dừng"
                );
            }
        }
    }

    /// Các hành động hỗ trợ `payload`, theo thứ tự đăng ký.
    pub fn actions_for(&self, payload: &ActionPayload) -> Vec<ActionDescriptor> {
        self.actions
            .iter()
            .filter_map(|action| match action.describe(payload) {
                Ok(descriptor) => descriptor,
                Err(error) => {
                    tracing::warn!(action = action.id, %error, "bỏ qua hành động lỗi");
                    None
                }
            })
            .collect()
    }

    /// Thực thi hành động sau khi kiểm tra lại nó có hỗ trợ `payload`.
    ///
    /// Không tự hỏi xác nhận: giao diện phải làm việc đó khi `risk` là
    /// [`ActionRisk::Destructive`](crate::ActionRisk::Destructive).
    pub fn execute_action(
        &self,
        id: &str,
        ctx: &PluginContext,
        payload: ActionPayload,
    ) -> Result<ActionOutcome, ActionError> {
        let action = self
            .action_index
            .get(id)
            .map(|index| &self.actions[*index])
            .ok_or_else(|| {
                ActionError::Internal(
                    RegistryError::ActionNotFound { id: id.to_owned() }.to_string(),
                )
            })?;
        if action.describe(&payload)?.is_none() {
            return Err(ActionError::UnsupportedPayload(id.to_owned()));
        }
        catch_panic(|| action.handler.execute(ctx, payload)).unwrap_or_else(|reason| {
            tracing::error!(action = action.id, reason, "hành động panic");
            Err(ActionError::Panicked(reason))
        })
    }
}

impl RegisteredAction {
    fn describe(&self, payload: &ActionPayload) -> Result<Option<ActionDescriptor>, ActionError> {
        let descriptor =
            catch_panic(|| self.handler.describe(payload)).map_err(ActionError::Panicked)?;
        match descriptor {
            Some(descriptor) if descriptor.id != self.id => Err(ActionError::Internal(format!(
                "mô tả mang định danh '{}' thay vì '{}'",
                descriptor.id, self.id
            ))),
            other => Ok(other),
        }
    }
}

impl fmt::Debug for PluginRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let actions: Vec<_> = self.actions.iter().map(|a| a.id).collect();
        f.debug_struct("PluginRegistry")
            .field("manifests", &self.manifests)
            .field("actions", &actions)
            .finish_non_exhaustive()
    }
}

fn plugin_panicked(plugin_id: &str, reason: String) -> RegistryError {
    RegistryError::PluginPanicked {
        plugin_id: plugin_id.to_owned(),
        reason,
    }
}

fn claim(seen: &mut HashSet<&'static str>, id: &'static str) -> Result<(), RegistryError> {
    if seen.insert(id) {
        Ok(())
    } else {
        Err(RegistryError::DuplicateId { id: id.to_owned() })
    }
}

fn check_member(
    seen: &mut HashSet<&'static str>,
    plugin_id: &str,
    id: &'static str,
) -> Result<(), RegistryError> {
    let namespace = match id.split_once('.') {
        Some((namespace, name)) if is_valid_segment(namespace) && is_valid_segment(name) => {
            namespace
        }
        _ => {
            return Err(RegistryError::InvalidId {
                id: id.to_owned(),
                reason: "định danh lệnh và hành động phải có dạng <plugin>.<tên>, \
                         mỗi phần khớp ^[a-z][a-z0-9_-]*$"
                    .to_owned(),
            });
        }
    };
    if namespace != plugin_id {
        return Err(RegistryError::NamespaceMismatch {
            plugin_id: plugin_id.to_owned(),
            member_id: id.to_owned(),
        });
    }
    claim(seen, id)
}

/// Tương đương `^[a-z][a-z0-9_-]*$`.
fn is_valid_segment(segment: &str) -> bool {
    let mut bytes = segment.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::is_valid_segment;

    #[test]
    fn segment_matches_regex() {
        for ok in ["a", "quick-hub", "x9_-", "a-"] {
            assert!(is_valid_segment(ok), "{ok}");
        }
        for bad in [
            "", "9a", "-a", "_a", "A", "aB", "a.b", "a b", "đ", "aé", "a\n",
        ] {
            assert!(!is_valid_segment(bad), "{bad:?}");
        }
    }
}
