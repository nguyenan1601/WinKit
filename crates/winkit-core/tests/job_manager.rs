//! Tác vụ nền. Test về thời gian dùng đồng hồ giả của tokio.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Barrier, Mutex};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::sync::oneshot;
use tokio::time::Instant;
use winkit_core::*;

fn manager(config: JobManagerConfig) -> JobManager {
    JobManager::new(Handle::current(), config)
}

fn one_worker() -> JobManagerConfig {
    JobManagerConfig {
        max_bg_workers: 1,
        cpu_threads: 2,
        ..JobManagerConfig::default()
    }
}

fn progress(done: u64) -> JobProgress {
    JobProgress {
        done,
        total: None,
        detail: None,
    }
}

fn report(succeeded_count: u64) -> JobReport {
    JobReport {
        succeeded_count,
        ..JobReport::default()
    }
}

async fn wait_terminal(jobs: &JobManager, id: JobId) -> JobSnapshot {
    let mut updates = jobs.subscribe();
    loop {
        let snapshot = jobs.snapshot(id).expect("tác vụ phải còn trong kho");
        if snapshot.status.is_terminal() {
            return snapshot;
        }
        assert_ne!(updates.recv().await, Err(RecvError::Closed));
    }
}

async fn wait_running(jobs: &JobManager, id: JobId) {
    let mut updates = jobs.subscribe();
    while jobs.snapshot(id).unwrap().status == JobStatus::Queued {
        assert_ne!(updates.recv().await, Err(RecvError::Closed));
    }
}

/// Mọi sự kiện của `id` tới khi kết thúc, kèm thời điểm nhận theo đồng hồ giả.
async fn events_until_terminal(
    updates: &mut Receiver<JobSnapshot>,
    id: JobId,
) -> Vec<(Duration, JobStatus)> {
    let started = Instant::now();
    let mut events = Vec::new();
    loop {
        let snapshot = updates.recv().await.unwrap();
        if snapshot.id == id {
            let terminal = snapshot.status.is_terminal();
            events.push((started.elapsed(), snapshot.status));
            if terminal {
                return events;
            }
        }
    }
}

fn panicked(message: &str) -> JobStatus {
    JobStatus::Failed {
        error: JobError::Panicked(message.into()),
        partial_report: None,
    }
}

#[tokio::test]
async fn spawns_from_a_thread_outside_tokio() {
    let jobs = Arc::new(manager(JobManagerConfig::default()));
    let from_outside = Arc::clone(&jobs);
    let (blocking, future) = std::thread::spawn(move || {
        assert!(Handle::try_current().is_err());
        let blocking = from_outside
            .spawn_blocking("quét", |ctx| {
                let sum = ctx.cpu_pool().install(|| {
                    let (a, b) = rayon::join(|| 20, || 22);
                    a + b
                });
                // Gọi từ luồng rayon, cũng nằm ngoài runtime.
                ctx.cpu_pool().install(|| ctx.progress(progress(sum)));
                Ok(report(sum))
            })
            .unwrap();
        let future = from_outside
            .spawn_async("tải", |_| async {
                tokio::time::sleep(Duration::from_millis(1)).await;
                Ok(report(7))
            })
            .unwrap();
        (blocking, future)
    })
    .join()
    .unwrap();

    let snapshot = wait_terminal(&jobs, blocking).await;
    assert_eq!(snapshot.status, JobStatus::Succeeded(report(42)));
    assert_eq!(&*snapshot.label, "quét");
    let snapshot = wait_terminal(&jobs, future).await;
    assert_eq!(snapshot.status, JobStatus::Succeeded(report(7)));
}

