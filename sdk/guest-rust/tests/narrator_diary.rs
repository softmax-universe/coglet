use coglet_guest_rust::narrator_diary::*;
use sha2::{Digest, Sha256};

fn run(source: &str, id: &str, sequence: u64, summary: &str) -> CompletedRun {
    CompletedRun {
        source_id: source.into(),
        run_id: id.into(),
        sequence,
        summary: summary.into(),
    }
}
fn diary() -> NarratorDiary {
    let mut d = NarratorDiary::new();
    for i in 0..3 {
        d.append(&run(
            "builder",
            &format!("r{i}"),
            i,
            &format!("summary {i}"),
        ))
        .unwrap();
    }
    d
}

#[test]
fn append_order_duplicates_and_atomic_errors() {
    let mut d = diary();
    let before = d.clone();
    for (r, e) in [
        (run("builder", "r1", 3, "duplicate"), Error::Duplicate),
        (run("builder", "new", 2, "tie"), Error::Sequence),
        (run("builder", "new", 4, "gap"), Error::Sequence),
        (run("builder", "new", u64::MAX, "overflow"), Error::Sequence),
    ] {
        assert_eq!(d.append(&r), Err(e));
        assert_eq!(d, before);
    }
    // Run identity includes source, and compares exact UTF-8 (no normalization).
    d.append(&run("other", "r1", 3, "same run id, different source"))
        .unwrap();
    d.append(&run("builder", "é", 4, "")).unwrap();
    d.append(&run("builder", "e\u{301}", 5, "")).unwrap();
    assert_eq!(d.len(), 6);
}

#[test]
fn text_and_utf8_byte_limits_are_atomic() {
    let mut d = NarratorDiary::new();
    for bad in ["", "a\n", "a\t", "\0", "\u{85}", "\u{7f}"] {
        assert_eq!(d.append(&run(bad, "r", 0, "ok")), Err(Error::InvalidText));
        assert_eq!(d.append(&run("s", bad, 0, "ok")), Err(Error::InvalidText));
        assert!(d.is_empty());
    }
    for bad in ["\0", "\r", "\u{85}", "\u{7f}"] {
        assert_eq!(d.append(&run("s", "r", 0, bad)), Err(Error::InvalidText));
        assert!(d.is_empty());
    }
    for r in [
        run(&"é".repeat(65), "r", 0, ""),
        run("s", &"é".repeat(65), 0, ""),
        run("s", "r", 0, &"x".repeat(MAX_SUMMARY_BYTES + 1)),
    ] {
        assert_eq!(d.append(&r), Err(Error::Limit));
        assert!(d.is_empty());
    }
    let exact = run(
        &"é".repeat(64),
        &"🦀".repeat(32),
        0,
        &"🦀".repeat(MAX_SUMMARY_BYTES / 4),
    );
    d.append(&exact).unwrap();
    assert_eq!(d.payload_bytes(), 256 + MAX_SUMMARY_BYTES);
    d.append(&run("s", "multiline", 1, "one\ntwo\tthree"))
        .unwrap();
}

#[test]
fn ordered_whole_run_ranges_empty_exact_and_over() {
    let d = diary();
    for range in [0..0, 1..1, 3..3, 0..3, 1..3] {
        let frozen = d.freeze(range.clone(), MAX_INPUT_BYTES).unwrap();
        assert_eq!(frozen.range(), range.clone());
        assert_eq!(
            frozen.entries(),
            d.entries()[range.start as usize..range.end as usize]
        );
        let exact = frozen.to_bytes().len();
        assert_eq!(d.freeze(range.clone(), exact).unwrap(), frozen);
        assert_eq!(d.freeze(range, exact - 1), Err(Error::Limit));
    }
    for (start, end) in [(2, 1), (0, 4), (4, 4), (u64::MAX, u64::MAX)] {
        let range = start..end;
        assert_eq!(d.freeze(range, MAX_INPUT_BYTES), Err(Error::Range));
    }
    assert_eq!(d.freeze(0..0, 0), Err(Error::Limit)); // canonical framing costs bytes
    assert_eq!(d.freeze(0..0, MAX_INPUT_BYTES + 1), Err(Error::Limit));
    assert!(
        NarratorDiary::new()
            .freeze(0..0, MAX_INPUT_BYTES)
            .unwrap()
            .entries()
            .is_empty()
    );
}

