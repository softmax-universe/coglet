use super::*;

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
