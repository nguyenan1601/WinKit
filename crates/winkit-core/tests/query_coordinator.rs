//! Điều phối truy vấn. Các test chờ bằng kênh; hạn chờ chỉ để báo lỗi thay vì treo.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;
use winkit_core::*;

const DEADLINE: Duration = Duration::from_secs(20);

struct FnProvider<F>(&'static str, F);

impl<F> CommandProvider for FnProvider<F>
where
    F: Fn(&Query, &ResultSink, &CancellationToken) + Send + Sync,
{
    fn id(&self) -> &'static str {
        self.0
    }
    fn query(&self, q: &Query, sink: &ResultSink, cancel: &CancellationToken) {
        (self.1)(q, sink, cancel);
    }
}

fn provider<F>(id: &'static str, f: F) -> Arc<dyn CommandProvider>
where
    F: Fn(&Query, &ResultSink, &CancellationToken) + Send + Sync + 'static,
{
    Arc::new(FnProvider(id, f))
}

fn item(key: &str, score: u32) -> CommandItem {
    CommandItem {
        key: key.to_owned(),
        provider_id: "test.provider",
        title: key.to_owned(),
        subtitle: None,
        icon_key: "test",
        score,
        payload: None,
        default_action_id: None,
    }
}

fn coordinator(
    providers: Vec<Arc<dyn CommandProvider>>,
    threads: usize,
) -> (QueryCoordinator, Receiver<QueryEvent>) {
    let (tx, rx) = channel();
    let on_event: QueryEventSink = Arc::new(move |event| drop(tx.send(event)));
    (QueryCoordinator::new(providers, threads, on_event), rx)
}

fn keys(items: &[CommandItem]) -> Vec<&str> {
    items.iter().map(|i| i.key.as_str()).collect()
}

/// Đọc tới `Completed(id)`, trả các ảnh chụp `Results`. Sự kiện của truy vấn khác là lỗi.
fn until_completed(events: &Receiver<QueryEvent>, id: QueryId) -> Vec<Vec<CommandItem>> {
    let mut snapshots = Vec::new();
    loop {
        match events.recv_timeout(DEADLINE).expect("thiếu Completed") {
            QueryEvent::Results { id: got, items } => {
                assert_eq!(got, id);
                snapshots.push(items);
            }
            QueryEvent::Completed(got) => {
                assert_eq!(got, id);
                return snapshots;
            }
            other => panic!("sự kiện lạ: {other:?}"),
        }
    }
}

fn expect_results(events: &Receiver<QueryEvent>, id: QueryId, expected: &[&str]) {
    match events.recv_timeout(DEADLINE).expect("thiếu Results") {
        QueryEvent::Results { id: got, items } => {
            assert_eq!((got, keys(&items).as_slice()), (id, expected));
        }
        other => panic!("{other:?}"),
    }
}

/// Cổng chặn provider cho tới khi test mở.
struct Gate {
    entered: Receiver<QueryId>,
    release: Sender<()>,
}

/// Provider phớt lờ tín hiệu hủy: báo đã vào, đợi một lần mở cổng rồi mới đẩy kết quả.
fn stubborn(id: &'static str, pushes: Sender<(QueryId, bool)>) -> (Arc<dyn CommandProvider>, Gate) {
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let provider = provider(id, move |q, sink, _| {
        let _ = entered_tx.send(q.id);
        let _ = release_rx.lock().unwrap().recv();
        let _ = pushes.send((q.id, sink.push(item(id, 1))));
    });
    (provider, Gate { entered, release })
}

#[test]
fn merges_top_k_with_deterministic_tie_break() {
    let first = provider("t.first", |_, sink, _| {
        for (key, score) in [("z", 100), ("b", 300), ("a", 300), ("low", 1)] {
            assert!(sink.push(item(key, score)));
        }
    });
    let second = provider("t.second", |_, sink, _| {
        for (key, score) in [("0", 300), ("top", 900), ("1", 100)] {
            assert!(sink.push(item(key, score)));
        }
    });
    let (coordinator, events) = coordinator(vec![first, second], 2);
    for _ in 0..50 {
        let id = coordinator.submit("x", 6);
        let snapshots = until_completed(&events, id);
        // Điểm giảm dần, rồi thứ tự provider, rồi khóa.
        assert_eq!(
            keys(snapshots.last().unwrap()),
            ["top", "a", "b", "0", "z", "1"]
        );
    }
}

#[test]
fn completed_arrives_without_providers_or_results() {
    let (coordinator, events) = coordinator(Vec::new(), 2);
    for raw in ["abc", ""] {
        let id = coordinator.submit(raw, 10);
        assert!(until_completed(&events, id).is_empty());
    }
}

#[test]
fn empty_and_raw_queries_reach_providers_verbatim() {
    let (tx, seen) = channel();
    let probe = provider("t.probe", move |q, _, _| {
        let _ = tx.send((q.raw.to_string(), q.prepared.is_some(), q.limit));
    });
    let (coordinator, events) = coordinator(vec![probe], 2);
    for (raw, prepared) in [
        ("", false),
        ("  \u{0301} ", false),
        ("  1.200.000 đ ", true),
    ] {
        let id = coordinator.submit(raw, 7);
        assert!(until_completed(&events, id).is_empty());
        assert_eq!(seen.recv().unwrap(), (raw.to_owned(), prepared, 7));
    }
}

#[test]
fn completed_is_emitted_exactly_once_and_ids_increase() {
    let provider = provider("t.p", |_, sink, _| {
        sink.push(item("k", 1));
        drop(sink.clone());
    });
    let (coordinator, events) = coordinator(vec![provider], 2);
    let mut previous = QueryId(0);
    for _ in 0..100 {
        let id = coordinator.submit("x", 5);
        assert!(id > previous);
        previous = id;
        // `until_completed` báo lỗi nếu có sự kiện thừa của truy vấn trước.
        assert_eq!(until_completed(&events, id).len(), 1);
    }
    drop(coordinator);
    assert_eq!(
        events.recv_timeout(DEADLINE).unwrap_err(),
        RecvTimeoutError::Disconnected
    );
}

#[test]
fn stale_query_emits_nothing_after_new_submit() {
    let (pushes_tx, pushes) = channel();
    let (slow, gate) = stubborn("t.slow", pushes_tx);
    let (coordinator, events) = coordinator(vec![slow], 2);

    let old = coordinator.submit("a", 5);
    assert_eq!(gate.entered.recv_timeout(DEADLINE), Ok(old));
    let new = coordinator.submit("ab", 5);
    gate.release.send(()).unwrap();
    assert_eq!(pushes.recv_timeout(DEADLINE), Ok((old, false)));

    assert_eq!(gate.entered.recv_timeout(DEADLINE), Ok(new));
    gate.release.send(()).unwrap();
    assert_eq!(pushes.recv_timeout(DEADLINE), Ok((new, true)));
    let snapshots = until_completed(&events, new);
    assert_eq!(keys(&snapshots[0]), ["t.slow"]);
}

#[test]
fn new_submit_cancels_the_previous_token() {
    let (tx, seen) = channel();
    let patient = provider("t.patient", move |q, _, cancel| {
        let _ = tx.send(q.id);
        while q.id == QueryId(1) && !cancel.is_cancelled() {
            std::thread::yield_now();
        }
    });
    let (coordinator, events) = coordinator(vec![patient], 2);
    let old = coordinator.submit("a", 5);
    assert_eq!(seen.recv_timeout(DEADLINE), Ok(old));
    let new = coordinator.submit("b", 5);
    assert!(until_completed(&events, new).is_empty());
}

#[test]
fn pending_queries_are_replaced_not_queued() {
    let (pushes_tx, _pushes) = channel();
    let (slow, gate) = stubborn("t.slow", pushes_tx);
    let (coordinator, events) = coordinator(vec![slow], 2);

    let first = coordinator.submit("0", 5);
    assert_eq!(gate.entered.recv_timeout(DEADLINE), Ok(first));
    let mut last = first;
    for n in 1..=50 {
        last = coordinator.submit(&n.to_string(), 5);
    }
    gate.release.send(()).unwrap();
    gate.release.send(()).unwrap();
    until_completed(&events, last);
    assert_eq!(gate.entered.try_iter().collect::<Vec<_>>(), [last]);
}

#[test]
fn hung_providers_do_not_starve_others() {
    // Bốn provider treo hẳn, nhiều hơn số luồng của một pool.
    let (pushes_tx, _pushes) = channel();
    let (mut providers, gates): (Vec<_>, Vec<_>) = ["t.h1", "t.h2", "t.h3", "t.h4"]
        .map(|id| stubborn(id, pushes_tx.clone()))
        .into_iter()
        .unzip();
    providers.push(provider("t.fast", |_, sink, _| {
        sink.push(item("fast", 1));
    }));
    let (coordinator, events) = coordinator(providers, 2);

    let first = coordinator.submit("a", 9);
    for gate in &gates {
        assert_eq!(gate.entered.recv_timeout(DEADLINE), Ok(first));
    }
    expect_results(&events, first, &["fast"]);
    let mut latest = first;
    for _ in 0..20 {
        latest = coordinator.submit("ab", 9);
        expect_results(&events, latest, &["fast"]);
    }

    // Khi các provider tỉnh lại, truy vấn mới nhất vẫn chạy đủ, bỏ qua các truy vấn ở giữa.
    for gate in &gates {
        gate.release.send(()).unwrap();
        gate.release.send(()).unwrap();
    }
    let snapshots = until_completed(&events, latest);
    assert_eq!(
        keys(snapshots.last().unwrap()),
        ["t.h1", "t.h2", "t.h3", "t.h4", "fast"]
    );
    for gate in &gates {
        assert_eq!(gate.entered.try_iter().collect::<Vec<_>>(), [latest]);
    }
}

#[test]
fn join_hung_in_one_provider_does_not_block_joins_elsewhere() {
    // Cổng chỉ mở khi `release` bị drop, sau khi mọi truy vấn đã được kiểm tra.
    let (release, gate) = channel::<()>();
    let gate = Mutex::new(gate);
    let hung = provider("t.hung", move |_, _, _| {
        nested_sum(0..64, &|| {
            let _ = gate.lock().unwrap().recv();
        });
    });
    let busy = provider("t.busy", |_, sink, _| {
        let sum = nested_sum(0..64, &std::thread::yield_now);
        sink.push(item("busy", sum));
    });
    let (coordinator, events) = coordinator(vec![hung, busy], 2);
    let mut latest = QueryId(0);
    for _ in 0..50 {
        latest = coordinator.submit("x", 5);
        expect_results(&events, latest, &["busy"]);
    }
    drop(release);
    assert!(until_completed(&events, latest).is_empty());
}

#[test]
fn provider_panic_keeps_other_results_and_completes_once() {
    let bad = provider("t.bad", |_, sink, _| {
        sink.push(item("before-panic", 5));
        let _held = sink.clone();
        panic!("provider hỏng");
    });
    let good = provider("t.good", |_, sink, _| {
        sink.push(item("good", 1));
    });
    let (coordinator, events) = coordinator(vec![bad, good], 2);
    for _ in 0..5 {
        let id = coordinator.submit("x", 5);
        let snapshots = until_completed(&events, id);
        assert_eq!(keys(snapshots.last().unwrap()), ["before-panic", "good"]);
    }
}

#[test]
fn completion_waits_for_the_last_sink_clone() {
    let (tx, sinks) = channel();
    let deferred = provider("t.async", move |_, sink, _| {
        let _ = tx.send(sink.clone());
    });
    let (coordinator, events) = coordinator(vec![deferred], 2);
    let id = coordinator.submit("x", 5);
    let sink = sinks.recv_timeout(DEADLINE).unwrap();
    assert_eq!(sink.query_id(), id);

    // Nếu Completed đến sớm thì sự kiện đầu tiên sẽ không phải Results.
    assert!(sink.push(item("late", 1)));
    match events.recv_timeout(DEADLINE).unwrap() {
        QueryEvent::Results { items, .. } => assert_eq!(keys(&items), ["late"]),
        other => panic!("{other:?}"),
    }
    drop(sink);
    assert!(until_completed(&events, id).is_empty());
}

#[test]
fn callback_may_resubmit_without_deadlock() {
    let provider = provider("t.p", |_, sink, _| {
        sink.push(item("k", 1));
    });
    let (tx, events) = channel();
    let slot: Arc<OnceLock<Weak<QueryCoordinator>>> = Arc::default();
    let slot_in_callback = Arc::clone(&slot);
    let on_event: QueryEventSink = Arc::new(move |event| {
        let resubmit = matches!(event, QueryEvent::Results { id: QueryId(1), .. });
        let _ = tx.send(event);
        if resubmit && let Some(coordinator) = slot_in_callback.get().and_then(Weak::upgrade) {
            coordinator.submit("tiếp", 5);
        }
    });
    let coordinator = Arc::new(QueryCoordinator::new(vec![provider], 2, on_event));
    slot.set(Arc::downgrade(&coordinator)).unwrap();

    let first = coordinator.submit("đầu", 5);
    match events.recv_timeout(DEADLINE).unwrap() {
        QueryEvent::Results { id, .. } => assert_eq!(id, first),
        other => panic!("{other:?}"),
    }
    // Completed của truy vấn đầu phải bị bỏ vì callback đã gửi truy vấn mới.
    assert_eq!(until_completed(&events, QueryId(2)).len(), 1);
}

#[test]
fn panicking_callback_does_not_stop_events() {
    let (tx, events) = channel();
    let calls = AtomicUsize::new(0);
    let on_event: QueryEventSink = Arc::new(move |event| {
        let _ = tx.send(event);
        assert!(
            calls.fetch_add(1, Ordering::SeqCst) > 0,
            "callback hỏng lần đầu"
        );
    });
    let coordinator = QueryCoordinator::new(Vec::new(), 2, on_event);
    for _ in 0..2 {
        let id = coordinator.submit("x", 5);
        until_completed(&events, id);
    }
}

#[test]
fn many_pushes_are_coalesced() {
    const ITEMS: u32 = 100_000;
    let flood = provider("t.flood", |_, sink, _| {
        for n in 0..ITEMS {
            assert!(sink.push(item(&format!("{n:06}"), n)));
        }
    });
    let (coordinator, events) = coordinator(vec![flood], 2);
    let started = Instant::now();
    let id = coordinator.submit("x", 50);
    let snapshots = until_completed(&events, id);
    // Mỗi sự kiện cách nhau ít nhất 16 ms, trừ lần phát cuối khi hoàn tất.
    let most = started.elapsed().as_millis() / 16 + 2;
    assert!(
        snapshots.len() as u128 <= most,
        "{} sự kiện, tối đa {most}",
        snapshots.len()
    );
    let last = snapshots.last().unwrap();
    assert_eq!(last.len(), 50);
    assert_eq!((last[0].score, last[49].score), (ITEMS - 1, ITEMS - 50));
}

#[test]
fn cancel_active_drops_results_but_still_completes() {
    let (pushes_tx, pushes) = channel();
    let (slow, gate) = stubborn("t.slow", pushes_tx);
    let (coordinator, events) = coordinator(vec![slow], 2);
    coordinator.cancel_active();

    let id = coordinator.submit("a", 5);
    assert_eq!(gate.entered.recv_timeout(DEADLINE), Ok(id));
    coordinator.cancel_active();
    gate.release.send(()).unwrap();
    assert_eq!(pushes.recv_timeout(DEADLINE), Ok((id, false)));
    assert!(until_completed(&events, id).is_empty());
}

#[test]
fn provider_cancelling_its_own_token_does_not_affect_others() {
    let rogue = provider("t.rogue", |_, _, cancel| cancel.cancel());
    let good = provider("t.good", |_, sink, cancel| {
        assert!(!cancel.is_cancelled());
        assert!(sink.push(item("good", 1)));
    });
    let (coordinator, events) = coordinator(vec![rogue, good], 2);
    let id = coordinator.submit("x", 5);
    let snapshots = until_completed(&events, id);
    assert_eq!(keys(snapshots.last().unwrap()), ["good"]);
}

#[test]
fn dropping_the_coordinator_closes_sinks_and_stops_threads() {
    let (pushes_tx, pushes) = channel();
    let (slow, gate) = stubborn("t.slow", pushes_tx);
    let (coordinator, events) = coordinator(vec![slow], 2);
    let id = coordinator.submit("a", 5);
    assert_eq!(gate.entered.recv_timeout(DEADLINE), Ok(id));
    drop(coordinator);
    gate.release.send(()).unwrap();
    assert_eq!(pushes.recv_timeout(DEADLINE), Ok((id, false)));
    // Kênh chỉ đóng khi mọi luồng nền đã thoát và nhả callback.
    assert_eq!(
        events.recv_timeout(DEADLINE).unwrap_err(),
        RecvTimeoutError::Disconnected
    );
}

/// Chia đôi tới từng phần tử để tạo nhiều điểm chờ `join` nhất có thể.
fn nested_sum(range: std::ops::Range<u32>, on_leaf: &(dyn Fn() + Sync)) -> u32 {
    assert!(rayon::current_thread_index().is_some());
    if range.len() <= 1 {
        on_leaf();
        return range.sum();
    }
    let middle = range.start + range.len() as u32 / 2;
    let (left, right) = rayon::join(
        || nested_sum(range.start..middle, on_leaf),
        || nested_sum(middle..range.end, on_leaf),
    );
    left + right
}

#[test]
fn providers_run_on_the_search_pool_and_may_nest_join() {
    const IDS: [&str; 6] = ["t.a", "t.b", "t.c", "t.d", "t.e", "t.f"];
    // `threads` nằm ngoài 2..=4 bị ép về khoảng này.
    for (threads, expected) in [(0, 2), (2, 2), (3, 3), (64, 4)] {
        let providers = IDS
            .iter()
            .map(|id| {
                provider(id, move |_, sink, _| {
                    assert!(rayon::current_thread_index().is_some());
                    assert_eq!(rayon::current_num_threads(), expected);
                    let sum = nested_sum(0..512, &|| {});
                    sink.push(item(id, sum));
                })
            })
            .collect();
        let (coordinator, events) = coordinator(providers, threads);
        for _ in 0..20 {
            let id = coordinator.submit("x", 10);
            let snapshots = until_completed(&events, id);
            let items = snapshots.last().unwrap();
            assert_eq!(keys(items), IDS);
            assert!(items.iter().all(|i| i.score == 511 * 512 / 2));
        }
    }
}

#[test]
fn public_types_cross_threads() {
    fn send_sync<T: Send + Sync + 'static>() {}
    send_sync::<PreparedQuery>();
    send_sync::<Query>();
    send_sync::<ResultSink>();
    send_sync::<QueryCoordinator>();
    send_sync::<JobManager>();
    send_sync::<JobContext>();
    send_sync::<PluginContext>();
    send_sync::<PluginRegistry>();
}

#[test]
fn zero_limit_still_completes() {
    let provider = provider("t.p", |_, sink, _| {
        assert!(sink.push(item("k", 1)));
    });
    let (coordinator, events) = coordinator(vec![provider], 2);
    let id = coordinator.submit("x", 0);
    assert!(until_completed(&events, id).is_empty());
}
