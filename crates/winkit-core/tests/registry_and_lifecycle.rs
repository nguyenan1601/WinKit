//! Đăng ký, vòng đời và thực thi hành động.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;
use winkit_core::*;

type Log = Arc<Mutex<Vec<String>>>;
type StartFn = Box<dyn Fn(&PluginContext) -> Result<(), PluginError> + Send + Sync>;

struct TestPlugin {
    manifest: PluginManifest,
    commands: Vec<&'static str>,
    actions: Vec<Arc<dyn ActionHandler>>,
    log: Log,
    start: StartFn,
    panic_on_stop: bool,
    declaration_calls: [AtomicUsize; 3],
}

impl TestPlugin {
    fn new(id: &'static str) -> Self {
        Self {
            manifest: PluginManifest {
                id,
                name: "Thử",
                version: "1.0.0",
                description: "",
            },
            commands: Vec::new(),
            actions: Vec::new(),
            log: Log::default(),
            start: Box::new(|_| Ok(())),
            panic_on_stop: false,
            declaration_calls: Default::default(),
        }
    }

    fn commands(mut self, ids: &[&'static str]) -> Self {
        self.commands = ids.to_vec();
        self
    }

    fn action(mut self, handler: impl ActionHandler + 'static) -> Self {
        self.actions.push(Arc::new(handler));
        self
    }

    fn log(mut self, log: &Log) -> Self {
        self.log = Arc::clone(log);
        self
    }

    fn on_start(
        mut self,
        start: impl Fn(&PluginContext) -> Result<(), PluginError> + Send + Sync + 'static,
    ) -> Self {
        self.start = Box::new(start);
        self
    }

    fn record(&self, event: &str) {
        let line = format!("{event} {}", self.manifest.id);
        self.log.lock().unwrap().push(line);
    }
}

struct EmptyProvider(&'static str);

impl CommandProvider for EmptyProvider {
    fn id(&self) -> &'static str {
        self.0
    }
    fn query(&self, _: &Query, _: &ResultSink, _: &CancellationToken) {}
}

impl WinKitPlugin for TestPlugin {
    fn manifest(&self) -> &PluginManifest {
        self.declaration_calls[0].fetch_add(1, Ordering::SeqCst);
        &self.manifest
    }
    fn start(&self, ctx: &PluginContext) -> Result<(), PluginError> {
        self.record("start");
        (self.start)(ctx)
    }
    fn stop(&self) {
        self.record("stop");
        assert!(!self.panic_on_stop, "hỏng khi dừng");
    }
    fn commands(&self) -> Vec<Arc<dyn CommandProvider>> {
        self.declaration_calls[1].fetch_add(1, Ordering::SeqCst);
        self.commands
            .iter()
            .map(|id| Arc::new(EmptyProvider(id)) as Arc<dyn CommandProvider>)
            .collect()
    }
    fn actions(&self) -> Vec<Arc<dyn ActionHandler>> {
        self.declaration_calls[2].fetch_add(1, Ordering::SeqCst);
        self.actions.clone()
    }
}

type ExecuteFn =
    Box<dyn Fn(&PluginContext, ActionPayload) -> Result<ActionOutcome, ActionError> + Send + Sync>;

struct TestAction {
    id: &'static str,
    described_id: &'static str,
    supports: fn(&ActionPayload) -> bool,
    execute: ExecuteFn,
}

fn action(id: &'static str) -> TestAction {
    TestAction {
        id,
        described_id: id,
        supports: |payload| matches!(payload, ActionPayload::Text(_)),
        execute: Box::new(|_, _| Ok(ActionOutcome::Done { message: None })),
    }
}

impl TestAction {
    fn executes(
        mut self,
        f: impl Fn(&PluginContext, ActionPayload) -> Result<ActionOutcome, ActionError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.execute = Box::new(f);
        self
    }

    fn supports(mut self, supports: fn(&ActionPayload) -> bool) -> Self {
        self.supports = supports;
        self
    }
}

impl ActionHandler for TestAction {
    fn id(&self) -> &'static str {
        self.id
    }
    fn describe(&self, payload: &ActionPayload) -> Option<ActionDescriptor> {
        (self.supports)(payload).then(|| ActionDescriptor {
            id: self.described_id,
            label: self.id.to_owned(),
            subtitle: None,
            icon_key: "test",
            risk: ActionRisk::Safe,
        })
    }
    fn execute(
        &self,
        ctx: &PluginContext,
        payload: ActionPayload,
    ) -> Result<ActionOutcome, ActionError> {
        (self.execute)(ctx, payload)
    }
}

fn build(plugins: Vec<TestPlugin>) -> Result<Arc<PluginRegistry>, RegistryError> {
    plugins
        .into_iter()
        .fold(PluginRegistryBuilder::new(), |builder, plugin| {
            builder.register(Arc::new(plugin))
        })
        .build()
}

