use super::*;

fn hold(store: &Store, id: u64) {
    let msg = json!({"id":format!("{id:032x}")});
    store.db.execute("INSERT INTO presence_holds(cogent,coglet,cbor_bytes,delivery_json) VALUES('c','sender',?1,?2)",
        params![encode(&msg).unwrap(),msg.to_string()]).unwrap();
}

fn unread(store: &mut Store, domain: &str, id: u64) {
    store
        .domain_record_unread_update("c", domain, &format!("{id:032x}"), &format!("update {id}"))
        .unwrap();
}

#[test]
fn interleaved_arrivals_keep_unread_order_and_retention_independent_of_holds() {
    let mut store = Store::open(":memory:").unwrap();
    hold(&store, 20);
    hold(&store, 1);
    unread(&mut store, "app", 2);
    hold(&store, 2);
    unread(&mut store, "app", 1);
    assert_eq!(
        store.domain_peek_unread_updates("c").unwrap(),
        [
            ("app".into(), "update 2".into()),
            ("app".into(), "update 1".into())
        ]
    );
    // Repeated unread arrival does not move it, including the old INSERT path.
    store.db.execute("INSERT OR IGNORE INTO domain_unread_updates(cogent,domain,delivery_id,text) VALUES('c','app',?1,'duplicate')", [format!("{:032x}",2)]).unwrap();
    for id in 3..=17 {
        unread(&mut store, "app", id);
    }
    let items = store.domain_unread_items("c").unwrap();
    assert_eq!(items.len(), 16);
    assert!(items.iter().any(|(_, id, _)| id == &format!("{:032x}", 1)));
    assert!(!items.iter().any(|(_, id, _)| id == &format!("{:032x}", 2)));
    assert_eq!(store.presence_hold_counts("c", "sender").unwrap().0, 3);
    // The oldest backing row is the most recently updated domain, not victim.
    hold(&store, 20);
    unread(&mut store, "game", 21);
    unread(&mut store, "web", 22);
    unread(&mut store, "shell", 23);
    unread(&mut store, "mail", 24);
    unread(&mut store, "chat", 25);
    unread(&mut store, "notes", 26);
    unread(&mut store, "docs", 20);
    unread(&mut store, "new", 27);
    let domains = store.domain_pending_updates("c").unwrap();
    assert!(domains.iter().any(|(d, _)| d == "docs"));
    assert!(!domains.iter().any(|(d, _)| d == "app"));
}

#[test]
fn preceding_binary_sql_sees_only_unread_rows_and_remains_writable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    hold(&store, 1);
    unread(&mut store, "app", 2);
    hold(&store, 2);
    unread(&mut store, "app", 1);
    hold(&store, 3); // invisible to all prior unread queries, without new filters
    drop(store);
    let db = Connection::open(&path).unwrap();
    // Rollback is an offline reverse migration: the old initializer cannot
    // create its index on a view. Run the shipped SQL, not a test-only inverse.
    db.execute_batch(include_str!("../../../../scripts/presence-waiting-rollback.sql")).unwrap();
    // Previous Store initializer, including its index on the old SQL name.
    db.execute_batch("CREATE TABLE IF NOT EXISTS domain_unread_updates(
        id INTEGER PRIMARY KEY AUTOINCREMENT,cogent TEXT NOT NULL,domain TEXT NOT NULL,
        delivery_id TEXT NOT NULL,text TEXT NOT NULL,UNIQUE(cogent,delivery_id));
        CREATE INDEX IF NOT EXISTS idx_domain_unread_cogent_domain ON domain_unread_updates(cogent,domain,id);").unwrap();
    let pending: Vec<(String,i64)> = db.prepare("SELECT domain, COUNT(*) FROM domain_unread_updates WHERE cogent=?1 GROUP BY domain ORDER BY domain ASC LIMIT 8").unwrap()
        .query_map(["c"], |r| Ok((r.get(0)?,r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
    assert_eq!(pending, [("app".into(), 2)]);
    for limit in [8, 128] {
        let items: Vec<String> = db.prepare(&format!("SELECT text FROM domain_unread_updates WHERE cogent=?1 ORDER BY id DESC LIMIT {limit}")).unwrap()
            .query_map(["c"], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(items, ["update 1", "update 2"]);
    }
    db.execute("INSERT OR IGNORE INTO domain_unread_updates(cogent,domain,delivery_id,text) VALUES('c','game',?1,'update 3')",[format!("{:032x}",3)]).unwrap();
    db.execute(
        "DELETE FROM domain_unread_updates WHERE cogent='c' AND domain='app'",
        [],
    )
    .unwrap();
    drop(db);
    let store = Store::open(&path).unwrap();
    assert_eq!(
        store.domain_pending_updates("c").unwrap(),
        [("game".into(), 1)]
    );
    assert_eq!(store.presence_hold_counts("c", "sender").unwrap().0, 3);
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM presence_waiting", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        3
    );
}
