use super::*;
use std::{
    future::Future,
    task::{Context, Poll, Waker},
};

#[test]
fn request_timeout_never_truncates_remaining_budget() {
    for (remaining, expected) in [
        (Duration::from_nanos(1), 1),
        (Duration::from_millis(400), 400),
        (Duration::from_micros(400_900), 401),
        (Duration::from_micros(59_999_999), 60_000),
        (Duration::from_secs(60), 60_000),
    ] {
        assert_eq!(request_timeout_ms(remaining), expected);
        assert!(Duration::from_millis(expected) >= remaining);
    }
}

// Same relative timeout and opaque-error mapping as Session::request, but with
// a paused clock and no networking/thread scheduling to hide the sub-ms race.
#[tokio::test(start_paused = true)]
async fn fractional_budget_does_not_report_early_transport_unavailable() {
    let remaining = Duration::from_micros(400_900);
    let deadline = Instant::now() + remaining;
    let transport = async {
        tokio::time::timeout(
            Duration::from_millis(request_timeout_ms(remaining)),
            std::future::pending::<Value>(),
        )
        .await
        .map_err(|_| InboxError::Unavailable)
    };
    let mut call = std::pin::pin!(bounded_reply(transport, deadline));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(call.as_mut().poll(&mut cx).is_pending());
    tokio::time::advance(Duration::from_millis(400)).await;
    assert!(Instant::now() < deadline);
    assert_eq!(call.as_mut().poll(&mut cx), Poll::Pending);
    tokio::time::advance(Duration::from_millis(1)).await;
    assert_eq!(call.await, Err(InboxError::Deadline));
}

#[tokio::test(start_paused = true)]
async fn expired_deadline_wins_over_ready_transport_and_worker_results() {
    for result in [Ok(json!({"type":"reply"})), Err(InboxError::Unavailable)] {
        let deadline = Instant::now() + Duration::from_millis(400);
        let (send, recv) = tokio::sync::oneshot::channel();
        let mut call = std::pin::pin!(bounded_reply(async { recv.await.unwrap() }, deadline));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(call.as_mut().poll(&mut cx).is_pending());
        // Models either a ready Session result or a completed fenced worker
        // whose JoinHandle is not observed until the absolute deadline.
        send.send(result).unwrap();
        tokio::time::advance(Duration::from_millis(400)).await;
        assert_eq!(
            call.as_mut().poll(&mut cx),
            Poll::Ready(Err(InboxError::Deadline))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn timely_reply_and_transport_failure_keep_their_meaning() {
    for result in [Ok(json!({"type":"reply"})), Err(InboxError::Unavailable)] {
        assert_eq!(
            bounded_reply(
                std::future::ready(result.clone()),
                Instant::now() + Duration::from_secs(1)
            )
            .await,
            result,
        );
    }
    assert_eq!(
        bounded_reply(
            std::future::pending(),
            Instant::now() + Duration::from_secs(1)
        )
        .await,
        Err(InboxError::Deadline),
    );
}

fn line(id: &str, index: u64) -> Vec<u8> {
    let actor = format!("hub:{}", "1".repeat(64));
    let m = json!({"id":id,"sender":actor,"index":index,"event":{"source":actor,"seq":1,"logical_time":0,"kind":"llm.reply","payload":{},"correlation_id":"4".repeat(32)}});
    let mut b = serde_json::to_vec(&m).unwrap();
    b.push(b'\n');
    b
}

#[test]
fn exact_indexed_line_controls() {
    let id = "3".repeat(32);
    let raw = line(&id, 7);
    assert_eq!(find_line(&raw, &id).unwrap(), Some(raw.clone()));
    assert_eq!(find_line(&raw, &"5".repeat(32)).unwrap(), None);
    assert_eq!(
        find_line(&raw[..raw.len() - 1], &id),
        Err(InboxError::Conflict)
    );
    let mut duplicate = raw.clone();
    duplicate.extend_from_slice(&line(&id, 8));
    assert_eq!(find_line(&duplicate, &id), Err(InboxError::Conflict));
    let mut padded = vec![b' '];
    padded.extend_from_slice(&raw);
    assert_eq!(find_line(&padded, &id), Err(InboxError::Conflict));
    assert_eq!(find_line(b"not JSON\n", &id), Err(InboxError::Conflict));
    assert_eq!(find_line(b"{}\n", &id), Err(InboxError::Conflict));
}

#[test]
fn json_integer_profile_is_feature_independent_and_bounded() {
    use coglet_types_current::Value as Cbor;
    for (raw, expected) in [
        ("0", Cbor::Integer(0.into())),
        ("18446744073709551615", Cbor::Integer(u64::MAX.into())),
        ("-9223372036854775808", Cbor::Integer(i64::MIN.into())),
    ] {
        let value: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(profile(&value, 0).unwrap(), expected);
    }
    for raw in [
        "1.5",
        "1e999",
        "18446744073709551616",
        "-9223372036854775809",
    ] {
        let value: Value = serde_json::from_str(raw).unwrap();
        assert!(profile(&value, 0).is_err(), "accepted {raw}");
    }
    let mut value = json!(0);
    for _ in 0..=coglet_types_current::MAX_DEPTH {
        value = json!([value]);
    }
    assert!(profile(&value, 0).is_err());
    let id = "3".repeat(32);
    let message: Value = serde_json::from_slice(&line(&id, u64::MAX)).unwrap();
    assert!(encode_json("inbox-message", &message).is_ok());
    let mut bad = message;
    bad["index"] = json!(1.5);
    assert!(encode_json("inbox-message", &bad).is_err());
}

#[test]
fn only_matching_applied_receipt_is_terminal_success() {
    let id = "3".repeat(32);
    assert_eq!(
        check_receipt(&json!({"operation_id":id,"state":"applied"}), &id),
        Ok(true)
    );
    assert_eq!(
        check_receipt(&json!({"operation_id":id,"state":"queued"}), &id),
        Ok(false)
    );
    assert_eq!(
        check_receipt(
            &json!({"operation_id":"4".repeat(32),"state":"applied"}),
            &id
        ),
        Err(InboxError::Conflict)
    );
    for state in ["failed", "cancelled", "unknown", ""] {
        assert_eq!(
            check_receipt(&json!({"operation_id":id,"state":state}), &id),
            Err(InboxError::Refused)
        );
    }
}

#[test]
fn wire_timeout_rounding_never_precedes_absolute_local_deadline() {
    for nanos in [
        1,
        999_999,
        1_000_000,
        1_000_001,
        399_000_001,
        399_999_999,
        400_000_000,
        59_999_999_999,
        60_000_000_000,
    ] {
        let remaining = Duration::from_nanos(nanos);
        let wire = Duration::from_millis(request_timeout_ms(remaining));
        assert!(
            wire >= remaining,
            "wire timer {wire:?} precedes local remainder {remaining:?}"
        );
        assert!(wire.saturating_sub(remaining) < Duration::from_millis(1));
        assert!((1..=60000).contains(&request_timeout_ms(remaining)));
    }
}