fn context() -> PluginContext {
    let jobs = JobManager::new(
        tokio::runtime::Handle::current(),
        JobManagerConfig::default(),
    );
    PluginContext::new(Arc::new(jobs), CancellationToken::new())
}

fn text(value: &str) -> ActionPayload {
    ActionPayload::Text(value.into())
}

fn ids(descriptors: &[ActionDescriptor]) -> Vec<&'static str> {
    descriptors.iter().map(|d| d.id).collect()
}

#[test]
fn valid_plugins_keep_registration_order_and_are_declared_once() {
    let first = Arc::new(
        TestPlugin::new("zeta")
            .commands(&["zeta.find"])
            .action(action("zeta.run")),
    );
    let second = Arc::new(TestPlugin::new("alpha-2").commands(&["alpha-2.a", "alpha-2.b_1"]));
    let registry = PluginRegistryBuilder::new()
        .register(first.clone())
        .register(second.clone())
        .build()
        .unwrap();

    let manifests: Vec<_> = registry.manifests().iter().map(|m| m.id).collect();
    assert_eq!(manifests, ["zeta", "alpha-2"]);
    let providers: Vec<_> = registry
        .command_providers()
        .iter()
        .map(|p| p.id())
        .collect();
    assert_eq!(providers, ["zeta.find", "alpha-2.a", "alpha-2.b_1"]);
    registry.actions_for(&text("x"));
    for plugin in [first, second] {
        let calls = plugin.declaration_calls.each_ref();
        assert_eq!(calls.map(|c| c.load(Ordering::SeqCst)), [1, 1, 1]);
    }
}

#[test]
fn duplicate_ids_are_rejected_globally() {
    let duplicate = |id: &str| RegistryError::DuplicateId { id: id.to_owned() };
    assert_eq!(
        build(vec![TestPlugin::new("a"), TestPlugin::new("a")]).unwrap_err(),
        duplicate("a")
    );
    assert_eq!(
        build(vec![TestPlugin::new("a").commands(&["a.x", "a.x"])]).unwrap_err(),
        duplicate("a.x")
    );
    assert_eq!(
        build(vec![
            TestPlugin::new("a")
                .action(action("a.x"))
                .action(action("a.x"))
        ])
        .unwrap_err(),
        duplicate("a.x")
    );
    assert_eq!(
        build(vec![
            TestPlugin::new("a")
                .commands(&["a.x"])
                .action(action("a.x"))
        ])
        .unwrap_err(),
        duplicate("a.x"),
        "lệnh và hành động dùng chung không gian định danh"
    );
}

#[test]
fn malformed_ids_are_rejected() {
    for bad in ["", "Quick", "9hub", "a.b", "tiện-ích"] {
        let error = build(vec![TestPlugin::new(bad)]).unwrap_err();
        assert!(
            matches!(&error, RegistryError::InvalidId { id, .. } if id == bad),
            "{error:?}"
        );
    }
    for bad in ["x", "a.", ".x", "a.X", "a.b.c", "a x.y"] {
        for plugin in [
            TestPlugin::new("a").commands(&[bad]),
            TestPlugin::new("a").action(action(bad)),
        ] {
            let error = build(vec![plugin]).unwrap_err();
            assert!(
                matches!(&error, RegistryError::InvalidId { id, .. } if id == bad),
                "{error:?}"
            );
        }
    }
}

#[test]
fn foreign_namespace_is_rejected() {
    for plugin in [
        TestPlugin::new("a").commands(&["ab.x"]),
        TestPlugin::new("a").action(action("ab.x")),
    ] {
        assert_eq!(
            build(vec![plugin]).unwrap_err(),
            RegistryError::NamespaceMismatch {
                plugin_id: "a".into(),
                member_id: "ab.x".into()
            }
        );
    }
}

#[test]
fn panic_while_declaring_becomes_an_error() {
    struct Broken;
    impl WinKitPlugin for Broken {
        fn manifest(&self) -> &PluginManifest {
            const MANIFEST: PluginManifest = PluginManifest {
                id: "broken",
                name: "",
                version: "",
                description: "",
            };
            &MANIFEST
        }
        fn start(&self, _: &PluginContext) -> Result<(), PluginError> {
            Ok(())
        }
        fn stop(&self) {}
        fn commands(&self) -> Vec<Arc<dyn CommandProvider>> {
            panic!("chưa sẵn sàng")
        }
        fn actions(&self) -> Vec<Arc<dyn ActionHandler>> {
            Vec::new()
        }
    }
    let result = PluginRegistryBuilder::new()
        .register(Arc::new(Broken))
        .build();
    assert_eq!(
        result.unwrap_err(),
        RegistryError::PluginPanicked {
            plugin_id: "broken".into(),
            reason: "chưa sẵn sàng".into()
        }
    );
}

