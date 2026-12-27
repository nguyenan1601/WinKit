//! Bản sao trạng thái tác vụ nền cho giao diện, theo quy tắc `rev` của `JobManager`.

use std::collections::BTreeMap;
use std::time::Duration;

use winkit_core::{
    JobError, JobId, JobManager, JobProgress, JobReport, JobSnapshot, JobStatus, SpawnError,
};

use crate::dispatch::job_failure;

/// Số tác vụ đã kết thúc còn hiện trong danh sách.
const VISIBLE_FINISHED: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobPhase {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl JobPhase {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

/// Một dòng tác vụ sẵn sàng để hiển thị.
#[derive(Debug, Clone, PartialEq)]
pub struct JobLine {
    pub id: JobId,
    pub label: String,
    pub detail: String,
    pub phase: JobPhase,
    /// 0..1, hoặc -1 khi chưa biết tổng.
    pub progress: f32,
}

#[derive(Debug, Default)]
pub struct JobBoard {
    jobs: BTreeMap<u64, JobSnapshot>,
    // rev tăng trên toàn bộ JobManager. Sau khi đồng bộ, kênh có thể
    // còn sự kiện cũ của các tác vụ đã được bỏ khỏi danh sách.
    discarded_rev: u64,
}

impl JobBoard {
    /// Bỏ qua bản cũ hơn bản đang có. Trả `true` nếu có thay đổi.
    pub fn apply(&mut self, snapshot: JobSnapshot) -> bool {
        match self.jobs.get(&snapshot.id.0) {
            Some(current) if snapshot.rev <= current.rev => false,
            None if snapshot.rev <= self.discarded_rev => false,
            _ => {
                self.jobs.insert(snapshot.id.0, snapshot);
                self.trim();
                true
            }
        }
    }

    /// Đồng bộ lại toàn bộ, dùng lúc khởi động và khi kênh thông báo bị tràn.
    pub fn resync(&mut self, mut snapshots: Vec<JobSnapshot>) {
        // Xử lý theo thứ tự cập nhật vì kho trả về theo JobId.
        snapshots.sort_unstable_by_key(|s| s.rev);
        for snapshot in snapshots {
            self.apply(snapshot);
        }
    }

    pub fn line(&self, id: JobId) -> Option<JobLine> {
        self.jobs.get(&id.0).map(line)
    }

    /// Tác vụ đang chạy đứng trước, trong mỗi nhóm cái mới nhất đứng trên.
    pub fn lines(&self) -> Vec<JobLine> {
        let mut lines: Vec<_> = self.jobs.values().rev().map(line).collect();
        lines.sort_by_key(|line| !line.phase.is_active());
        lines
    }

    /// Các tác vụ đã kết thúc, để báo `ack_terminal` sau khi hiển thị.
    pub fn finished(&self) -> Vec<(JobId, u64)> {
        self.jobs
            .values()
            .filter(|job| job.status.is_terminal())
            .map(|job| (job.id, job.rev))
            .collect()
    }

    fn trim(&mut self) {
        let mut finished: Vec<_> = self
            .jobs
            .values()
            .filter(|job| job.status.is_terminal())
            .map(|job| (job.rev, job.id.0))
            .collect();
        finished.sort_unstable();
        for (rev, id) in finished.into_iter().rev().skip(VISIBLE_FINISHED) {
            self.discarded_rev = self.discarded_rev.max(rev);
            self.jobs.remove(&id);
        }
    }
}

fn line(snapshot: &JobSnapshot) -> JobLine {
    let (phase, detail, progress) = match &snapshot.status {
        JobStatus::Queued => (JobPhase::Queued, "Đang chờ".to_owned(), -1.0),
        JobStatus::Running(progress) => {
            let (detail, fraction) = describe_progress(progress);
            (JobPhase::Running, detail, fraction)
        }
        JobStatus::Succeeded(report) => (JobPhase::Done, describe_report(report), 1.0),
        JobStatus::Failed { error, .. } => (JobPhase::Failed, job_failure(error).message, 0.0),
        JobStatus::Cancelled { partial_report } => {
            let summary = partial_report
                .as_ref()
                .map(|report| report.summary.trim())
                .filter(|summary| !summary.is_empty());
            let detail = match summary {
                Some(summary) => format!("Đã hủy, {}", lower_first(summary)),
                None => "Đã hủy".to_owned(),
            };
            (JobPhase::Cancelled, detail, 0.0)
        }
        _ => (JobPhase::Running, String::new(), -1.0),
    };
    JobLine {
        id: snapshot.id,
        label: snapshot.label.to_string(),
        detail,
        phase,
        progress,
    }
}

fn describe_progress(progress: &JobProgress) -> (String, f32) {
    let fraction = match progress.total {
        Some(total) if total > 0 => (progress.done as f64 / total as f64).clamp(0.0, 1.0) as f32,
        _ => -1.0,
    };
    let amount = if fraction >= 0.0 {
        format!("{}%", (fraction * 100.0).floor())
    } else if progress.done > 0 {
        format!("{} mục", group_digits(progress.done))
    } else {
        "Đang chạy".to_owned()
    };
    match progress.detail.as_deref().map(str::trim) {
        Some(detail) if !detail.is_empty() => (format!("{detail}, {amount}"), fraction),
        _ => (amount, fraction),
    }
}

fn describe_report(report: &JobReport) -> String {
    let summary = match report.summary.trim() {
        "" => "Xong",
        summary => summary,
    };
    if report.failed_count > 0 {
        format!("{summary}, {} mục lỗi", group_digits(report.failed_count))
    } else {
        summary.to_owned()
    }
}

/// `1234567` → `1.234.567`.
fn group_digits(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push('.');
        }
        grouped.push(digit);
    }
    grouped
}