#[test]
fn deterministic_selected_bytes_and_digest_vector() {
    let mut d = NarratorDiary::new();
    d.append(&run("source", "r1", 0, "café\n\"done\"")).unwrap();
    let frozen = d.freeze(0..1, MAX_INPUT_BYTES).unwrap();
    let bytes = "{\"start\":0,\"end\":1,\"entries\":[{\"source_id\":\"source\",\"run_id\":\"r1\",\"sequence\":0,\"summary\":\"café\\n\\\"done\\\"\"}]}".as_bytes();
    assert_eq!(frozen.to_bytes(), bytes);
    assert_eq!(frozen.digest(), <[u8; 32]>::from(Sha256::digest(bytes)));
    // Independently computed SHA-256 pin (not a library-generated expectation).
    assert_eq!(
        hex::encode(frozen.digest()),
        "aab32155e863fe93a0a51d24d8f417a98af0bdbeb2007f9dc10dedcbe000ab99"
    );
    assert_eq!(FrozenRange::from_bytes(bytes).unwrap(), frozen);
}

#[test]
fn replay_is_frozen_and_refuses_missing_or_changed_ranges() {
    let mut d = diary();
    let frozen = d.freeze(1..3, MAX_INPUT_BYTES).unwrap();
    let bytes = frozen.to_bytes();
    let digest = frozen.digest();
    let empty = d.freeze(2..2, MAX_INPUT_BYTES).unwrap();
    d.append(&run("builder", "later", 3, "later")).unwrap();
    assert_eq!(d.replay(&frozen).unwrap().to_bytes(), bytes);
    assert_eq!(d.replay(&empty).unwrap(), empty);
    assert_eq!(frozen.digest(), digest);
    assert_eq!(
        NarratorDiary::new().replay(&frozen),
        Err(Error::ReplayMismatch)
    );
    let mut other = NarratorDiary::new();
    for i in 0..3 {
        other
            .append(&run("builder", &format!("r{i}"), i, "changed"))
            .unwrap();
    }
    assert_eq!(other.replay(&frozen), Err(Error::ReplayMismatch));
    let changed = String::from_utf8(bytes.clone())
        .unwrap()
        .replace("builder", "other");
    let changed = FrozenRange::from_bytes(changed.as_bytes()).unwrap();
    assert_eq!(d.replay(&changed), Err(Error::ReplayMismatch));
    assert_eq!(
        d.replay(&FrozenRange::from_bytes(&bytes).unwrap()).unwrap(),
        frozen
    );
}

#[test]
fn snapshots_are_owned_and_restore_revalidates_everything() {
    let mut d = diary();
    let before = d.to_bytes();
    let mut input = run("s", "next", 3, "original");
    d.append(&input).unwrap();
    input.summary = "mutated".into();
    let mut entries = d.entries();
    entries[0].summary = "mutated".into();
    let f = d.freeze(0..4, MAX_INPUT_BYTES).unwrap();
    let mut detached = f.entries();
    detached[0].source_id.clear();
    assert_eq!(d.entries()[3].summary, "original");
    assert_eq!(d.entries()[0].summary, "summary 0");
    let restored = NarratorDiary::from_bytes(&before).unwrap();
    assert_eq!(restored.to_bytes(), before);
    assert_eq!(restored, diary());
    let text = String::from_utf8(before.clone()).unwrap();
    let bad = [
        format!("{text}\n").into_bytes(),
        text.replace("\"entries\":", "\"extra\":1,\"entries\":")
            .into_bytes(),
        text.replace("\"sequence\":0", "\"sequence\":0,\"sequence\":0")
            .into_bytes(),
        text.replace("\"sequence\":1", "\"sequence\":0")
            .into_bytes(),
        text.replace("\"r1\"", "\"r0\"").into_bytes(),
        text.replace("\"builder\"", "\"\"").into_bytes(),
        text.replace("\"summary 0\"", "\"\\u0000\"").into_bytes(),
        text.replace("\"sequence\":0", "\"sequence\":0.0")
            .into_bytes(),
        vec![0xff],
    ];
    for bytes in bad {
        assert!(NarratorDiary::from_bytes(&bytes).is_err());
        assert_eq!(restored.to_bytes(), before);
    }
    assert_eq!(
        NarratorDiary::from_bytes(&vec![b' '; MAX_INPUT_BYTES + 1]),
        Err(Error::Limit)
    );
}