#[tokio::test]
async fn start_and_stop_run_in_order_and_are_idempotent() {
    let log = Log::default();
    let registry = build(vec![
        TestPlugin::new("a").log(&log),
        TestPlugin::new("b").log(&log),
        TestPlugin::new("c").log(&log),
    ])
    .unwrap();
    let ctx = context();

    registry.stop_all();
    assert!(
        log.lock().unwrap().is_empty(),
        "chưa khởi động thì không có gì để dừng"
    );

    registry.start_all(&ctx).unwrap();
    registry.start_all(&ctx).unwrap();
    registry.stop_all();
    registry.stop_all();
    assert_eq!(
        *log.lock().unwrap(),
        [
            "start a", "start b", "start c", "stop c", "stop b", "stop a"
        ]
    );

    registry.start_all(&ctx).unwrap();
    assert_eq!(
        log.lock().unwrap().len(),
        9,
        "khởi động lại được sau khi dừng"
    );
}

#[tokio::test]
async fn failed_start_rolls_back_in_reverse_and_cancels_new_jobs() {
    let log = Log::default();
    let ctx = context();
    let wait_for_cancel = |job: JobContext| async move {
        job.cancel_token().cancelled().await;
        Ok(JobReport::default())
    };
    let older = ctx
        .jobs()
        .spawn_async("có từ trước", wait_for_cancel)
        .unwrap();
    let started = Arc::new(Mutex::new(None));
    let started_in_plugin = Arc::clone(&started);

    let failure = PluginError::StartFailed {
        plugin_id: "c".into(),
        reason: "thiếu tệp".into(),
    };
    let returned = failure.clone();
    let registry = build(vec![
        TestPlugin::new("a").log(&log).on_start(move |ctx| {
            let id = ctx
                .jobs()
                .spawn_async("lập chỉ mục", wait_for_cancel)
                .unwrap();
            *started_in_plugin.lock().unwrap() = Some(id);
            Ok(())
        }),
        TestPlugin::new("b").log(&log),
        TestPlugin::new("c")
            .log(&log)
            .on_start(move |_| Err(returned.clone())),
        TestPlugin::new("d").log(&log),
    ])
    .unwrap();

    assert_eq!(registry.start_all(&ctx), Err(failure));
    assert_eq!(
        *log.lock().unwrap(),
        ["start a", "start b", "start c", "stop b", "stop a"]
    );
    let id = started.lock().unwrap().unwrap();
    let status = wait_terminal(ctx.jobs(), id).await;
    assert!(matches!(status, JobStatus::Cancelled { .. }), "{status:?}");
    let older = ctx.jobs().snapshot(older).unwrap().status;
    assert!(!older.is_terminal(), "tác vụ có từ trước không bị đụng tới");

    registry.stop_all();
    assert_eq!(
        log.lock().unwrap().len(),
        5,
        "đã hoàn tác nên không dừng lại lần nữa"
    );
}

#[tokio::test]
async fn panics_in_lifecycle_are_contained() {
    let log = Log::default();
    let mut fragile = TestPlugin::new("b").log(&log);
    fragile.panic_on_stop = true;
    let registry = build(vec![
        TestPlugin::new("a").log(&log),
        fragile,
        TestPlugin::new("c")
            .log(&log)
            .on_start(|_| panic!("hỏng rồi")),
    ])
    .unwrap();
    let error = registry.start_all(&context()).unwrap_err();
    assert!(
        matches!(&error, PluginError::StartFailed { plugin_id, reason }
            if plugin_id == "c" && reason.contains("hỏng rồi")),
        "{error:?}"
    );
    assert_eq!(
        *log.lock().unwrap(),
        ["start a", "start b", "start c", "stop b", "stop a"],
        "b panic khi dừng không ngăn a được dừng"
    );
}

#[tokio::test]
async fn actions_for_filters_and_keeps_order() {
    let mut liar = action("a.liar");
    liar.described_id = "a.other";
    let registry = build(vec![
        TestPlugin::new("a")
            .action(action("a.second-name"))
            .action(liar)
            .action(action("a.panics").supports(|_| panic!("describe hỏng")))
            .action(action("a.files").supports(|p| matches!(p, ActionPayload::Files(_)))),
        TestPlugin::new("b")
            .action(action("b.text"))
            .action(action("b.open").supports(|p| matches!(p, ActionPayload::Empty))),
    ])
    .unwrap();

    assert_eq!(
        ids(&registry.actions_for(&text("x"))),
        ["a.second-name", "b.text"]
    );
    assert_eq!(
        ids(&registry.actions_for(&ActionPayload::Empty)),
        ["b.open"]
    );

    let ctx = context();
    assert!(matches!(
        registry.execute_action("a.liar", &ctx, text("x")),
        Err(ActionError::Internal(_))
    ));
    assert_eq!(
        registry
            .execute_action("a.panics", &ctx, text("x"))
            .unwrap_err(),
        ActionError::Panicked("describe hỏng".into())
    );
}

