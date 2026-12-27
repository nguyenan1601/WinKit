//! Phần nền của ứng dụng: runtime, tác vụ, plugin và bộ điều phối truy vấn.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::{Builder, Handle, Runtime};
use tokio_util::sync::CancellationToken;
use winkit_core::{
    JobManager, JobManagerConfig, PluginContext, PluginError, PluginRegistry,
    PluginRegistryBuilder, Query, QueryCoordinator, QueryEventSink, QueryId, RegistryError,
    WinKitPlugin,
};

/// Thời gian chờ tác vụ tự dừng khi thoát.
const JOB_GRACE: Duration = Duration::from_secs(3);
const RUNTIME_GRACE: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("không tạo được luồng nền: {0}")]
    Runtime(#[from] io::Error),
    #[error("danh sách plugin không hợp lệ: {0}")]
    Registry(#[from] RegistryError),
    #[error(transparent)]
    Plugin(#[from] PluginError),
}

pub struct Services {
    runtime: Runtime,
    jobs: Arc<JobManager>,
    registry: Arc<PluginRegistry>,
    context: PluginContext,
    coordinator: QueryCoordinator,
}

impl Services {
    pub fn start(
        plugins: Vec<Arc<dyn WinKitPlugin>>,
        on_query_event: QueryEventSink,
    ) -> Result<Self, StartError> {
        let registry = plugins
            .into_iter()
            .fold(PluginRegistryBuilder::new(), |builder, plugin| {
                builder.register(plugin)
            })
            .build()?;
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("winkit-async")
            .enable_all()
            .build()?;
        let jobs = Arc::new(JobManager::new(
            runtime.handle().clone(),
            JobManagerConfig::default(),
        ));
        let context = PluginContext::new(Arc::clone(&jobs), CancellationToken::new());
        registry.start_all(&context)?;
        let threads = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .clamp(2, 4);
        let coordinator = QueryCoordinator::new(
            registry.command_providers().to_vec(),
            threads,
            on_query_event,
        );
        Ok(Self {
            runtime,
            jobs,
            registry,
            context,
            coordinator,
        })
    }

    pub fn handle(&self) -> &Handle {
        self.runtime.handle()
    }

    pub fn jobs(&self) -> &Arc<JobManager> {
        &self.jobs
    }

    pub fn registry(&self) -> &Arc<PluginRegistry> {
        &self.registry
    }

    pub fn context(&self) -> &PluginContext {
        &self.context
    }

    pub fn submit(&self, text: &str) -> QueryId {
        self.coordinator.submit(text, Query::DEFAULT_LIMIT)
    }

    pub fn cancel_query(&self) {
        self.coordinator.cancel_active();
    }

    /// Dừng theo thứ tự ngược với lúc khởi động. Có thể mất vài giây nên phải chạy ngoài luồng
    /// giao diện. Trả `false` nếu còn tác vụ chưa chịu dừng khi hết thời gian chờ.
    pub fn shutdown(self) -> bool {
        self.coordinator.cancel_active();
        drop(self.coordinator);
        self.context.shutdown_token().cancel();
        let finished = self.runtime.block_on(self.jobs.shutdown(JOB_GRACE));
        if !finished {
            tracing::warn!("còn tác vụ chưa dừng khi thoát");
        }
        self.registry.stop_all();
        self.runtime.shutdown_timeout(RUNTIME_GRACE);
        finished
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::mpsc;

    use winkit_core::{
        ActionHandler, CommandProvider, JobError, PluginManifest, QueryEvent, SpawnError,
    };
    use winkit_plugins::VietTextPlugin;

    use super::*;

    struct Recorder {
        log: Arc<Mutex<Vec<&'static str>>>,
        jobs: Mutex<Option<Arc<JobManager>>>,
    }

    impl WinKitPlugin for Recorder {
        fn manifest(&self) -> &PluginManifest {
            &PluginManifest {
                id: "recorder",
                name: "Recorder",
                version: "1",
                description: "",
            }
        }
        fn start(&self, ctx: &PluginContext) -> Result<(), PluginError> {
            self.log.lock().unwrap().push("start");
            *self.jobs.lock().unwrap() = Some(Arc::clone(ctx.jobs()));
            Ok(())
        }
        fn stop(&self) {
            let jobs = self.jobs.lock().unwrap().take();
            // Tới lượt plugin dừng thì JobManager đã phải từ chối việc mới.
            if let Some(jobs) = jobs {
                let refused = jobs.spawn_blocking("muộn", |_| Err(JobError::Internal("".into())));
                assert_eq!(refused, Err(SpawnError::ShuttingDown));
                self.log.lock().unwrap().push("stop");
            }
        }
        fn commands(&self) -> Vec<Arc<dyn CommandProvider>> {
            Vec::new()
        }
        fn actions(&self) -> Vec<Arc<dyn ActionHandler>> {
            Vec::new()
        }
    }

    #[test]
    fn shutdown_cancels_jobs_before_stopping_plugins() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let plugin = Recorder {
            log: Arc::clone(&log),
            jobs: Mutex::new(None),
        };
        let services = Services::start(vec![Arc::new(plugin)], Arc::new(|_| {})).unwrap();
        let job_log = Arc::clone(&log);
        let (started, running) = mpsc::channel();
        services
            .jobs()
            .spawn_async("chờ hủy", move |ctx| async move {
                started.send(()).unwrap();
                ctx.cancel_token().cancelled().await;
                job_log.lock().unwrap().push("job");
                Err(JobError::Internal("đã hủy".into()))
            })
            .unwrap();
        running.recv().unwrap();
        assert!(services.shutdown());
        assert_eq!(*log.lock().unwrap(), ["start", "job", "stop"]);
    }

    #[test]
    fn viet_text_answers_an_amount() {
        let (sender, events) = mpsc::channel();
        let sink: QueryEventSink = Arc::new(move |event| {
            let _ = sender.send(event);
        });
        let services = Services::start(vec![Arc::new(VietTextPlugin)], sink).unwrap();
        let id = services.submit("1250000");
        let mut titles = Vec::new();
        loop {
            match events.recv().unwrap() {
                QueryEvent::Results { id: from, items } if from == id => {
                    titles = items.into_iter().map(|item| item.title).collect();
                }
                QueryEvent::Completed(from) if from == id => break,
                _ => {}
            }
        }
        assert_eq!(titles.len(), 1);
        assert_eq!(
            titles[0].to_lowercase(),
            "một triệu hai trăm năm mươi nghìn đồng"
        );
        services.shutdown();
    }
}