#[tokio::test]
async fn every_kind_of_panic_becomes_failed() {
    // Một suất chạy duy nhất: nếu panic làm rò suất thì tác vụ sau sẽ treo.
    let jobs = manager(one_worker());

    let id = jobs
        .spawn_blocking("a", |_| panic!("trong closure"))
        .unwrap();
    assert_eq!(
        wait_terminal(&jobs, id).await.status,
        panicked("trong closure")
    );

    let id = jobs
        .spawn_blocking("b", |ctx| {
            ctx.cpu_pool()
                .install(|| -> Result<JobReport, JobError> { panic!("trong {}", "install") })
        })
        .unwrap();
    assert_eq!(
        wait_terminal(&jobs, id).await.status,
        panicked("trong install")
    );

    let id = jobs
        .spawn_blocking("c", |ctx| {
            ctx.cpu_pool().install(|| {
                rayon::join(|| (), || panic!("ở nhánh con"));
            });
            Ok(JobReport::default())
        })
        .unwrap();
    assert_eq!(
        wait_terminal(&jobs, id).await.status,
        panicked("ở nhánh con")
    );

    let id = jobs
        .spawn_async("d", |_| async {
            tokio::task::yield_now().await;
            panic!("trong future")
        })
        .unwrap();
    assert_eq!(
        wait_terminal(&jobs, id).await.status,
        panicked("trong future")
    );

    fn broken_constructor(_: JobContext) -> std::future::Ready<Result<JobReport, JobError>> {
        panic!("khi dựng future")
    }
    let id = jobs.spawn_async("e", broken_constructor).unwrap();
    assert_eq!(
        wait_terminal(&jobs, id).await.status,
        panicked("khi dựng future")
    );

    let id = jobs.spawn_blocking("f", |ctx| Ok(report(ctx.cpu_pool().install(|| 5))));
    let status = wait_terminal(&jobs, id.unwrap()).await.status;
    assert_eq!(status, JobStatus::Succeeded(report(5)));
}

#[tokio::test]
async fn panic_while_dropping_the_future_is_still_terminal() {
    struct Bomb;
    impl Drop for Bomb {
        fn drop(&mut self) {
            panic!("nổ khi drop");
        }
    }
    let jobs = manager(JobManagerConfig::default());
    let id = jobs
        .spawn_async("bom", |_| {
            let mut bomb = Some(Bomb);
            // Future này vẫn giữ `bomb` sau khi đã trả kết quả.
            std::future::poll_fn(move |_| {
                assert!(bomb.as_mut().is_some());
                std::task::Poll::Ready(Ok(JobReport::default()))
            })
        })
        .unwrap();
    let status = wait_terminal(&jobs, id).await.status;
    assert!(
        matches!(
            &status,
            JobStatus::Failed {
                error: JobError::Panicked(_),
                ..
            }
        ),
        "{status:?}"
    );
}

#[tokio::test]
async fn cancelling_a_queued_job_is_immediate() {
    let jobs = manager(one_worker());
    let (release, gate) = mpsc::channel::<()>();
    let holder = jobs
        .spawn_blocking("giữ suất", move |_| {
            let _ = gate.recv();
            Ok(JobReport::default())
        })
        .unwrap();
    wait_running(&jobs, holder).await;

    let ran = Arc::new(AtomicBool::new(false));
    let ran_in_job = Arc::clone(&ran);
    let queued = jobs
        .spawn_blocking("chờ", move |_| {
            ran_in_job.store(true, Ordering::SeqCst);
            Ok(JobReport::default())
        })
        .unwrap();
    assert_eq!(jobs.snapshot(queued).unwrap().status, JobStatus::Queued);

    let mut updates = jobs.subscribe();
    assert!(jobs.cancel(queued));
    let cancelled = JobStatus::Cancelled {
        partial_report: None,
    };
    assert_eq!(jobs.snapshot(queued).unwrap().status, cancelled);
    assert_eq!(updates.try_recv().unwrap().status, cancelled);
    assert!(!jobs.cancel(queued), "đã kết thúc thì không hủy được nữa");
    assert!(!jobs.cancel(JobId(999)));

    release.send(()).unwrap();
    wait_terminal(&jobs, holder).await;
    let after = jobs.spawn_blocking("sau", |_| Ok(report(1))).unwrap();
    wait_terminal(&jobs, after).await;
    assert!(!ran.load(Ordering::SeqCst));
    assert_eq!(jobs.snapshot(queued).unwrap().status, cancelled);
}

