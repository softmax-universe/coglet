use super::*;
use rusqlite::{Connection, params};

impl Fixture {
    fn lifecycle(&self, id: u8, method: &str, params: Value) -> Value {
        json!({"correlation_id":format!("{id:02x}").repeat(16),"method":method,"target":self.target,"params":params,"context":{"actor":format!("hub:{}",self.hub.id())},"timeout_ms":10000})
    }
    async fn install(&self) -> (Value, Value) {
        let root = self.patch(&self.files(), 5);
        assert_eq!(self.send(2, &root).await.1["result"]["state"], "applied");
        let statement = json!({"purpose":"delegation","hub":self.hub.id().to_string(),"device":self.endpoint.id().to_string(),"coglet":self.target,"generation":9,"expires":NOW+1000,"methods":["hub.install","hub.receipt","hub.status","manage.patch"]});
        let key = SecretKey::from_bytes(&[3; 32]);
        let signed = json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(key.sign(&signing::preimage("delegation",&statement).unwrap()).to_bytes())});
        let request = self.lifecycle(
            3,
            "hub.install",
            json!({"initial":root["revision"],"delegation":signed}),
        );
        let reply = self.session.request(request.clone()).await.unwrap();
        assert_eq!(reply["result"]["state"], "applied", "{reply}");
        (request, reply)
    }
    fn successor(&self) -> Value {
        let mut files = self.files();
        let base = code_tree_hash(&files).unwrap();
        files.insert("payload".into(), "abcd".into());
        let mut patch = self.patch(&files, 6);
        patch["base"] = json!(base);
        self.sign(&mut patch);
        patch
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_installed_state_first_receipt_recovers_failed_sql_mirror_after_revocation() {
    let mut f = Fixture::new().await;
    let (_, install) = f.install().await;
    let sql = Connection::open(f.root.path().join("authority.db")).unwrap();
    sql.execute_batch("CREATE TRIGGER fail_mirror BEFORE UPDATE OF receipt ON proto_patch_operations WHEN NEW.operation_id='04040404040404040404040404040404' AND json_extract(NEW.receipt,'$.state')='applied' BEGIN SELECT RAISE(FAIL,'test mirror cut'); END;").unwrap();
    let patch = f.successor();
    let (request, reply) = f.send(4, &patch).await;
    assert_eq!(reply["error"]["code"], "unavailable", "{reply}");
    let queued: String = sql
        .query_row(
            "SELECT receipt FROM proto_patch_operations WHERE operation_id=?1",
            [request["correlation_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&queued).unwrap()["state"],
        "queued"
    );
    let state = Connection::open(f.config.quarantine.join("mock-installed.sqlite")).unwrap();
    let (tree, generation): (String, String) = state
        .query_row(
            "SELECT tree,generation FROM installed WHERE target=?1",
            [&f.target],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(tree, patch["revision"]);
    assert_eq!(generation, "6");
    let original: String = state
        .query_row(
            "SELECT receipt FROM receipts WHERE id=?1",
            [request["correlation_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&original).unwrap()["state"],
        "applied"
    );
    f.authority.revoke_peer(f.hub.id()).unwrap();
    sql.execute_batch("DROP TRIGGER fail_mirror").unwrap();
    f.restart().await;
    let mirrored: String = sql
        .query_row(
            "SELECT receipt FROM proto_patch_operations WHERE operation_id=?1",
            [request["correlation_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(mirrored, original);
    let audit: i64 = sql
        .query_row(
            "SELECT count(*) FROM proto_patch_audit WHERE operation_id=?1",
            [request["correlation_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(audit, 1);
    let count: i64 = state
        .query_row("SELECT count(*) FROM receipts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2); // the original install and exactly one code cut
    let retained: String = state
        .query_row(
            "SELECT receipt FROM receipts WHERE id=?1",
            [install["result"]["operation_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&retained).unwrap(),
        install["result"]
    );
    assert_eq!(
        f.send(5, &patch).await.1["error"]["code"],
        "permission_denied"
    );
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_install_receipt_scope_and_cross_method_ids_are_fenced() {
    let f = Fixture::new().await;
    let (install, reply) = f.install().await;
    let actor = format!("hub:{}", SecretKey::from_bytes(&[9; 32]).public());
    // Both methods were provisioned for this foreign actor; refusal therefore
    // exercises owner scope, not merely a missing grant.
    assert_eq!(
        f.receipt(&install["correlation_id"], actor.clone()).await["error"]["code"],
        "not_found"
    );
    let mut foreign = install.clone();
    foreign["context"]["actor"] = json!(actor);
    foreign["correlation_id"] = json!("08".repeat(16));
    assert_eq!(
        f.session.request(foreign).await.unwrap()["error"]["code"],
        "conflict"
    );
    assert_eq!(f.session.request(install.clone()).await.unwrap(), reply);
    assert_eq!(
        f.send(3, &f.successor()).await.1["error"]["code"],
        "conflict"
    );
    let mut collide = install.clone();
    collide["correlation_id"] = json!("02".repeat(16));
    assert_eq!(
        f.session.request(collide).await.unwrap()["error"]["code"],
        "conflict"
    );
    let sql = Connection::open(f.root.path().join("authority.db")).unwrap();
    sql.execute(
        "DELETE FROM proto_scopes WHERE actor=?1 AND method='hub.install'",
        params![format!("hub:{}", f.hub.id())],
    )
    .unwrap();
    assert_eq!(
        f.receipt(&install["correlation_id"], format!("hub:{}", f.hub.id()))
            .await["error"]["code"],
        "permission_denied"
    );
    f.close().await;
}
