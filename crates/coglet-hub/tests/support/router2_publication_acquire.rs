//! Acquire actual original records through the enrolled encrypted Session.
//! No trace-store RPC, signed export, private-data qualification or Kernel relay
//! policy is inferred from this public ABI 0.1 fixture's granted manage.read.
use super::*;
#[path = "../../../coglet-mock/examples/support/router2_sql_snapshot.rs"]
mod sql;

#[allow(clippy::too_many_arguments)]
pub async fn read(
    session: &Session,
    target: &str,
    root: &Path,
    out: &Path,
    records: &[Value],
    wal: &Path,
    original: &[u8],
    snapshot: &Value,
) -> Vec<Value> {
    let before = sql::dump(&root.join("device.db")).unwrap();
    let mut wire = Vec::new();
    let mut acquired = Vec::new();
    for (step, record) in records.iter().enumerate() {
        let mut denied = request(
            target,
            "manage.read",
            0xe0 + step as u8,
            json!({"path":format!("@step/{step}"),"offset":0,"limit":16384}),
        );
        denied["context"]["actor"] =
            json!(format!("hub:{}", SecretKey::from_bytes(&[74; 32]).public()));
        let reply = session.request(denied.clone()).await.unwrap();
        wire.push(json!({"request":denied,"reply":reply}));
        save(out, "acquisition-wire.json", &json!(wire));
        assert_eq!(
            reply,
            json!({"type":"error","correlation_id":denied["correlation_id"],
            "error":{"code":"permission_denied","message":"permission_denied","retryable":false}})
        );
        assert_eq!(std::fs::read(wal).unwrap(), original);
        let expected = serde_json::to_vec(record).unwrap();
        let mut bytes = Vec::new();
        loop {
            let offset = bytes.len();
            assert!(offset < expected.len());
            let req = request(
                target,
                "manage.read",
                0xe4 + step as u8,
                json!({"path":format!("@step/{step}"),"offset":offset,"limit":16384}),
            );
            let reply = session.request(req.clone()).await.unwrap();
            wire.push(json!({"request":req,"reply":reply}));
            save(out, "acquisition-wire.json", &json!(wire));
            let end = (offset + 16384).min(expected.len());
            assert_eq!(
                reply,
                json!({"type":"reply","correlation_id":req["correlation_id"],
                "result":{"step":2,"snapshot_hash":snapshot,"text":std::str::from_utf8(&expected[offset..end]).unwrap(),
                    "next_offset":end,"eof":end==expected.len()}})
            );
            bytes.extend_from_slice(reply["result"]["text"].as_str().unwrap().as_bytes());
            assert_eq!(
                std::fs::read(wal).unwrap(),
                original,
                "record export changed original WAL"
            );
            if reply["result"]["eof"] == true {
                break;
            }
        }
        assert_eq!(bytes, expected);
        std::fs::write(out.join(format!("acquired-{step}.json")), &bytes).unwrap();
        let decoded: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded, *record);
        acquired.push(decoded);
    }
    sql::identical(&before, &sql::dump(&root.join("device.db")).unwrap()).unwrap();
    save(
        out,
        "acquisition-summary.json",
        &json!({"scope":"enrolled-session-manage-read-public-records",
        "records":acquired.len(),"exchanges":wire.len(),"foreign_actor_refusals":3,
        "device_tables_unchanged":before.keys().collect::<Vec<_>>(),"wal_sha256":hash(original)}),
    );
    acquired
}
