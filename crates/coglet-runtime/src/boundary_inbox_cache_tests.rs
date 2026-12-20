use super::*;
use serde_json::json;
use std::collections::BTreeMap;

const PROFILE: crate::ContractProfile = crate::ContractProfile::Surface01;

fn line(index: usize, id_seed: usize) -> Vec<u8> {
    let source = format!("hub:{}", "1".repeat(64));
    let id = format!("{:032x}", id_seed);
    let mut out = serde_json::to_vec(&json!({"id":id,"index":index,"sender":source,
        "event":{"source":source,"kind":"test.message","seq":index,"logical_time":10,
        "payload":{"pad":"x".repeat(100)},"correlation_id":id}}))
    .unwrap();
    out.push(b'\n');
    out
}

fn snapshot(raw: &[u8]) -> Snapshot {
    let mut files = BTreeMap::new();
    files.insert("/data/inbox.jsonl".to_owned(), hex::encode(raw));
    Snapshot::new(files).unwrap()
}

/// Reference: validate the whole file from scratch, never touching the cache.
fn fresh(raw: &[u8]) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    inbox_rows_from(raw, &mut rows, &mut BTreeSet::new(), PROFILE)?;
    Ok(rows)
}

#[test]
fn incremental_inbox_matches_full_validation_and_rejects_the_same_inputs() {
    // Unique id space so concurrently running tests never share cache entries.
    let base = 0x7a00_0000usize;
    let mut raw = Vec::new();
    for i in 0..300 {
        raw.extend(line(i, base + i));
        if i % 7 == 0 {
            let got = inbox_shared(&snapshot(&raw), PROFILE).unwrap();
            assert_eq!(got.as_ref(), &fresh(&raw).unwrap());
        }
    }
    // Repeat call on identical content and a rewritten prefix both agree.
    let again = inbox_shared(&snapshot(&raw), PROFILE).unwrap();
    assert_eq!(again.as_ref(), &fresh(&raw).unwrap());
    let mut rewritten = line(0, base + 5000);
    rewritten.extend_from_slice(&raw[line(0, base).len()..]);
    let got = inbox_shared(&snapshot(&rewritten), PROFILE).unwrap();
    assert_eq!(got.as_ref(), &fresh(&rewritten).unwrap());

    // Invalid appends fail exactly like a full pass.
    let mut duplicate = raw.clone();
    duplicate.extend(line(300, base + 3));
    assert!(fresh(&duplicate).is_err());
    assert!(inbox_shared(&snapshot(&duplicate), PROFILE).is_err());
    let mut skipped = raw.clone();
    skipped.extend(line(301, base + 9000));
    assert!(inbox_shared(&snapshot(&skipped), PROFILE).is_err());
    let mut unterminated = raw.clone();
    unterminated.extend(&line(300, base + 9001)[..40]);
    assert!(inbox_shared(&snapshot(&unterminated), PROFILE).is_err());
    // A failed append must not poison later valid appends.
    let mut ok = raw.clone();
    ok.extend(line(300, base + 9002));
    let got = inbox_shared(&snapshot(&ok), PROFILE).unwrap();
    assert_eq!(got.as_ref(), &fresh(&ok).unwrap());
    assert_eq!(got.len(), 301);
}

#[test]
fn inbox_step_work_is_independent_of_history_size() {
    let base = 0x7b00_0000usize;
    let mut raw = Vec::new();
    for i in 0..2_000 {
        raw.extend(line(i, base + i));
    }
    let parsed = || PARSED_ROWS.with(|n| n.get());
    let start = parsed();
    inbox_shared(&snapshot(&raw), PROFILE).unwrap();
    assert_eq!(parsed() - start, 2_000);
    let snap = snapshot(&raw);
    inbox_shared(&snap, PROFILE).unwrap();
    for _ in 0..50 {
        let before = parsed();
        inbox_shared(&snap.clone(), PROFILE).unwrap();
        assert_eq!(parsed(), before);
    }
    // Independently constructed snapshots cannot evict a warm snapshot.
    for i in 0..10 {
        inbox_shared(&snapshot(&line(0, base + 9000 + i)), PROFILE).unwrap();
    }
    let before = parsed();
    inbox_shared(&snap, PROFILE).unwrap();
    assert_eq!(parsed(), before);
    let coglet = json!(format!("coglet:{}", "2".repeat(64)));
    let mut snap = snap;
    for i in 2_000..2_010 {
        let before_hex = snap.files()["/data/inbox.jsonl"].clone();
        raw.extend(line(i, base + i));
        let before = parsed();
        let change = json!({"method":"hub.inbox", "target":coglet,
            "actor":format!("hub:{}", "1".repeat(64)), "ticket":null, "audit_id":format!("{i:032x}"),
            "path":"/data/inbox.jsonl", "before":before_hex, "after":hex::encode(&raw)});
        snap = apply_with_profile(&snap, &change, &coglet, PROFILE).unwrap();
        assert_eq!(parsed() - before, 1);
        assert_eq!(inbox_shared(&snap, PROFILE).unwrap().len(), i + 1);
        assert_eq!(parsed() - before, 1);
    }
}
