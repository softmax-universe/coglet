use super::*;

fn delivery(sender: &str, id: u64) -> Value {
    json!({"id":format!("{id:032x}"),"sender":sender,"event":{
        "source":sender,"kind":"test.update","seq":id,"logical_time":id,
        "correlation_id":"a".repeat(32),"payload":{"text":format!("update {id}")}
    }})
}

#[test]
fn old_waiting_messages_upgrade_once_in_both_orders_and_remain_writable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kernel.db");
    let sender = format!("coglet:{}", "01".repeat(32));
    // The exact two pre-upgrade table shapes, including overlapping deliveries,
    // a hold-only delivery and an unread-only delivery. No new initializer yet.
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE presence_holds(id INTEGER PRIMARY KEY AUTOINCREMENT,
        cogent TEXT NOT NULL,coglet TEXT NOT NULL,cbor_bytes BLOB NOT NULL,delivery_json TEXT NOT NULL);
        CREATE TABLE domain_unread_updates(id INTEGER PRIMARY KEY AUTOINCREMENT,
        cogent TEXT NOT NULL,domain TEXT NOT NULL,delivery_id TEXT NOT NULL,text TEXT NOT NULL,
        UNIQUE(cogent,delivery_id));
        CREATE INDEX idx_domain_unread_cogent_domain ON domain_unread_updates(cogent,domain,id);") .unwrap();
    for id in [2, 1, 3] {
        let msg = delivery(&sender, id);
        db.execute("INSERT INTO presence_holds(cogent,coglet,cbor_bytes,delivery_json) VALUES('c',?1,?2,?3)",
            params![sender,encode(&msg).unwrap(),msg.to_string()]).unwrap();
    }
    for id in [1, 2, 4] {
        db.execute("INSERT INTO domain_unread_updates(cogent,domain,delivery_id,text) VALUES('c','app',?1,?2)",
            params![format!("{id:032x}"),format!("update {id}")]).unwrap();
    }
    drop(db);
    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store
                .db
                .query_row(
                    "SELECT type FROM sqlite_master WHERE name='presence_holds'",
                    [],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            "view"
        );
        assert_eq!(
            store
                .db
                .query_row("SELECT count(*) FROM domain_unread_updates", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            4
        );
        assert_eq!(
            store.domain_pending_updates("c").unwrap(),
            [("app".into(), 3)]
        );
        let tx = store.db.unchecked_transaction().unwrap();
        let held = load_holds(&tx, "c", &sender).unwrap();
        assert_eq!(
            held.iter()
                .map(|(_, _, v)| v["event"]["seq"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            [2, 1, 3]
        );
    }
    let mut store = Store::open(&path).unwrap();
    // The previous version's INSERT OR IGNORE also attaches unread metadata to
    // a hold-only row. Its initializer does not replace the compatibility view.
    store.db.execute_batch("CREATE TABLE IF NOT EXISTS presence_holds(id INTEGER PRIMARY KEY,cogent TEXT,coglet TEXT,cbor_bytes BLOB,delivery_json TEXT);").unwrap();
    store.db.execute("INSERT OR IGNORE INTO domain_unread_updates(cogent,domain,delivery_id,text) VALUES('c','app',?1,'update 3')",[format!("{:032x}",3)]).unwrap();
    assert_eq!(
        store.domain_pending_updates("c").unwrap(),
        [("app".into(), 4)]
    );
    // Return to the original fixture without consuming the independent hold.
    store
        .db
        .execute(
            "DELETE FROM domain_unread_updates WHERE cogent='c' AND delivery_id=?1",
            [format!("{:032x}", 3)],
        )
        .unwrap();
    // Pre-upgrade SQL remains readable and writable. Reinitialization must
    // neither recopy old holds nor invent unread bubbles for hold-only rows.
    let msg = delivery(&sender, 5);
    store.db.execute("INSERT INTO presence_holds(cogent,coglet,cbor_bytes,delivery_json) VALUES('c',?1,?2,?3)",
        params![sender,encode(&msg).unwrap(),msg.to_string()]).unwrap();
    store
        .domain_record_unread_update("c", "app", &format!("{:032x}", 5), "update 5")
        .unwrap();
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM domain_unread_updates", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        5
    );
    let removed = store
        .domain_dismiss_unread_updates("c", "app", &sender, &[format!("{:032x}", 2)])
        .unwrap();
    assert_eq!(removed, [(format!("{:032x}", 2), "update 2".into())]);
    // A dismissed delivery must not reappear via its held representation.
    assert_eq!(store.presence_hold_counts("c", &sender).unwrap().0, 3);
    assert_eq!(
        store
            .domain_drain_unread_updates("c", "app", &sender)
            .unwrap(),
        ["update 1", "update 4", "update 5"]
    );
    assert_eq!(store.presence_hold_counts("c", &sender).unwrap(), (0, 0));
    drop(store);
    let store = Store::open(&path).unwrap();
    assert!(store.domain_pending_updates("c").unwrap().is_empty());
    assert_eq!(store.presence_hold_counts("c", &sender).unwrap(), (0, 0));
}