fn lower_first(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_lowercase().chain(characters).collect(),
        None => String::new(),
    }
}

const DEMO_STEPS: u64 = 100;

/// Tác vụ mẫu để người dùng thử tiến độ và nút hủy. Không đụng tới dữ liệu nào.
pub fn start_demo(jobs: &JobManager, step: Duration) -> Result<JobId, SpawnError> {
    jobs.spawn_async("Tác vụ mẫu", move |ctx| async move {
        for done in 0..DEMO_STEPS {
            ctx.progress(JobProgress {
                done,
                total: Some(DEMO_STEPS),
                detail: None,
            });
            let pause = tokio::time::sleep(step);
            if ctx
                .cancel_token()
                .run_until_cancelled(pause)
                .await
                .is_none()
            {
                ctx.set_partial_report(JobReport {
                    summary: format!("Dừng ở bước {done}/{DEMO_STEPS}"),
                    succeeded_count: done,
                    ..JobReport::default()
                });
                return Err(JobError::Internal("đã hủy".into()));
            }
        }
        Ok(JobReport {
            summary: format!("Xong {DEMO_STEPS} bước"),
            succeeded_count: DEMO_STEPS,
            ..JobReport::default()
        })
    })
}

#[cfg(test)]
mod tests {
    use winkit_core::{JobManagerConfig, JobStatus};

    use super::*;

    fn snapshot(id: u64, rev: u64, status: JobStatus) -> JobSnapshot {
        JobSnapshot {
            id: JobId(id),
            rev,
            label: "Quét".into(),
            status,
        }
    }

    fn running(done: u64, total: Option<u64>) -> JobStatus {
        JobStatus::Running(JobProgress {
            done,
            total,
            detail: None,
        })
    }

    #[test]
    fn older_revisions_never_overwrite_newer_ones() {
        let mut board = JobBoard::default();
        assert!(board.apply(snapshot(1, 5, JobStatus::Succeeded(JobReport::default()))));
        assert!(!board.apply(snapshot(1, 4, running(1, Some(2)))));
        assert!(!board.apply(snapshot(1, 5, running(1, Some(2)))));
        assert_eq!(board.line(JobId(1)).unwrap().phase, JobPhase::Done);
    }

