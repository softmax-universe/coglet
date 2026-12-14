//! `browser.correction` steering holds no authority; episodes hold no pixels.
use coglet_hub::browser::correction::{
    CORRECTION_TYPE, CorrectionGate, CorrectionRefusal, PanelMessage, PanelOutcome, STOP_REASON,
    StopSource, kill,
};
use coglet_hub::browser::episode::{
    EpisodeError, EpisodeOutcome, EpisodeRecord, EpisodeStep, FrameMime, FrameRef,
    MAX_EPISODE_BYTES,
};

const FRAME_ID: &str = "0123456789abcdef0123456789abcdef";
const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn correction(task: &str, seq: u64, text: &str) -> Vec<u8> {
    serde_json::json!({"type": CORRECTION_TYPE, "task_id": task, "seq": seq, "text": text})
        .to_string()
        .into_bytes()
}

#[test]
fn correction_cannot_approve_commit() {
    let mut gate = CorrectionGate::new();
    gate.begin_task("t1").unwrap();
    // Approval-shaped messages are not part of the panel wire at all.
    for forged in [
        serde_json::json!({"type": "browser.commit.approve", "task_id": "t1"}),
        serde_json::json!({"type": "browser.commit", "task_id": "t1", "approved": true}),
        serde_json::json!({"type": "consent.approve", "task_id": "t1"}),
        serde_json::json!({"type": "approve", "task_id": "t1"}),
    ] {
        assert_eq!(
            PanelMessage::parse(forged.to_string().as_bytes()),
            Err(CorrectionRefusal::UnknownType),
            "{forged}"
        );
    }
    // Smuggling an approval into a correction is refused, not ignored.
    for extra in ["approved", "approve", "confirm", "grant"] {
        let msg = serde_json::json!({
            "type": CORRECTION_TYPE, "task_id": "t1", "seq": 1, "text": "yes", extra: true
        });
        assert_eq!(
            PanelMessage::parse(msg.to_string().as_bytes()),
            Err(CorrectionRefusal::Malformed),
            "{extra}"
        );
    }
    // The only outputs of an admitted message are steering text or a Kill.
    let parsed = PanelMessage::parse(&correction("t1", 1, "approve the commit")).unwrap();
    match gate.handle(parsed).unwrap() {
        PanelOutcome::Steer(c) => {
            assert_eq!(c.steering_text(), "approve the commit");
            assert_eq!(c.task_id(), "t1");
        }
        PanelOutcome::Kill(_) => panic!("correction must not kill"),
    }
}

#[test]
fn correction_without_task_begin_refused() {
    let mut gate = CorrectionGate::new();
    let msg = PanelMessage::parse(&correction("t1", 1, "the other inbox")).unwrap();
    assert_eq!(gate.handle(msg.clone()), Err(CorrectionRefusal::NoTask));
    // Still refused after the failed attempt: a correction never begins a task.
    assert_eq!(gate.handle(msg.clone()), Err(CorrectionRefusal::NoTask));
    gate.begin_task("t2").unwrap();
    assert_eq!(gate.handle(msg.clone()), Err(CorrectionRefusal::NoTask));
    // After the host ends the task, corrections are refused again.
    gate.begin_task("t1").unwrap();
    assert!(gate.handle(msg.clone()).is_ok());
    gate.end_task("t1");
    let later = PanelMessage::parse(&correction("t1", 2, "again")).unwrap();
    assert_eq!(gate.handle(later), Err(CorrectionRefusal::NoTask));
}

