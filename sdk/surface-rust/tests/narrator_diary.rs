use coglet_surface_rust::narrator_diary::{
    Diary, Entry, Error, FrozenRange, MAX_ENCODED_BYTES, MAX_ENTRIES, MAX_ID_BYTES,
    MAX_PAYLOAD_BYTES, MAX_SUMMARY_BYTES, TRANSCRIPT_PRECEDENCE,
};

fn entry(seq: u64, source: &str, run: &str, summary: &str) -> Entry {
    Entry {
        sequence: seq,
        source: source.into(),
        run_id: run.into(),
        summary: summary.into(),
    }
}

fn filled(n: u64) -> Diary {
    let mut diary = Diary::new();
    for i in 0..n {
        diary
            .append(&entry(i, "src", &format!("r{i}"), "ok"))
            .unwrap();
    }
    diary
}

#[test]
fn rustdoc_example_and_owned_values() {
    let mut diary = filled(1);
    let original = diary.clone();
    let frozen = diary.freeze(0, 1, MAX_ENCODED_BYTES).unwrap();
    let recorded = frozen.bytes().to_vec();
    let digest = frozen.digest();
    diary.append(&entry(1, "src", "r1", "later")).unwrap();
    assert_eq!(original.entries()[0].summary, "ok");
    assert_eq!(original.len(), 1);
    let replayed = diary
        .replay(&FrozenRange::restore(&recorded, &digest).unwrap())
        .unwrap();
    assert_eq!(replayed, frozen.entries());
    let restored = Diary::restore(&original.encode()).unwrap();
    assert_eq!(restored.encode(), original.encode());
    assert!(TRANSCRIPT_PRECEDENCE.contains("authoritative"));
}

#[test]
fn duplicate_identities_and_ordering() {
    let mut diary = Diary::new();
    diary.append(&entry(0, "a", "r", "one")).unwrap();
    assert_eq!(
        diary.append(&entry(1, "a", "r", "two")),
        Err(Error::DuplicateIdentity)
    );
    diary.append(&entry(1, "b", "r", "other source")).unwrap();
    diary.append(&entry(2, "a", "r2", "")).unwrap();
    assert_eq!(
        diary.append(&entry(2, "c", "x", "tie")),
        Err(Error::Sequence)
    );
    assert_eq!(
        diary.append(&entry(4, "c", "x", "gap")),
        Err(Error::Sequence)
    );
    assert_eq!(
        diary.append(&entry(1, "c", "x", "old")),
        Err(Error::Sequence)
    );
    assert_eq!(diary.len(), 3);
    let e = entry(0, "é", "e\u{0301}", "nfc vs nfd");
    let mut other = Diary::new();
    other.append(&e).unwrap();
    other
        .append(&entry(1, "e\u{0301}", "é", "distinct"))
        .unwrap();
}

#[test]
fn empty_exact_and_over_ranges() {
    let diary = Diary::new();
    let empty = diary.freeze(0, 0, MAX_ENCODED_BYTES).unwrap();
    assert!(empty.entries().is_empty());
    assert_eq!(empty.start(), 0);
    assert_eq!(empty.stop(), 0);
    assert_eq!(diary.replay(&empty).unwrap(), empty.entries());
    assert_eq!(diary.freeze(0, 1, MAX_ENCODED_BYTES), Err(Error::Range));
    assert_eq!(diary.freeze(1, 1, MAX_ENCODED_BYTES), Err(Error::Range));
    assert_eq!(diary.freeze(1, 0, MAX_ENCODED_BYTES), Err(Error::Range));

    let diary = filled(3);
    let exact = diary.freeze(0, 3, MAX_ENCODED_BYTES).unwrap();
    assert_eq!(exact.entries().len(), 3);
    let tail = diary.freeze(3, 3, MAX_ENCODED_BYTES).unwrap();
    assert!(tail.entries().is_empty());
    let mid = diary.freeze(1, 2, MAX_ENCODED_BYTES).unwrap();
    assert_eq!(mid.entries()[0].run_id, "r1");
    assert_eq!(diary.freeze(0, 4, MAX_ENCODED_BYTES), Err(Error::Range));
    assert_eq!(diary.freeze(2, 1, MAX_ENCODED_BYTES), Err(Error::Range));
    let encoded_len = exact.bytes().len();
    assert!(diary.freeze(0, 3, encoded_len).is_ok());
    assert_eq!(diary.freeze(0, 3, encoded_len - 1), Err(Error::Limit));
    assert_eq!(diary.freeze(0, 3, MAX_ENCODED_BYTES + 1), Err(Error::Limit));
}