    #[test]
    fn running_jobs_come_first_then_newest() {
        let mut board = JobBoard::default();
        board.resync(vec![
            snapshot(1, 1, running(0, None)),
            snapshot(
                2,
                2,
                JobStatus::Cancelled {
                    partial_report: None,
                },
            ),
            snapshot(3, 3, JobStatus::Queued),
        ]);
        let ids: Vec<_> = board.lines().iter().map(|line| line.id.0).collect();
        assert_eq!(ids, [3, 1, 2]);
    }

    #[test]
    fn late_completion_survives_and_discarded_jobs_stay_finished() {
        let mut board = JobBoard::default();
        board.apply(snapshot(1, 1, running(0, None)));
        for id in 2..=6 {
            board.apply(snapshot(
                id,
                id + 1,
                JobStatus::Succeeded(JobReport::default()),
            ));
        }
        board.apply(snapshot(1, 8, JobStatus::Succeeded(JobReport::default())));
        assert_eq!(board.line(JobId(1)).unwrap().phase, JobPhase::Done);
        assert!(!board.apply(snapshot(2, 2, running(0, None))));
        assert!(board.line(JobId(2)).is_none());
    }

    #[test]
    fn only_recent_finished_jobs_are_kept() {
        let mut board = JobBoard::default();
        board.apply(snapshot(1, 1, running(0, None)));
        for id in 2..20 {
            board.apply(snapshot(id, id, JobStatus::Succeeded(JobReport::default())));
        }
        assert_eq!(board.finished().len(), VISIBLE_FINISHED);
        assert!(board.line(JobId(1)).is_some(), "tác vụ đang chạy luôn còn");
        assert!(board.line(JobId(19)).is_some());
        assert!(board.line(JobId(2)).is_none());
    }

    #[test]
    fn progress_is_described_with_and_without_a_total() {
        assert_eq!(
            describe_progress(&JobProgress {
                done: 459,
                total: Some(1000),
                detail: Some("Ảnh".into())
            }),
            ("Ảnh, 45%".to_owned(), 0.459)
        );
        let (text, fraction) = describe_progress(&JobProgress {
            done: 1_234_567,
            total: None,
            detail: None,
        });
        assert_eq!(text, "1.234.567 mục");
        assert!(fraction < 0.0);
        // Tổng bằng 0 không được chia cho 0.
        assert!(
            describe_progress(&JobProgress {
                done: 0,
                total: Some(0),
                detail: None
            })
            .1 < 0.0
        );
    }

    #[test]
    fn partial_success_mentions_the_failures() {
        let report = JobReport {
            summary: "Đã chuyển 7 tệp".into(),
            failed_count: 1200,
            ..JobReport::default()
        };
        assert_eq!(describe_report(&report), "Đã chuyển 7 tệp, 1.200 mục lỗi");
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .unwrap()
    }

    async fn terminal(jobs: &JobManager, id: JobId) -> JobSnapshot {
        let mut updates = jobs.subscribe();
        loop {
            if let Some(snapshot) = jobs.snapshot(id).filter(|s| s.status.is_terminal()) {
                return snapshot;
            }
            let _ = updates.recv().await;
        }
    }

    #[test]
    fn demo_job_finishes() {
        let runtime = runtime();
        let jobs = JobManager::new(runtime.handle().clone(), JobManagerConfig::default());
        let id = start_demo(&jobs, Duration::ZERO).unwrap();
        let snapshot = runtime.block_on(terminal(&jobs, id));
        assert_eq!(line(&snapshot).detail, "Xong 100 bước");
    }

    #[test]
    fn demo_job_can_be_cancelled() {
        let runtime = runtime();
        let jobs = JobManager::new(runtime.handle().clone(), JobManagerConfig::default());
        let id = start_demo(&jobs, Duration::from_secs(3600)).unwrap();
        runtime.block_on(async {
            let mut updates = jobs.subscribe();
            while !matches!(jobs.snapshot(id).unwrap().status, JobStatus::Running(_)) {
                let _ = updates.recv().await;
            }
            assert!(jobs.cancel(id));
            let snapshot = terminal(&jobs, id).await;
            let line = line(&snapshot);
            assert_eq!(line.phase, JobPhase::Cancelled);
            assert_eq!(line.detail, "Đã hủy, dừng ở bước 0/100");
        });
    }
}