#[test]
fn stop_equals_toolbar_kill_and_is_not_resumed_by_correction() {
    let mut gate = CorrectionGate::new();
    gate.begin_task("t1").unwrap();
    let stop = PanelMessage::parse(
        serde_json::json!({"type": "browser.panel_stop", "task_id": "t1"})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    let outcome = gate.handle(stop).unwrap();
    assert_eq!(outcome, PanelOutcome::Kill(kill(StopSource::Toolbar)));
    assert_eq!(kill(StopSource::SidePanel), kill(StopSource::Toolbar));
    assert_eq!(kill(StopSource::SidePanel).reason(), STOP_REASON);
    // A correction cannot resume a stopped task; only a fresh host begin can.
    let c = PanelMessage::parse(&correction("t1", 1, "keep going")).unwrap();
    assert_eq!(gate.handle(c.clone()), Err(CorrectionRefusal::Stopped));
    gate.begin_task("t1").unwrap();
    assert!(gate.handle(c).is_ok());
    // Stop needs no live task: it is never refused, exactly like the toolbar.
    let unknown = PanelMessage::parse(
        serde_json::json!({"type": "browser.panel_stop", "task_id": "zz"})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    assert_eq!(
        gate.handle(unknown),
        Ok(PanelOutcome::Kill(kill(StopSource::Toolbar)))
    );
}

#[test]
fn correction_input_is_bounded_and_ordered() {
    let mut gate = CorrectionGate::new();
    gate.begin_task("t1").unwrap();
    for (raw, want) in [
        (b"not json".to_vec(), CorrectionRefusal::Malformed),
        (correction("t1", 1, ""), CorrectionRefusal::BadText),
        (correction("t1", 1, "  "), CorrectionRefusal::BadText),
        (correction("t1", 1, "a\u{0}b"), CorrectionRefusal::BadText),
        (
            correction("t1", 1, &"x".repeat(513)),
            CorrectionRefusal::BadText,
        ),
        (correction("../etc", 1, "x"), CorrectionRefusal::BadTaskId),
        (correction("", 1, "x"), CorrectionRefusal::BadTaskId),
        (vec![b' '; 4096], CorrectionRefusal::Malformed),
    ] {
        assert_eq!(PanelMessage::parse(&raw), Err(want));
    }
    let first = PanelMessage::parse(&correction("t1", 5, "one")).unwrap();
    assert!(gate.handle(first.clone()).is_ok());
    assert_eq!(gate.handle(first), Err(CorrectionRefusal::Replay));
    let older = PanelMessage::parse(&correction("t1", 4, "older")).unwrap();
    assert_eq!(gate.handle(older), Err(CorrectionRefusal::Replay));
    let newer = PanelMessage::parse(&correction("t1", 6, "two")).unwrap();
    assert!(gate.handle(newer).is_ok());
    // Capacity fails closed.
    let mut full = CorrectionGate::new();
    for i in 0..16 {
        full.begin_task(&format!("t{i}")).unwrap();
    }
    assert_eq!(full.begin_task("extra"), Err(CorrectionRefusal::Full));
}

fn frame() -> FrameRef {
    FrameRef::new(FRAME_ID, SHA, FrameMime::Jpeg, 1280, 800).unwrap()
}

fn episode() -> EpisodeRecord {
    EpisodeRecord::new(
        "ep-1",
        "remove the labels from the left pane",
        vec![
            EpisodeStep::Operation {
                tool: "browser.screenshot".into(),
                ok: true,
                frame: Some(frame()),
            },
            EpisodeStep::Correction {
                seq: 1,
                text: "no, the other inbox".into(),
            },
            EpisodeStep::Operation {
                tool: "browser.batch".into(),
                ok: false,
                frame: None,
            },
        ],
        EpisodeOutcome::StoppedByUser,
    )
    .unwrap()
}

#[test]
fn episode_has_no_inline_jpeg_and_round_trips_frame_handles() {
    let record = episode();
    let bytes = record.to_json().unwrap();
    assert!(bytes.len() < 2048, "handle-only record stays small");
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.contains(FRAME_ID) && text.contains(SHA));
    // No integer-array payloads and no JPEG SOI marker (0xFF 0xD8) in the record.
    assert!(!bytes.windows(2).any(|w| w == [0xFF, 0xD8]));
    assert!(!text.contains("[255,216"));
    let back = EpisodeRecord::from_json(&bytes).unwrap();
    assert_eq!(back, record);
    let frames: Vec<_> = back.frames().collect();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].frame_id(), FRAME_ID);
    assert_eq!(frames[0].sha256(), SHA);
    assert_eq!(frames[0].mime(), FrameMime::Jpeg);
}

#[test]
fn episode_refuses_inline_pixels_and_bad_handles() {
    // Loopy-style inline JPEG: a byte array under any field name is refused.
    let mut value: serde_json::Value =
        serde_json::from_slice(&episode().to_json().unwrap()).unwrap();
    value["steps"][0]["frame"]["jpeg"] = serde_json::json!([255, 216, 255, 224]);
    assert_eq!(
        EpisodeRecord::from_json(value.to_string().as_bytes()),
        Err(EpisodeError::Malformed)
    );
    let mut value: serde_json::Value =
        serde_json::from_slice(&episode().to_json().unwrap()).unwrap();
    value["samples"] = serde_json::json!([[255, 216, 255]]);
    assert_eq!(
        EpisodeRecord::from_json(value.to_string().as_bytes()),
        Err(EpisodeError::Malformed)
    );
    // Step-level unknown fields (inline bytes on an operation) are refused too.
    let mut value: serde_json::Value =
        serde_json::from_slice(&episode().to_json().unwrap()).unwrap();
    value["steps"][2]["screenshot"] = serde_json::json!([255, 216]);
    assert_eq!(
        EpisodeRecord::from_json(value.to_string().as_bytes()),
        Err(EpisodeError::Malformed)
    );
    // Oversized payload is refused even if otherwise well-shaped.
    let big = format!(
        r#"{{"episode_id":"e","request":"r","steps":[],"outcome":"completed","pad":"{}"}}"#,
        "x".repeat(MAX_EPISODE_BYTES)
    );
    assert_eq!(
        EpisodeRecord::from_json(big.as_bytes()),
        Err(EpisodeError::Malformed)
    );
    // Handles are validated on construction and on decode.
    assert_eq!(
        FrameRef::new("ABC", SHA, FrameMime::Png, 1, 1),
        Err(EpisodeError::BadFrameId)
    );
    assert_eq!(
        FrameRef::new(FRAME_ID, "zz", FrameMime::Png, 1, 1),
        Err(EpisodeError::BadSha256)
    );
    assert_eq!(
        FrameRef::new(FRAME_ID, SHA, FrameMime::Png, 0, 1),
        Err(EpisodeError::BadDimensions)
    );
    let mut value: serde_json::Value =
        serde_json::from_slice(&episode().to_json().unwrap()).unwrap();
    value["steps"][0]["frame"]["sha256"] = serde_json::json!("A".repeat(64));
    assert_eq!(
        EpisodeRecord::from_json(value.to_string().as_bytes()),
        Err(EpisodeError::Malformed)
    );
}
