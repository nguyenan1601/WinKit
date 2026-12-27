//! Chạy `VietTextPlugin` qua `PluginRegistry` và `QueryCoordinator` thật.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use winkit_core::{
    ActionError, ActionOutcome, ActionPayload, ActionRisk, CommandItem, JobManager,
    JobManagerConfig, PluginContext, PluginRegistry, PluginRegistryBuilder, QueryCoordinator,
    QueryEvent,
};
use winkit_plugins::VietTextPlugin;

const MONEY: &str = "viet-text.read-money";
const VNI: &str = "viet-text.from-vni";
const TCVN3: &str = "viet-text.from-tcvn3";

struct Fixture {
    registry: Arc<PluginRegistry>,
    ctx: PluginContext,
    _runtime: tokio::runtime::Runtime,
}

impl Fixture {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .unwrap();
        let jobs = JobManager::new(runtime.handle().clone(), JobManagerConfig::default());
        let ctx = PluginContext::new(Arc::new(jobs), CancellationToken::new());
        let registry = PluginRegistryBuilder::new()
            .register(Arc::new(VietTextPlugin))
            .build()
            .unwrap();
        registry.start_all(&ctx).unwrap();
        Self {
            registry,
            ctx,
            _runtime: runtime,
        }
    }

    fn action_ids(&self, text: &str) -> Vec<&'static str> {
        self.registry
            .actions_for(&ActionPayload::Text(text.into()))
            .iter()
            .map(|action| action.id)
            .collect()
    }

    fn run(&self, id: &str, text: &str) -> Result<String, ActionError> {
        let payload = ActionPayload::Text(text.into());
        match self.registry.execute_action(id, &self.ctx, payload)? {
            ActionOutcome::CopyText(text) => Ok(text),
            other => panic!("kết quả không mong đợi: {other:?}"),
        }
    }

    /// Kết quả cuối cùng của một truy vấn, lấy khi bộ điều phối báo hoàn tất.
    fn search(&self, raw: &str) -> Vec<CommandItem> {
        let (sender, receiver) = mpsc::channel();
        let coordinator = QueryCoordinator::new(
            self.registry.command_providers().to_vec(),
            2,
            Arc::new(move |event| {
                let _ = sender.send(event);
            }),
        );
        let query = coordinator.submit(raw, 50);
        let mut latest = Vec::new();
        loop {
            match receiver.recv_timeout(Duration::from_secs(10)).unwrap() {
                QueryEvent::Results { id, items } if id == query => latest = items,
                QueryEvent::Completed(id) if id == query => return latest,
                _ => {}
            }
        }
    }
}

#[test]
fn registers_with_the_contract_ids() {
    let fixture = Fixture::new();
    assert_eq!(fixture.registry.manifests()[0].id, "viet-text");
    let providers: Vec<_> = fixture
        .registry
        .command_providers()
        .iter()
        .map(|provider| provider.id())
        .collect();
    assert_eq!(providers, ["viet-text.convert"]);
    fixture.registry.stop_all();
    fixture.registry.stop_all();
}

#[test]
fn reads_money_through_the_registry() {
    let fixture = Fixture::new();
    let actions = fixture
        .registry
        .actions_for(&ActionPayload::Text("1.200.000".into()));
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].id, MONEY);
    assert_eq!(actions[0].icon_key, "money");
    assert_eq!(actions[0].risk, ActionRisk::Safe);
    assert_eq!(
        actions[0].subtitle.as_deref(),
        Some("một triệu hai trăm nghìn đồng")
    );
    assert_eq!(
        fixture.run(MONEY, "1.200.000").unwrap(),
        "một triệu hai trăm nghìn đồng"
    );
    // Ký hiệu "đ" chỉ có trong Unicode không được kéo theo hành động chuyển mã.
    assert_eq!(fixture.action_ids("1,200,000đ"), [MONEY]);
}

#[test]
fn converts_legacy_text_through_the_registry() {
    let fixture = Fixture::new();
    let samples = [
        (VNI, "Coäng hoøa xaõ hoäi chuû nghóa Vieät Nam"),
        (TCVN3, "Céng hßa x· héi chñ nghÜa ViÖt Nam"),
    ];
    for (id, legacy) in samples {
        let actions = fixture
            .registry
            .actions_for(&ActionPayload::Text(legacy.into()));
        let action = actions.iter().find(|action| action.id == id).unwrap();
        assert_eq!(action.icon_key, "text-convert");
        assert_eq!(action.risk, ActionRisk::Safe);
        assert_eq!(
            action.subtitle.as_deref(),
            Some("Cộng hòa xã hội chủ nghĩa Việt Nam")
        );
        assert_eq!(
            fixture.run(id, legacy).unwrap(),
            "Cộng hòa xã hội chủ nghĩa Việt Nam"
        );
    }
}