#[test]
fn frozen_restore_refuses_noncanonical_and_invalid_values() {
    let f = diary().freeze(0..2, MAX_INPUT_BYTES).unwrap();
    let text = String::from_utf8(f.to_bytes()).unwrap();
    for bad in [
        format!(" {text}"),
        format!("{text}\n"),
        text.replace("\"start\":0", "\"start\":3"),
        text.replace("\"end\":2", "\"end\":18446744073709551615"),
        text.replace("\"sequence\":1", "\"sequence\":2"),
        text.replace("\"r1\"", "\"r0\""),
        text.replace("\"builder\"", "\"\\u0062uilder\""),
        text.replace("\"start\":0", "\"start\":0,\"start\":0"),
        text.replace("\"start\":0", "\"extra\":0,\"start\":0"),
        text.replace("\"summary 0\"", "\"\\u0000\""),
    ] {
        assert!(FrozenRange::from_bytes(bad.as_bytes()).is_err(), "{bad}");
    }
    assert!(FrozenRange::from_bytes(b"{\"start\":0,\"end\":1,\"entries\":[]}").is_err());
    assert_eq!(
        FrozenRange::from_bytes(&vec![b' '; MAX_INPUT_BYTES + 1]),
        Err(Error::Limit)
    );
}

#[test]
fn count_and_payload_capacity_refuse_without_partial_append() {
    let mut d = NarratorDiary::new();
    for i in 0..MAX_ENTRIES {
        d.append(&run("s", &i.to_string(), i as u64, "")).unwrap();
    }
    let before = d.clone();
    assert_eq!(
        d.append(&run("s", "over", MAX_ENTRIES as u64, "")),
        Err(Error::Limit)
    );
    assert_eq!(d, before);
    assert_eq!(NarratorDiary::from_bytes(&d.to_bytes()).unwrap(), d);
    let mut d = NarratorDiary::new();
    let mut i = 0;
    loop {
        let id = i.to_string();
        let overhead = 1 + id.len();
        let remaining = MAX_PAYLOAD_BYTES - d.payload_bytes();
        if remaining < overhead {
            break;
        }
        let summary = "x".repeat((remaining - overhead).min(MAX_SUMMARY_BYTES));
        d.append(&run("s", &id, i, &summary)).unwrap();
        i += 1;
    }
    assert_eq!(d.payload_bytes(), MAX_PAYLOAD_BYTES);
    let before = d.clone();
    assert_eq!(d.append(&run("s", "over", i, "")), Err(Error::Limit));
    assert_eq!(d, before);
    let f = d.freeze(0..i, MAX_INPUT_BYTES).unwrap();
    assert_eq!(FrozenRange::from_bytes(&f.to_bytes()).unwrap(), f);
}

#[test]
fn transcript_precedence_is_explicit_not_automatic_injection() {
    let mut d = NarratorDiary::new();
    d.append(&run("s", "r", 0, "I failed")).unwrap();
    let transcript = "I succeeded";
    let f = d.freeze(0..1, MAX_INPUT_BYTES).unwrap();
    assert_eq!(f.entries()[0].summary, "I failed");
    assert_eq!(transcript, "I succeeded");
    assert!(TRANSCRIPT_PRECEDENCE.contains("transcript is authoritative"));
}