#[tokio::test]
async fn execute_checks_id_and_payload_before_running() {
    let runs = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&runs);
    let registry = build(vec![TestPlugin::new("a").action(action("a.run").executes(
        move |_, _| {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(ActionOutcome::Done { message: None })
        },
    ))])
    .unwrap();
    let ctx = context();

    let error = registry
        .execute_action("a.missing", &ctx, text("x"))
        .unwrap_err();
    assert!(
        matches!(&error, ActionError::Internal(message) if message.contains("a.missing")),
        "{error:?}"
    );
    assert!(matches!(
        registry.execute_action("a.run", &ctx, ActionPayload::Empty),
        Err(ActionError::UnsupportedPayload(_))
    ));
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    registry.execute_action("a.run", &ctx, text("x")).unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

async fn wait_terminal(jobs: &JobManager, id: JobId) -> JobStatus {
    let mut updates = jobs.subscribe();
    loop {
        let status = jobs.snapshot(id).unwrap().status;
        if status.is_terminal() {
            return status;
        }
        assert_ne!(updates.recv().await, Err(RecvError::Closed));
    }
}

/// Một plug-in đi qua cả ba nhánh kết quả, kèm tiến độ, hủy và panic.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fixture_plugin_end_to_end() {
    fn start(
        ctx: &PluginContext,
        job: impl FnOnce(JobContext) -> Result<JobReport, JobError> + Send + 'static,
    ) -> Result<ActionOutcome, ActionError> {
        ctx.jobs()
            .spawn_blocking("quét", job)
            .map(ActionOutcome::Started)
            .map_err(|e| ActionError::Internal(e.to_string()))
    }

    let registry = build(vec![
        TestPlugin::new("demo")
            .action(action("demo.done").executes(|_, payload| match payload {
                ActionPayload::Text(t) => Ok(ActionOutcome::Done {
                    message: Some(t.to_uppercase()),
                }),
                other => Err(ActionError::UnsupportedPayload(format!("{other:?}"))),
            }))
            .action(
                action("demo.copy").executes(|_, _| Ok(ActionOutcome::CopyText("kết quả".into()))),
            )
            .action(action("demo.navigate").executes(|_, payload| {
                Ok(ActionOutcome::Navigate {
                    view: "disk-radar",
                    payload: Some(payload),
                })
            }))
            .action(action("demo.scan").executes(|ctx, _| {
                start(ctx, |job| {
                    job.progress(JobProgress {
                        done: 3,
                        total: Some(10),
                        detail: Some("C:\\".into()),
                    });
                    while !job.is_cancelled() {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Ok(JobReport {
                        succeeded_count: 3,
                        ..JobReport::default()
                    })
                })
            }))
            .action(action("demo.crash-job").executes(|ctx, _| start(ctx, |_| panic!("nổ"))))
            .action(action("demo.crash").executes(|_, _| panic!("nổ ngay"))),
    ])
    .unwrap();
    let ctx = context();
    registry.start_all(&ctx).unwrap();
    let run = |id: &str| registry.execute_action(id, &ctx, text("chào"));

    assert!(matches!(run("demo.done"),
        Ok(ActionOutcome::Done { message: Some(m) }) if m == "CHÀO"));
    assert!(matches!(run("demo.copy"), Ok(ActionOutcome::CopyText(t)) if t == "kết quả"));
    assert!(matches!(run("demo.navigate"),
        Ok(ActionOutcome::Navigate { view: "disk-radar", payload: Some(ActionPayload::Text(t)) })
            if &*t == "chào"));
    assert_eq!(
        run("demo.crash").unwrap_err(),
        ActionError::Panicked("nổ ngay".into())
    );

    let mut updates = ctx.jobs().subscribe();
    let Ok(ActionOutcome::Started(id)) = run("demo.scan") else {
        panic!("phải trả Started");
    };
    loop {
        let update = updates.recv().await.unwrap();
        if matches!(&update.status, JobStatus::Running(p) if p.done == 3) {
            break;
        }
    }
    assert!(ctx.jobs().cancel(id));
    let status = wait_terminal(ctx.jobs(), id).await;
    assert!(
        matches!(&status, JobStatus::Cancelled { partial_report: Some(r) } if r.succeeded_count == 3),
        "{status:?}"
    );

    let Ok(ActionOutcome::Started(id)) = run("demo.crash-job") else {
        panic!("phải trả Started");
    };
    assert_eq!(
        wait_terminal(ctx.jobs(), id).await,
        JobStatus::Failed {
            error: JobError::Panicked("nổ".into()),
            partial_report: None
        }
    );
    registry.stop_all();
}
