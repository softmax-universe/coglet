use super::*;

#[test]
fn retained_commands_and_base_commitments_cannot_be_replaced() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA recursive_triggers=OFF").unwrap();
    super::super::admission::initialize(&db).unwrap();
    for (table, columns, values, replacement) in [
        (
            "promotion_outbox_bases",
            "operation_id,files",
            "'op',x'00'",
            "'op',x'01'",
        ),
        (
            "promotion_outbox_commitments",
            "operation_id,intent_sha256",
            "'op',x'00'",
            "'op',x'01'",
        ),
        (
            "promotion_outbox",
            "operation_id,target,proposal,generation,actor,context,intent,bundle",
            "'op','target','proposal','1','actor','{}',x'00',x'00'",
            "'op','target','proposal','2','actor','{}',x'01',x'01'",
        ),
    ] {
        db.execute(
            &format!("INSERT INTO {table}({columns}) VALUES({values})"),
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                &format!("INSERT OR REPLACE INTO {table}({columns}) VALUES({replacement})"),
                []
            )
            .is_err(),
            "{table}"
        );
    }
}

#[test]
fn retained_base_caps_entries_and_rejects_duplicate_keys_before_reading_values() {
    let files: BTreeMap<_, _> = (0..MAX_BASE_FILES)
        .map(|i| (format!("file{i}"), String::new()))
        .collect();
    let mut at_limit = encode_base(&files).unwrap();
    assert_eq!(decode_base(&at_limit).unwrap(), files);
    assert_eq!(at_limit.pop(), Some(b'}'));
    at_limit.extend_from_slice(br#","overflow":null}"#);
    for (encoded, expected) in [
        (at_limit.as_slice(), "too many base files"),
        (br#"{"a":"00","a":null}"#.as_slice(), "duplicate base path"),
    ] {
        let Err(Error::Encoding(error)) = decode_base(encoded) else {
            panic!("expected parser rejection for {expected}");
        };
        assert!(error.to_string().contains(expected), "{error}");
    }
}

#[test]
fn retained_base_enforces_encoded_byte_limit() {
    // Two braces, two quoted strings and a colon, plus the one-byte key.
    let mut files = BTreeMap::from([("a".into(), "00".repeat((MAX_BASE_JSON - 8) / 2))]);
    let encoded = encode_base(&files).unwrap();
    assert_eq!(encoded.len(), MAX_BASE_JSON);
    drop(encoded);
    files.get_mut("a").unwrap().push_str("00");
    assert!(matches!(encode_base(&files), Err(Error::Full)));
    drop(files);
    assert!(matches!(
        decode_base(&vec![b' '; MAX_BASE_JSON + 1]),
        Err(Error::Full)
    ));
}

#[test]
fn retained_base_enforces_path_hex_and_file_directory_boundaries() {
    let path = vec!["a".repeat(128); 32].join("/");
    let files = BTreeMap::from([(path.clone(), "ab00".into())]);
    assert_eq!(decode_base(&encode_base(&files).unwrap()).unwrap(), files);
    for (path, bytes) in [
        (format!("{path}/a"), "00"),
        ("a".repeat(129), "00"),
        ("a/.GiT/b".into(), "00"),
        ("a//b".into(), "00"),
        ("a/../b".into(), "00"),
        ("a".into(), "0"),
        ("a".into(), "AF"),
    ] {
        let files = BTreeMap::from([(path, bytes.into())]);
        assert!(encode_base(&files).is_err());
        assert!(decode_base(&serde_json::to_vec(&files).unwrap()).is_err());
    }
    let files = BTreeMap::from([("a".into(), String::new()), ("a/b".into(), String::new())]);
    assert!(encode_base(&files).is_err());
    assert!(decode_base(br#"{"a":"","a/b":""}"#).is_err());
}