#[tokio::test]
async fn result_after_cancellation_follows_the_contract() {
    async fn run(
        cancel: bool,
        partial: Option<JobReport>,
        result: Result<JobReport, JobError>,
    ) -> JobStatus {
        let jobs = manager(JobManagerConfig::default());
        let (go, gate) = oneshot::channel::<()>();
        let id = jobs
            .spawn_async("x", move |ctx| async move {
                if let Some(partial) = partial {
                    ctx.set_partial_report(partial);
                }
                let _ = gate.await;
                assert_eq!(ctx.is_cancelled(), cancel);
                result
            })
            .unwrap();
        wait_running(&jobs, id).await;
        if cancel {
            assert!(jobs.cancel(id));
            assert!(!jobs.snapshot(id).unwrap().status.is_terminal());
        }
        go.send(()).unwrap();
        wait_terminal(&jobs, id).await.status
    }
    let error = || JobError::Internal("đĩa lỗi".into());
    let cancelled = |partial_report| JobStatus::Cancelled { partial_report };

    assert_eq!(
        run(true, None, Ok(report(2))).await,
        cancelled(Some(report(2)))
    );
    assert_eq!(
        run(true, Some(report(1)), Ok(report(2))).await,
        cancelled(Some(report(2))),
        "giá trị trả về được ưu tiên"
    );
    assert_eq!(
        run(true, Some(report(1)), Err(error())).await,
        cancelled(Some(report(1)))
    );
    assert_eq!(run(true, None, Err(error())).await, cancelled(None));

    assert_eq!(
        run(false, Some(report(1)), Err(error())).await,
        JobStatus::Failed {
            error: error(),
            partial_report: Some(report(1))
        }
    );
    assert_eq!(
        run(false, Some(report(1)), Ok(report(2))).await,
        JobStatus::Succeeded(report(2))
    );
}

#[tokio::test]
async fn panic_after_cancellation_is_not_hidden() {
    let jobs = manager(JobManagerConfig::default());
    let id = jobs
        .spawn_async("x", |ctx| async move {
            ctx.set_partial_report(report(4));
            ctx.cancel_token().cancelled().await;
            panic!("lỗi khi dọn dẹp")
        })
        .unwrap();
    wait_running(&jobs, id).await;
    assert!(jobs.cancel(id));
    assert_eq!(
        wait_terminal(&jobs, id).await.status,
        JobStatus::Failed {
            error: JobError::Panicked("lỗi khi dọn dẹp".into()),
            partial_report: Some(report(4))
        }
    );
}

