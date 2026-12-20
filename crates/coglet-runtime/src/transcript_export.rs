//! Lossy, default-off projection AFTER authenticated local admission, BEFORE hub storage.
use crate::{RuntimeService, SurfaceSession};
use coglet_proto::transport::Session;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(crate) const KIND: &str = "babybear.transcript_turn";
/// Trusted-local exact binding. `target` is a dedicated event-only hub ingress,
/// distinct from the local receiver so its cursor cannot consume action outcomes.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptExportPin {
    pub source: String,
    pub local_target: String,
    pub target: String,
}
pub(crate) type Slot = Arc<Mutex<Option<Arc<Export>>>>;
pub(crate) struct Export {
    pub pin: TranscriptExportPin,
    pub session: Session,
    pub runtime: tokio::runtime::Handle,
    pub flight: Arc<tokio::sync::Semaphore>,
    pub active: std::sync::atomic::AtomicBool,
    // Serialized with each nonblocking transport poll and source retirement.
    pub authority_revision: Mutex<u64>,
}
pub(crate) fn retire_source(service: &RuntimeService, source: &str) {
    if let Ok(slot) = service.transcript_export.lock()
        && let Some(export) = slot.as_ref()
        && export.pin.source == source
    {
        if let Ok(mut revision) = export.authority_revision.lock() {
            *revision = revision.saturating_add(1);
        } else {
            export
                .active
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
}
/// Closed projection: never clone arbitrary payload subtrees into hub.events.
fn project(event: &Value) -> Option<Value> {
    let p = &event["payload"];
    let text = p["heard_user"]["text"].as_str()?;
    if text.is_empty() || text.len() > 16_384 {
        return None;
    }
    let end = p["heard_user"]["end_ms"].as_u64()?;
    let alignment = p["heard_user"]["alignment"].as_array()?;
    if alignment.is_empty() || alignment.len() > 1024 {
        return None;
    }
    let (mut ms, mut bytes) = (0, 0);
    let mut points = Vec::new();
    for point in alignment {
        let m = point["end_ms"].as_u64()?;
        let b = usize::try_from(point["utf8_end"].as_u64()?).ok()?;
        if m < ms || m > end || b <= bytes || b > text.len() || !text.is_char_boundary(b) {
            return None;
        }
        points.push(json!({"end_ms":m,"utf8_end":b}));
        (ms, bytes) = (m, b);
    }
    if bytes != text.len() {
        return None;
    }
    let string = |v: &Value| -> Option<String> {
        let s = v.as_str()?;
        (!s.is_empty() && s.len() <= 256).then(|| s.to_owned())
    };
    let mut payload = json!({"client_turn_id":string(&p["client_turn_id"])?,
        "utterance":string(&p["utterance"])?,"device_id":string(&p["device_id"])?,
        "heard_user":{"text":text,"end_ms":end,"alignment":points},"heard_reply":null});
    let timing = &p["timing"];
    let start = timing["mono_start_us"].as_u64()?;
    let finish = timing["mono_end_us"].as_u64()?;
    if finish < start {
        return None;
    }
    payload["timing"] = json!({"clock_epoch":string(&timing["clock_epoch"])?,
        "mono_start_us":start,"mono_end_us":finish,
        "wall_start_ms":timing["wall_start_ms"].as_u64()?,
        "wall_end_ms":timing["wall_end_ms"].as_u64()?});
    let speaker = &p["speaker"];
    if speaker["utterance"] != p["utterance"] || speaker["device_id"] != p["device_id"] {
        return None;
    }
    payload["speaker"] = json!({"reference":string(&speaker["reference"])?,
        "person_id":string(&speaker["person_id"])?,"utterance":string(&speaker["utterance"])?,
        "device_id":string(&speaker["device_id"])?});
    Some(
        json!({"source":event["source"],"kind":KIND,"seq":event["seq"],
        "logical_time":event["logical_time"],"correlation_id":event["correlation_id"],"payload":payload}),
    )
}
pub(crate) fn publish(
    service: &RuntimeService,
    surface: &SurfaceSession,
    event: &Value,
    now: u64,
    expires: u64,
) {
    let Some(export) = service
        .transcript_export
        .try_lock()
        .ok()
        .and_then(|s| s.clone())
    else {
        return;
    };
    if event["kind"] != KIND
        || event["source"] != export.pin.source
        || service.transcript_target() != export.pin.local_target
    {
        return;
    }
    let Some(event) = project(event) else {
        return;
    };
    let Ok(permit) = export.flight.clone().try_acquire_owned() else {
        return;
    };
    let binding = surface.native_entry_binding();
    let Ok(revision) = export.authority_revision.try_lock().map(|r| *r) else {
        return;
    };
    let bound = Duration::from_micros(expires.saturating_sub(now)).min(Duration::from_secs(1));
    let deadline = tokio::time::Instant::now() + bound;
    let runtime = export.runtime.clone();
    runtime.spawn(async move {
        let _permit = permit;
        let exchange = async {
            let request = |offset, events| json!({"method":"hub.events","target":export.pin.target,
                "correlation_id":crate::digest(&crate::cbor(&json!([event["source"],event["seq"],offset,events])).unwrap())[..32],
                "timeout_ms":1000,"params":{"offset":offset,"events":events}});
            // Cursor lookup is read-only; a concurrent writer conflict drops this event.
            let reply = export.session.request(request(0, json!([]))).await.ok()?;
            let offset = if reply["type"] == "reply" { reply["result"]["next_offset"].as_u64()? }
                else if reply["error"]["code"] == "conflict" { reply["error"]["details"]["expected_offset"].as_u64()? }
                else { return None; };
            let _ = export.session.request(request(offset, json!([event]))).await;
            Some(())
        };
        tokio::pin!(exchange);
        let checked = std::future::poll_fn(|cx| {
            let Ok(current) = export.authority_revision.try_lock() else {
                return std::task::Poll::Ready(None);
            };
            if *current != revision {
                return std::task::Poll::Ready(None);
            }
            if !export.active.load(std::sync::atomic::Ordering::SeqCst) || binding.check_transport().is_err() || tokio::time::Instant::now() >= deadline {
                return std::task::Poll::Ready(None);
            }
            std::future::Future::poll(exchange.as_mut(), cx)
        });
        let _ = tokio::time::timeout_at(deadline, checked).await;
    });
}
#[cfg(any(test, feature = "integration-test-support"))]
pub(crate) mod tests;
