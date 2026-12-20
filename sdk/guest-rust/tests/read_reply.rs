#![cfg(feature = "async-read")]
use coglet_guest_rust::read_reply::{CURSOR_PATH, Cursor, MAX_LINE_BYTES, Reply};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation, ReadRequest};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn request() -> ReadRequest {
    ReadRequest {
        id: "a".repeat(32),
        correlation_id: "b".repeat(32),
        surface: format!("surface:{}", "c".repeat(64)),
        capability: "expression.state".into(),
        args: BTreeMap::new(),
        deadline: 50_000_000,
    }
}
#[derive(Default)]
struct Files {
    files: BTreeMap<String, Vec<u8>>,
    writes: usize,
}
impl Host for Files {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        panic!("no effects")
    }
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        assert!(limit <= 4096);
        Ok(self.files.get(path).map(|bytes| {
            bytes
                .iter()
                .skip(offset as usize)
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.writes += 1;
        self.files.insert(path.into(), bytes.to_vec());
        Ok(())
    }
}
fn fixture(payload: Value) -> (Files, Event, Value) {
    let identity = coglet_types::encode_profile(
        &coglet_types::Value::serialized(&json!(["runtime.read_reply", OWNER, request().id]))
            .unwrap(),
    )
    .unwrap();
    let id = hex::encode(&Sha256::digest(identity)[..16]);
    let event = json!({"source":OWNER,"kind":"runtime.read_reply","seq":1,"logical_time":10,
        "correlation_id":request().correlation_id,"payload":payload});
    let message = json!({"index":0,"id":id,"sender":OWNER,"event":event});
    let wake: Event = serde_json::from_value(json!({"source":OWNER,"kind":"runtime.inbox","seq":2,
        "logical_time":10,"correlation_id":request().correlation_id,"payload":{"index":0,"id":id}}))
    .unwrap();
    let mut files = Files::default();
    files.files.insert(
        "/data/inbox.jsonl".into(),
        format!("{message}\n").into_bytes(),
    );
    (files, wake, message)
}
fn positive() -> Value {
    json!({"id":request().id,"ok":true,"snapshot":u64::MAX,"value":{"n":u64::MAX}})
}
fn consume(files: &mut Files, wake: &Event) -> Result<Reply, HostError> {
    let mut ctx = Context::new(files, 1, 10, 7);
    let mut cursor = Cursor::load(&mut ctx)?;
    cursor.consume(&mut ctx, wake, OWNER, &request())
}
#[test]
fn chunk_boundary_utf8_and_large_integer_reply_roundtrip() {
    for padding in 3500..4100 {
        let text = format!("{}🦀é", "x".repeat(padding));
        let (mut files, wake, _) = fixture(json!({"id":request().id,"ok":true,"snapshot":u64::MAX,
            "value":{"n":u64::MAX,"min":i64::MIN,"text":text}}));
        let reply = consume(&mut files, &wake).unwrap();
        let Reply::Positive { snapshot, value } = reply else {
            panic!()
        };
        assert_eq!(snapshot, u64::MAX);
        let actual: Value = coglet_types::Value::serialized(&value)
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(actual, json!({"n":u64::MAX,"min":i64::MIN,"text":text}));
        let cursor = Cursor::load(&mut Context::new(&mut files, 2, 10, 7)).unwrap();
        assert_eq!(cursor.index, 1);
        assert_eq!(cursor.offset, files.files["/data/inbox.jsonl"].len() as u64);
        assert!(consume(&mut files, &wake).is_err());
    }
}
#[test]
fn reply_binding_mismatch_or_malformed_line_aborts_without_cursor_advance() {
    let (files, wake, message) = fixture(positive());
    let original = files.files["/data/inbox.jsonl"].clone();
    let mut bad_lines = vec![
        b"\n".to_vec(),
        b"{\n".to_vec(),
        original[..original.len() - 1].to_vec(),
        format!(" {message}\n").into_bytes(),
        format!("{message}\r\n").into_bytes(),
        format!("{{\"index\":0,{}\n", &message.to_string()[1..]).into_bytes(),
        vec![b'x'; MAX_LINE_BYTES + 1],
    ];
    for field in [
        "index",
        "id",
        "sender",
        "event.source",
        "event.kind",
        "event.correlation_id",
        "event.payload.id",
        "event.payload.ok",
        "event.payload.snapshot",
        "extra",
    ] {
        let mut changed = message.clone();
        match field {
            "index" => changed["index"] = json!(1),
            "id" => changed["id"] = json!("e".repeat(32)),
            "sender" => changed["sender"] = json!(request().surface),
            "event.source" => changed["event"]["source"] = json!(request().surface),
            "event.kind" => changed["event"]["kind"] = json!("test.other"),
            "event.correlation_id" => changed["event"]["correlation_id"] = json!("e".repeat(32)),
            "event.payload.id" => changed["event"]["payload"]["id"] = json!("e".repeat(32)),
            "event.payload.ok" => changed["event"]["payload"]["ok"] = json!(false),
            "event.payload.snapshot" => changed["event"]["payload"]["snapshot"] = json!(1.5),
            _ => changed["extra"] = json!(0),
        }
        bad_lines.push(format!("{changed}\n").into_bytes());
    }
    for line in bad_lines {
        let mut f = Files::default();
        f.files.insert("/data/inbox.jsonl".into(), line);
        assert!(consume(&mut f, &wake).is_err());
        assert_eq!(f.writes, 0);
        assert!(!f.files.contains_key(CURSOR_PATH));
    }
    for field in [
        "source",
        "kind",
        "correlation_id",
        "payload.index",
        "payload.id",
    ] {
        let mut w = serde_json::to_value(&wake).unwrap();
        match field {
            "source" => w["source"] = json!(request().surface),
            "kind" => w["kind"] = json!("test.other"),
            "correlation_id" => w["correlation_id"] = json!("e".repeat(32)),
            "payload.index" => w["payload"]["index"] = json!(1),
            _ => w["payload"]["id"] = json!("e".repeat(32)),
        }
        let mut f = Files::default();
        f.files.insert("/data/inbox.jsonl".into(), original.clone());
        assert!(consume(&mut f, &serde_json::from_value(w).unwrap()).is_err());
        assert_eq!(f.writes, 0);
    }
}
#[test]
fn sanitized_negative_is_closed_and_nonretryable() {
    for code in [
        "permission_denied",
        "deadline_exceeded",
        "unavailable",
        "invalid_argument",
    ] {
        let payload = json!({"id":request().id,"ok":false,"error":{"code":code,
            "message":"Guest read unavailable","retryable":false}});
        let (mut files, wake, _) = fixture(payload.clone());
        assert_eq!(
            consume(&mut files, &wake).unwrap(),
            Reply::Negative { code: code.into() }
        );
        for key in ["code", "message", "retryable", "private"] {
            let mut p = payload.clone();
            p["error"][key] = match key {
                "retryable" => json!(true),
                _ => json!("private"),
            };
            let (mut f, w, _) = fixture(p);
            assert!(consume(&mut f, &w).is_err());
            assert_eq!(f.writes, 0);
        }
    }
}
