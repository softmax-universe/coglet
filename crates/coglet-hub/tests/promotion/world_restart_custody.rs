//! Complete typed-row digests avoid exporting multi-hundred-MiB evidence blobs.
//! Hashes are identity checks, not authentication or substitutes for native proof.
use super::*;
use rusqlite::types::ValueRef;
use sha2::{Digest, Sha256};

pub(super) fn snapshot(db: &rusqlite::Connection) -> Vec<(String, Vec<String>)> {
    let tables: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND (name GLOB 'promotion_*' OR name GLOB 'build_*' OR name='optimizer_native_evaluations_v1') ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    tables
        .into_iter()
        .map(|table| {
            let quoted = table.replace('"', "\"\"");
            let mut query = db.prepare(&format!("SELECT * FROM \"{quoted}\"")).unwrap();
            let columns = query.column_count();
            let mut rows = query.query([]).unwrap();
            let mut digests = Vec::new();
            while let Some(row) = rows.next().unwrap() {
                let mut h = Sha256::new();
                h.update((columns as u64).to_be_bytes());
                for column in 0..columns {
                    // Type + fixed-size number or length-prefixed bytes; no textual
                    // ambiguity, rowid assumption, truncation or BLOB formatting.
                    match row.get_ref(column).unwrap() {
                        ValueRef::Null => h.update([0]),
                        ValueRef::Integer(n) => {
                            h.update([1]);
                            h.update(n.to_be_bytes());
                        }
                        ValueRef::Real(n) => {
                            h.update([2]);
                            h.update(n.to_bits().to_be_bytes());
                        }
                        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                            h.update([
                                if matches!(row.get_ref(column).unwrap(), ValueRef::Text(_)) {
                                    3
                                } else {
                                    4
                                },
                            ]);
                            h.update((bytes.len() as u64).to_be_bytes());
                            h.update(bytes);
                        }
                    }
                }
                digests.push(hex::encode(h.finalize()));
            }
            digests.sort(); // Preserve duplicates, not physical SQLite row order.
            (table, digests)
        })
        .collect()
}

pub(super) fn ticket_binding(db: &rusqlite::Connection, saved: &Value) {
    let caller = &saved["caller"];
    let ticket = caller["ticket"]["ticket_id"].as_str().unwrap();
    let operation = saved["operation"].as_str().unwrap();
    assert_eq!(saved["applied"]["code"]["scope"]["ticket"], ticket);
    assert_eq!(saved["applied"]["code"]["scope"]["actor"], caller["actor"]);
    let (context, input): (String, Vec<u8>) = db
        .query_row("SELECT context,input FROM promotion_proposals", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&context).unwrap(), *caller);
    let proposal = coglet_proto::wire::decode(&input).unwrap();
    let winner: String = db
        .query_row(
            "SELECT request_id FROM promotion_signing_reservations WHERE operation_id=?1",
            [operation],
            |r| r.get(0),
        )
        .unwrap();
    for request in [proposal["correlation_id"].as_str().unwrap(), &winner] {
        let context: String = db
            .query_row(
                "SELECT context FROM promotion_receipts WHERE actor=?1 AND id=?2",
                rusqlite::params![caller["actor"].as_str().unwrap(), request],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&context).unwrap(), *caller);
    }
    let records = audit(db);
    let admitted = records
        .iter()
        .map(|(_, r)| serde_json::from_str::<Value>(r).unwrap())
        .find(|r| r["correlation_id"] == proposal["correlation_id"])
        .unwrap();
    assert_eq!(admitted["phase"], "admitted");
    let refs = admitted["evidence_refs"].as_array().unwrap();
    assert!(refs.contains(&caller["ticket"]["evidence_ref"]));
    for report in proposal["gates"].as_array().unwrap() {
        assert!(refs.contains(&report["evidence_ref"]));
    }
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_signing_reservations",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn row_digests_preserve_types_duplicates_and_without_rowid_custody() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE promotion_receipts(x); INSERT INTO promotion_receipts VALUES(NULL),(7),('7'),(X'37'),(7);
        CREATE TABLE build_evidence(id TEXT PRIMARY KEY, bytes BLOB) WITHOUT ROWID;
        INSERT INTO build_evidence VALUES('b',X'00'),('a',X'01');").unwrap();
    let before = snapshot(&db);
    assert_eq!(before[1].1.len(), 5);
    assert_eq!(
        before[1]
            .1
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        4
    );
    db.execute_batch("UPDATE build_evidence SET bytes=X'02' WHERE id='b'")
        .unwrap();
    assert_ne!(snapshot(&db), before);
    db.execute_batch(
        "UPDATE build_evidence SET bytes=X'00' WHERE id='b'; DELETE FROM promotion_receipts;
        INSERT INTO promotion_receipts VALUES(7),(X'37'),('7'),(7),(NULL);",
    )
    .unwrap();
    assert_eq!(snapshot(&db), before);
    db.execute_batch("DELETE FROM promotion_receipts WHERE rowid=(SELECT min(rowid) FROM promotion_receipts WHERE typeof(x)='integer')").unwrap();
    assert_ne!(snapshot(&db), before);
}