/// Điểm hẹn quay vòng: hai luồng rời đi gần như cùng lúc, còn `Barrier` đánh thức lệch hàng chục
/// micro giây khiến một bên luôn thắng.
fn meet(arrived: &AtomicUsize) {
    arrived.fetch_add(1, Ordering::SeqCst);
    while arrived.load(Ordering::SeqCst) < 2 {
        std::hint::spin_loop();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_racing_completion_has_one_winner() {
    let jobs = Arc::new(manager(JobManagerConfig::default()));
    let mut wins = [0; 2];
    for round in 0..300 {
        let mut updates = jobs.subscribe();
        let barrier = Arc::new(AtomicUsize::new(0));
        let barrier_in_job = Arc::clone(&barrier);
        let leaked = Arc::new(Mutex::new(None));
        let leaked_in_job = Arc::clone(&leaked);
        let id = jobs
            .spawn_blocking("đua", move |ctx| {
                *leaked_in_job.lock().unwrap() = Some(ctx.clone());
                meet(&barrier_in_job);
                Ok(report(1))
            })
            .unwrap();
        let canceller = Arc::clone(&jobs);
        let accepted = tokio::task::spawn_blocking(move || {
            meet(&barrier);
            for _ in 0..(round % 50) * 4 {
                std::hint::spin_loop();
            }
            canceller.cancel(id)
        })
        .await
        .unwrap();

        let terminal = wait_terminal(&jobs, id).await;
        // `cancel` trả `true` khi và chỉ khi kết quả cuối là Cancelled.
        let expected = if accepted {
            JobStatus::Cancelled {
                partial_report: Some(report(1)),
            }
        } else {
            JobStatus::Succeeded(report(1))
        };
        assert_eq!(terminal.status, expected);
        wins[usize::from(accepted)] += 1;

        // Mọi tác động muộn đều bị bỏ qua.
        let ctx = leaked.lock().unwrap().take().unwrap();
        ctx.progress(progress(99));
        ctx.set_partial_report(report(99));
        assert!(!jobs.cancel(id));
        assert_eq!(jobs.snapshot(id).unwrap(), terminal);

        let mut terminal_events = 0;
        while let Ok(update) = updates.try_recv() {
            terminal_events += usize::from(update.status.is_terminal());
        }
        assert_eq!(terminal_events, 1);
    }
    println!("hoàn tất thắng {}, hủy thắng {}", wins[0], wins[1]);
}

#[tokio::test(start_paused = true)]
async fn progress_is_throttled_with_trailing_update() {
    let jobs = manager(JobManagerConfig::default());
    let mut updates = jobs.subscribe();
    let id = jobs
        .spawn_async("nhiều tiến độ", |ctx| async move {
            for done in 1..=5000 {
                ctx.progress(progress(done));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            ctx.progress(progress(6000));
            ctx.progress(progress(6001));
            Ok(report(1))
        })
        .unwrap();
    let events = events_until_terminal(&mut updates, id).await;
    let ms = Duration::from_millis;
    assert_eq!(
        events,
        [
            (ms(0), JobStatus::Queued),
            (ms(0), JobStatus::Running(progress(0))),
            (ms(0), JobStatus::Running(progress(1))),
            // Giá trị mới nhất được phát khi hết khoảng giãn, dù tác vụ không báo thêm.
            (ms(100), JobStatus::Running(progress(5000))),
            (ms(250), JobStatus::Running(progress(6000))),
            // Trạng thái cuối không chờ khoảng giãn đang mở.
            (ms(250), JobStatus::Succeeded(report(1))),
        ]
    );

    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        updates.try_recv(),
        Err(TryRecvError::Empty),
        "không có tiến độ sau khi kết thúc"
    );
}

#[tokio::test(start_paused = true)]
async fn steady_progress_respects_the_interval() {
    let jobs = manager(JobManagerConfig::default());
    let mut updates = jobs.subscribe();
    let id = jobs
        .spawn_async("đều đặn", |ctx| async move {
            for done in 1..=100 {
                ctx.progress(progress(done));
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok(JobReport::default())
        })
        .unwrap();
    let times: Vec<_> = events_until_terminal(&mut updates, id)
        .await
        .into_iter()
        .filter(|(_, status)| matches!(status, JobStatus::Running(p) if p.done > 0))
        .map(|(at, _)| at)
        .collect();
    assert!((10..=11).contains(&times.len()), "{times:?}");
    for pair in times.windows(2) {
        assert!(pair[1] - pair[0] >= Duration::from_millis(100), "{times:?}");
    }
}

#[tokio::test]
async fn throttled_progress_is_still_readable_from_the_store() {
    let jobs = manager(JobManagerConfig {
        progress_throttle: Duration::from_secs(3600),
        ..JobManagerConfig::default()
    });
    let (done_tx, done) = oneshot::channel();
    let id = jobs
        .spawn_async("x", |ctx| async move {
            for done in 1..=5000 {
                ctx.progress(progress(done));
            }
            let _ = done_tx.send(());
            ctx.cancel_token().cancelled().await;
            Ok(JobReport::default())
        })
        .unwrap();
    done.await.unwrap();
    let status = jobs.snapshot(id).unwrap().status;
    assert_eq!(status, JobStatus::Running(progress(5000)));
}

#[tokio::test]
async fn lagged_consumer_resynchronizes_from_snapshots() {
    let jobs = manager(JobManagerConfig {
        progress_throttle: Duration::ZERO,
        ..JobManagerConfig::default()
    });
    let mut slow = jobs.subscribe();
    let ids: Vec<_> = (0..3)
        .map(|n| {
            jobs.spawn_async(format!("việc {n}"), move |ctx| async move {
                for done in 0..1000 {
                    ctx.progress(progress(done));
                }
                Ok(report(n))
            })
            .unwrap()
        })
        .collect();
    for id in &ids {
        wait_terminal(&jobs, *id).await;
    }

    assert!(matches!(slow.recv().await, Err(RecvError::Lagged(_))));
    let mut view: HashMap<JobId, JobSnapshot> =
        jobs.snapshots().into_iter().map(|s| (s.id, s)).collect();
    // Sự kiện còn trong kênh đều cũ hơn ảnh chụp nên bị luật `rev` loại hết.
    while let Ok(update) = slow.try_recv() {
        let seen = &view[&update.id];
        assert!(update.rev <= seen.rev);
        if update.rev == seen.rev {
            assert_eq!(&update, seen, "cùng rev thì cùng nội dung");
        }
    }
    for (n, id) in ids.iter().enumerate() {
        let status = view.remove(id).unwrap().status;
        assert_eq!(status, JobStatus::Succeeded(report(n as u64)));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn events_arrive_in_revision_order() {
    let jobs = manager(JobManagerConfig {
        progress_throttle: Duration::ZERO,
        ..JobManagerConfig::default()
    });
    let mut updates = jobs.subscribe();
    for n in 0..8 {
        jobs.spawn_async(format!("{n}"), |ctx| async move {
            for done in 0..20 {
                ctx.progress(progress(done));
                tokio::task::yield_now().await;
            }
            Ok(JobReport::default())
        })
        .unwrap();
    }
    let (mut last_rev, mut finished) = (0, 0);
    while finished < 8 {
        let update = updates.recv().await.unwrap();
        assert!(update.rev > last_rev);
        last_rev = update.rev;
        finished += usize::from(update.status.is_terminal());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocking_jobs_respect_the_worker_limit() {
    let jobs = manager(JobManagerConfig {
        max_bg_workers: 2,
        ..JobManagerConfig::default()
    });
    let running = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    // Mỗi cặp phải gặp nhau: chứng minh thật sự có hai tác vụ chạy cùng lúc.
    let pair = Arc::new(Barrier::new(2));
    let ids: Vec<_> = (0..10)
        .map(|_| {
            let (running, peak, pair) = (running.clone(), peak.clone(), pair.clone());
            jobs.spawn_blocking("x", move |_| {
                peak.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                pair.wait();
                running.fetch_sub(1, Ordering::SeqCst);
                Ok(JobReport::default())
            })
            .unwrap()
        })
        .collect();
    for id in ids {
        wait_terminal(&jobs, id).await;
    }
    assert_eq!(peak.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn async_jobs_do_not_consume_worker_slots() {
    let jobs = manager(one_worker());
    let servers: Vec<_> = (0..5)
        .map(|_| {
            jobs.spawn_async("máy chủ", |ctx| async move {
                ctx.cancel_token().cancelled().await;
                Ok(JobReport::default())
            })
            .unwrap()
        })
        .collect();
    for id in &servers {
        wait_running(&jobs, *id).await;
    }
    let (release, gate) = mpsc::channel::<()>();
    let scan = jobs
        .spawn_blocking("quét đĩa", move |_| {
            let _ = gate.recv();
            Ok(report(1))
        })
        .unwrap();
    wait_running(&jobs, scan).await;
    // Suất duy nhất đang bận mà tác vụ async vẫn chạy xong.
    let quick = jobs
        .spawn_async("nhanh", |_| async { Ok(report(2)) })
        .unwrap();
    let status = wait_terminal(&jobs, quick).await.status;
    assert_eq!(status, JobStatus::Succeeded(report(2)));
    release.send(()).unwrap();
    let status = wait_terminal(&jobs, scan).await.status;
    assert_eq!(status, JobStatus::Succeeded(report(1)));
}

#[tokio::test]
async fn admission_control_counts_only_unfinished_jobs() {
    let jobs = manager(JobManagerConfig {
        max_active_jobs: 2,
        ..one_worker()
    });
    let wait = |ctx: JobContext| async move {
        ctx.cancel_token().cancelled().await;
        Ok(JobReport::default())
    };
    let first = jobs.spawn_async("1", wait).unwrap();
    jobs.spawn_async("2", wait).unwrap();
    assert_eq!(jobs.spawn_async("3", wait), Err(SpawnError::QueueFull));
    assert_eq!(
        jobs.spawn_blocking("3", |_| Ok(JobReport::default())),
        Err(SpawnError::QueueFull)
    );
    assert_eq!(
        jobs.snapshots().len(),
        2,
        "tác vụ bị từ chối không để lại dấu vết"
    );
    jobs.cancel(first);
    wait_terminal(&jobs, first).await;
    assert!(jobs.spawn_async("3", wait).is_ok());
}

#[tokio::test]
async fn finished_jobs_are_bounded_and_acknowledged_ones_go_first() {
    let jobs = manager(JobManagerConfig::default());
    let running = jobs
        .spawn_async("chạy mãi", |ctx| async move {
            ctx.cancel_token().cancelled().await;
            Ok(JobReport::default())
        })
        .unwrap();
    assert!(!jobs.ack_terminal(running, jobs.snapshot(running).unwrap().rev));

    let mut finished = Vec::new();
    for n in 0..64 {
        let id = jobs
            .spawn_async(format!("{n}"), |_| async { Ok(report(0)) })
            .unwrap();
        finished.push(wait_terminal(&jobs, id).await);
    }
    let seen = &finished[10];
    assert!(!jobs.ack_terminal(seen.id, seen.rev - 1), "rev cũ");
    assert!(jobs.ack_terminal(seen.id, seen.rev));
    assert!(jobs.ack_terminal(seen.id, seen.rev), "ack lại vô hại");
    assert_eq!(jobs.snapshots().len(), 65, "ack chưa xóa ngay");

    for _ in 0..2 {
        let id = jobs
            .spawn_async("mới", |_| async { Ok(report(0)) })
            .unwrap();
        wait_terminal(&jobs, id).await;
    }
    // Lần dọn đầu lấy mục đã ack, lần sau lấy mục cũ nhất.
    assert_eq!(jobs.snapshot(seen.id), None);
    assert_eq!(jobs.snapshot(finished[0].id), None);
    assert!(jobs.snapshot(finished[1].id).is_some());
    assert!(
        jobs.snapshot(running).is_some(),
        "tác vụ đang chạy không bị dọn"
    );
    assert!(!jobs.ack_terminal(seen.id, seen.rev));

    let ids: Vec<_> = jobs.snapshots().iter().map(|s| s.id).collect();
    assert_eq!(ids.len(), 65);
    assert!(ids.is_sorted(), "{ids:?}");
}

#[tokio::test]
async fn failed_items_are_capped_but_counted() {
    let jobs = manager(JobManagerConfig::default());
    let id = jobs
        .spawn_blocking("xóa tệp", |_| {
            let mut report = JobReport::default();
            for n in 0..1234 {
                report.push_failure(JobFailedItem {
                    target: format!("C:\\{n}"),
                    code: "ACCESS_DENIED".into(),
                    detail: "Không có quyền".into(),
                });
            }
            Ok(report)
        })
        .unwrap();
    let JobStatus::Succeeded(report) = wait_terminal(&jobs, id).await.status else {
        panic!("lỗi từng mục không làm tác vụ thất bại");
    };
    assert_eq!(report.failed_count, 1234);
    assert_eq!(report.failed_items.len(), 100);
    assert_eq!(report.failed_items[99].target, "C:\\1233");
}

#[tokio::test(start_paused = true)]
async fn shutdown_cancels_everything_and_refuses_new_jobs() {
    let jobs = manager(one_worker());
    let cooperative = jobs
        .spawn_async("hợp tác", |ctx| async move {
            ctx.cancel_token().cancelled().await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            Ok(report(1))
        })
        .unwrap();
    wait_running(&jobs, cooperative).await;
    let queued = jobs
        .spawn_async("chưa chạy", |_| async { Ok(report(1)) })
        .unwrap();

    assert!(jobs.shutdown(Duration::from_secs(1)).await);
    assert_eq!(
        jobs.snapshot(cooperative).unwrap().status,
        JobStatus::Cancelled {
            partial_report: Some(report(1))
        }
    );
    assert_eq!(
        jobs.snapshot(queued).unwrap().status,
        JobStatus::Cancelled {
            partial_report: None
        }
    );
    assert_eq!(
        jobs.spawn_async("muộn", |_| async { Ok(report(0)) }),
        Err(SpawnError::ShuttingDown)
    );
    assert_eq!(
        jobs.spawn_blocking("muộn", |_| Ok(report(0))),
        Err(SpawnError::ShuttingDown)
    );
    assert!(jobs.shutdown(Duration::ZERO).await, "gọi lại vẫn an toàn");
}

#[tokio::test(start_paused = true)]
async fn shutdown_gives_up_after_grace() {
    let jobs = manager(JobManagerConfig::default());
    let stubborn = jobs
        .spawn_async("phớt lờ", |_| std::future::pending())
        .unwrap();
    wait_running(&jobs, stubborn).await;
    let started = Instant::now();
    assert!(!jobs.shutdown(Duration::from_secs(3)).await);
    assert_eq!(started.elapsed().as_secs(), 3);
}

#[test]
fn stopping_the_runtime_never_leaves_jobs_unfinished() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .unwrap();
    let jobs = JobManager::new(runtime.handle().clone(), JobManagerConfig::default());
    let running = jobs
        .spawn_async("đang chạy", |_| std::future::pending())
        .unwrap();
    runtime.block_on(wait_running(&jobs, running));
    drop(runtime);

    let late = [
        jobs.spawn_async("muộn", |_| async { Ok(report(0)) })
            .unwrap(),
        jobs.spawn_blocking("muộn", |_| Ok(report(0))).unwrap(),
    ];
    for id in [running, late[0], late[1]] {
        let status = jobs.snapshot(id).unwrap().status;
        assert!(
            matches!(
                &status,
                JobStatus::Failed {
                    error: JobError::Internal(_),
                    ..
                }
            ),
            "{status:?}"
        );
    }
}