#[test]
fn invalid_text_and_identities() {
    let mut diary = Diary::new();
    assert_eq!(diary.append(&entry(0, "", "r", "x")), Err(Error::InvalidId));
    assert_eq!(
        diary.append(&entry(0, "s\n", "r", "x")),
        Err(Error::InvalidId)
    );
    assert_eq!(
        diary.append(&entry(0, "\0", "r", "x")),
        Err(Error::InvalidId)
    );
    assert_eq!(
        diary.append(&entry(0, &"a".repeat(MAX_ID_BYTES + 1), "r", "x")),
        Err(Error::InvalidId)
    );
    assert_eq!(
        diary.append(&entry(0, "s", "r", "\0")),
        Err(Error::InvalidText)
    );
    diary.append(&entry(0, "s", "r", "line\nok\t")).unwrap();
    assert_eq!(diary.entries()[0].summary, "line\nok\t");
    assert_eq!(
        diary.append(&entry(1, "s", "big", &"x".repeat(MAX_SUMMARY_BYTES + 1))),
        Err(Error::Limit)
    );
    let mut d = Diary::new();
    d.append(&entry(0, "s", "ok", &"x".repeat(MAX_SUMMARY_BYTES)))
        .unwrap();
}

#[test]
fn replay_mismatch_and_mutation_refusal() {
    let mut diary = filled(2);
    let frozen = diary.freeze(0, 1, MAX_ENCODED_BYTES).unwrap();
    diary.append(&entry(2, "src", "r2", "later")).unwrap();
    assert_eq!(diary.replay(&frozen).unwrap()[0].run_id, "r0");

    let mut other = Diary::new();
    other.append(&entry(0, "src", "r0", "changed")).unwrap();
    assert_eq!(other.replay(&frozen), Err(Error::Mismatch));
    assert_eq!(Diary::new().replay(&frozen), Err(Error::Mismatch));

    let mut rewritten = frozen.bytes().to_vec();
    let changed = rewritten.len() - 2;
    rewritten[changed] ^= 1;
    assert_eq!(
        FrozenRange::restore(&rewritten, &frozen.digest()),
        Err(Error::Mismatch)
    );
    assert_eq!(
        FrozenRange::restore(frozen.bytes(), "0000000000000000"),
        Err(Error::Mismatch)
    );
}

#[test]
fn deterministic_restore_refuses_noncanonical() {
    let diary = filled(2);
    let bytes = diary.encode();
    assert_eq!(Diary::restore(&bytes).unwrap().encode(), bytes);
    let pretty =
        serde_json::to_vec_pretty(&serde_json::from_slice::<serde_json::Value>(&bytes).unwrap())
            .unwrap();
    assert_ne!(pretty, bytes);
    assert_eq!(Diary::restore(&pretty), Err(Error::NotCanonical));
    let mut object: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(&bytes).unwrap();
    object.insert("extra".into(), serde_json::Value::Null);
    let unknown = serde_json::to_vec(&object).unwrap();
    assert_eq!(Diary::restore(&unknown), Err(Error::NotCanonical));
    assert_eq!(
        Diary::restore(&vec![0; MAX_ENCODED_BYTES + 1]),
        Err(Error::Limit)
    );

    let frozen = diary.freeze(0, 2, MAX_ENCODED_BYTES).unwrap();
    let restored = FrozenRange::restore(frozen.bytes(), &frozen.digest()).unwrap();
    assert_eq!(restored.bytes(), frozen.bytes());
    assert_eq!(restored.digest(), frozen.digest());
    let spaced = [frozen.bytes(), b" "].concat();
    assert_eq!(
        FrozenRange::restore(&spaced, &frozen.digest()),
        Err(Error::Mismatch)
    );
}

