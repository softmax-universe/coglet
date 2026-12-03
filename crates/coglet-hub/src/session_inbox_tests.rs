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