#[test]
fn undetected_text_can_still_be_converted_by_choice() {
    let fixture = Fixture::new();
    // Một từ là quá ít để tự nhận diện, nhưng cả hai cách giải mã đều làm đổi văn bản.
    assert_eq!(winkit_plugins::detect_legacy_encoding("Vieät"), None);
    assert_eq!(fixture.action_ids("Vieät"), [VNI, TCVN3]);
    assert_eq!(fixture.run(VNI, "Vieät").unwrap(), "Việt");

    let actions = fixture
        .registry
        .actions_for(&ActionPayload::Text("Vieät".into()));
    let subtitle = actions[0].subtitle.as_deref().unwrap();
    assert!(subtitle.starts_with("Chưa chắc"), "{subtitle}");
    assert!(subtitle.ends_with("Việt"), "{subtitle}");
}

#[test]
fn keeps_line_breaks_in_the_result_but_not_in_the_preview() {
    let fixture = Fixture::new();
    let line = "Coäng hoøa xaõ hoäi\r\n";
    let legacy = line.repeat(200);
    assert_eq!(
        fixture.run(VNI, &legacy).unwrap(),
        "Cộng hòa xã hội\r\n".repeat(200)
    );
    let actions = fixture
        .registry
        .actions_for(&ActionPayload::Text(legacy.into()));
    let preview = actions[0].subtitle.as_deref().unwrap();
    assert!(!preview.contains(['\r', '\n']));
    assert!(preview.ends_with('…'));
    assert!(preview.chars().count() <= 121);
}

#[test]
fn irrelevant_payloads_have_no_actions() {
    let fixture = Fixture::new();
    for text in ["", "hello world", "Cộng hòa xã hội", "漢字", "192.168.1.1"] {
        assert!(fixture.action_ids(text).is_empty(), "{text}");
    }
    let files = ActionPayload::Files(vec![PathBuf::from("1200000")].into());
    let process = ActionPayload::Process {
        pid: 1,
        started_at: 0,
    };
    for payload in [files, process] {
        assert!(fixture.registry.actions_for(&payload).is_empty());
        for id in [MONEY, VNI, TCVN3] {
            let result = fixture
                .registry
                .execute_action(id, &fixture.ctx, payload.clone());
            assert!(matches!(result, Err(ActionError::UnsupportedPayload(_))));
        }
    }
    assert!(matches!(
        fixture.run(MONEY, "abc"),
        Err(ActionError::UnsupportedPayload(_))
    ));
}

#[test]
fn provider_offers_the_reading_as_the_title() {
    let fixture = Fixture::new();
    // Khoảng trắng và "đ" chỉ còn trong chuỗi thô, không còn trong truy vấn đã gập dấu.
    let raw = " 1,200,000đ ";
    let items = fixture.search(raw);
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.title, "một triệu hai trăm nghìn đồng");
    assert_eq!(item.provider_id, "viet-text.convert");
    assert_eq!(item.icon_key, "money");
    assert_eq!(item.default_action_id, Some(MONEY));
    let Some(ActionPayload::Text(text)) = &item.payload else {
        panic!("payload phải là văn bản: {:?}", item.payload);
    };
    assert_eq!(&**text, raw);
    assert_eq!(
        fixture.run(MONEY, text).unwrap(),
        "một triệu hai trăm nghìn đồng"
    );
}

#[test]
fn provider_offers_detected_legacy_text() {
    let fixture = Fixture::new();
    for (raw, action) in [("Vieät Nam", VNI), ("ViÖt Nam", TCVN3)] {
        let items = fixture.search(raw);
        assert_eq!(items.len(), 1, "{raw}");
        assert_eq!(items[0].title, "Việt Nam");
        assert_eq!(items[0].icon_key, "text-convert");
        assert_eq!(items[0].default_action_id, Some(action));
    }
}

#[test]
fn provider_stays_quiet_for_ordinary_queries() {
    let fixture = Fixture::new();
    for raw in [
        "",
        "chrome",
        "365",
        "hợp đồng",
        "café",
        "Vieät",
        "0912345678",
    ] {
        assert!(fixture.search(raw).is_empty(), "{raw}");
    }
}

#[test]
fn numbers_that_look_like_names_rank_below_explicit_amounts() {
    let fixture = Fixture::new();
    let score = |raw: &str| fixture.search(raw)[0].score;
    assert!(score("2026") < score("1200000"));
    assert!(score("4k") < score("1200000"));
    assert!(score("1200000") < score("1.200.000"));
}