#[test]
fn capacity_and_utf8_payload() {
    let e = entry(0, "é", "🙂", "café");
    let mut diary = Diary::new();
    diary.append(&e).unwrap();
    assert_eq!(diary.payload_bytes(), "é".len() + "🙂".len() + "café".len());
    let frozen = diary.freeze(0, 1, MAX_ENCODED_BYTES).unwrap();
    assert!(
        frozen
            .bytes()
            .starts_with(br#"{"version":1,"start":0,"stop":1,"entries":["#)
    );

    let mut heavy = Diary::new();
    let text = "y".repeat(MAX_SUMMARY_BYTES);
    for i in 0..255 {
        heavy
            .append(&entry(i, "s", &format!("r{i}"), &text))
            .unwrap();
    }
    let remaining = MAX_PAYLOAD_BYTES - heavy.payload_bytes();
    heavy
        .append(&entry(255, "s", "r255", &"y".repeat(remaining - 5)))
        .unwrap();
    assert_eq!(heavy.payload_bytes(), MAX_PAYLOAD_BYTES);
    let before = heavy.clone();
    assert_eq!(
        heavy.append(&entry(256, "s", "r256", "")),
        Err(Error::Limit)
    );
    assert_eq!(heavy, before);

    let mut many = filled(MAX_ENTRIES as u64);
    assert_eq!(
        many.append(&entry(MAX_ENTRIES as u64, "src", "overflow", "")),
        Err(Error::Limit)
    );
    assert_eq!(many.len(), MAX_ENTRIES);
}

#[test]
fn restore_adversarial_vectors_and_append_atomicity() {
    let mut diary = filled(2);
    let before = diary.encode();
    let mut input = entry(2, "src", "r2", "owned");
    diary.append(&input).unwrap();
    input.summary.clear();
    assert_eq!(diary.entries()[2].summary, "owned");
    for bad in [
        entry(3, "src", "r2", "duplicate"),
        entry(u64::MAX, "x", "x", "gap"),
        entry(3, "src", "r3", "\u{0085}"),
    ] {
        let snapshot = diary.encode();
        assert!(diary.append(&bad).is_err());
        assert_eq!(diary.encode(), snapshot);
    }
    // Canonical field order matters; mutate literal bytes for semantic probes.
    let text = String::from_utf8(before.clone()).unwrap();
    assert_eq!(
        Diary::restore(text.replace("r1", "r0").as_bytes()),
        Err(Error::DuplicateIdentity)
    );
    assert_eq!(
        Diary::restore(text.replace("\"sequence\":1", "\"sequence\":9").as_bytes()),
        Err(Error::Sequence)
    );
    assert_eq!(
        Diary::restore(text.replace("\"version\":1", "\"version\":2").as_bytes()),
        Err(Error::NotCanonical)
    );
    assert_eq!(
        Diary::restore(b"{\"version\":1,\"version\":1,\"entries\":[]}"),
        Err(Error::NotCanonical)
    );
    assert_eq!(Diary::restore(b"{\"version\":1,\"entries\":[{\"sequence\":0,\"source\":\"s\",\"run_id\":\"r\",\"summary\":\"\\ud800\"}]}"), Err(Error::NotCanonical));
    assert_eq!(Diary::restore(&[0xff]), Err(Error::NotCanonical));
    assert_eq!(Diary::restore(&before).unwrap().encode(), before);
}

fn fnv(bytes: &[u8]) -> String {
    format!(
        "{:016x}",
        bytes
            .iter()
            .fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(*b))
                .wrapping_mul(0x100000001b3))
    )
}

#[test]
fn frozen_restore_checks_structure_even_with_recomputed_checksum() {
    let diary = filled(3);
    let frozen = diary.freeze(1, 3, MAX_ENCODED_BYTES).unwrap();
    let text = String::from_utf8(frozen.bytes().to_vec()).unwrap();
    for (bytes, expected) in [
        (format!("{text}\n"), Error::NotCanonical),
        (
            text.replace("\"version\":1", "\"version\":2"),
            Error::NotCanonical,
        ),
        (text.replace("\"stop\":3", "\"stop\":4"), Error::Range),
        (text.replace("\"start\":1", "\"start\":4"), Error::Range),
        (
            text.replace("\"sequence\":1", "\"sequence\":0"),
            Error::Sequence,
        ),
        (text.replace("r2", "r1"), Error::DuplicateIdentity),
        (
            text.replace("\"summary\":\"ok\"", "\"summary\":\"\\u0000\""),
            Error::InvalidText,
        ),
    ] {
        assert_eq!(
            FrozenRange::restore(bytes.as_bytes(), &fnv(bytes.as_bytes())),
            Err(expected)
        );
    }
    let changed = text.replace("ok", "changed");
    let rewritten = FrozenRange::restore(changed.as_bytes(), &fnv(changed.as_bytes())).unwrap();
    assert_eq!(diary.replay(&rewritten), Err(Error::Mismatch));
    let mut replayed = diary.replay(&frozen).unwrap();
    replayed[0].summary.clear();
    assert_eq!(diary.replay(&frozen).unwrap()[0].summary, "ok");
}

#[test]
fn digest_is_fnv1a_of_exact_bytes() {
    let frozen = filled(1).freeze(0, 1, MAX_ENCODED_BYTES).unwrap();
    let expected = frozen.bytes().iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    assert_eq!(frozen.digest(), format!("{expected:016x}"));
    assert_eq!(
        frozen.bytes(),
        br#"{"version":1,"start":0,"stop":1,"entries":[{"sequence":0,"source":"src","run_id":"r0","summary":"ok"}]}"#
    );
    assert_eq!(frozen.digest(), "773102f955bb0554");
}
