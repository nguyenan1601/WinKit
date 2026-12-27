//! Kiểu dữ liệu khi bật feature `serde`.
#![cfg(feature = "serde")]

use std::path::PathBuf;

use serde_json::{from_value, json, to_value};
use winkit_core::*;

#[test]
fn payloads_round_trip() {
    let payloads = [
        ActionPayload::Empty,
        ActionPayload::Files([PathBuf::from("C:\\Tài liệu\\hợp đồng.docx")].into()),
        ActionPayload::Text("xin chào".into()),
        ActionPayload::Process {
            pid: 42,
            started_at: u64::MAX,
        },
    ];
    for payload in payloads {
        let json = to_value(&payload).unwrap();
        let back: ActionPayload = from_value(json).unwrap();
        assert_eq!(format!("{back:?}"), format!("{payload:?}"));
    }
}

#[test]
fn image_deserialization_keeps_the_size_check() {
    let image = ImageData::new(1, 1, [1, 2, 3, 4].into()).unwrap();
    let mut json = to_value(&image).unwrap();
    assert_eq!(from_value::<ImageData>(json.clone()).unwrap(), image);
    json["width"] = json!(2);
    let error = from_value::<ImageData>(json).unwrap_err();
    assert!(error.to_string().contains("2×1"), "{error}");
}

#[test]
fn job_snapshot_round_trips() {
    let mut report = JobReport::default();
    report.push_failure(JobFailedItem {
        target: "a".into(),
        code: "E".into(),
        detail: "lỗi".into(),
    });
    let snapshot = JobSnapshot {
        id: JobId(3),
        rev: 9,
        label: "quét".into(),
        status: JobStatus::Failed {
            error: JobError::Panicked("x".into()),
            partial_report: Some(report),
        },
    };
    let json = to_value(&snapshot).unwrap();
    assert_eq!(from_value::<JobSnapshot>(json).unwrap(), snapshot);
}
