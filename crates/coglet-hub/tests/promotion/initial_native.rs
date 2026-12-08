//! Explicit native initial-install adoption seam. Gate/build authority below is
//! fixture-only: no installed activation, probation, restore or freeze is proved.
use coglet_hub::{
    Error, Kernel, Result,
    kernel::promotion::{
        BuiltCandidate, GateAuthority, GateBinding, GateReport, PromotionAuthority,
        PromotionCaller, TicketLink, TicketRules, local_applied::AppliedClient,
    },
};
use coglet_proto::wire;
use rusqlite::params;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

pub(super) struct FixtureAuthority {
    pub(super) wasm: String,
    pub(super) installed: bool,
}
impl GateAuthority for FixtureAuthority {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> Result<()> {
        Ok(())
    }
}
impl PromotionAuthority for FixtureAuthority {
    fn now_ms(&self) -> Result<u64> {
        Ok(10)
    }
    fn authorize(&self, _: &PromotionCaller, _: &str, _: &str) -> Result<String> {
        Ok("fixture".into())
    }
    fn built_candidate(&self, _: &GateBinding) -> Result<BuiltCandidate> {
        Ok(BuiltCandidate {
            wasm_sha256: self.wasm.clone(),
            signature_ref: "fixture:build".into(),
        })
    }
    fn approval(&self, _: &PromotionCaller, _: &GateBinding, _: &str, _: &str) -> Result<()> {
        Err(Error::Denied)
    }
    fn compatibility(&self, _: &GateBinding, _: &BuiltCandidate) -> Result<()> {
        Ok(())
    }
    fn executable_policy(
        &self,
        _: &GateBinding,
        _: &BuiltCandidate,
        files: &std::collections::BTreeMap<String, String>,
    ) -> Result<()> {
        if self.installed
            && files.get("bin/step.wasm").is_some_and(|b| {
                use sha2::{Digest, Sha256};
                hex::decode(b).is_ok_and(|b| hex::encode(Sha256::digest(b)) == self.wasm)
            })
        {
            Ok(())
        } else {
            Err(Error::Denied)
        }
    }
    fn ticket(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        _: &TicketLink,
        _: &Value,
        _: &BuiltCandidate,
    ) -> Result<TicketRules> {
        Err(Error::Denied)
    }
}

pub async fn exercise(
    k: &Kernel,
    root: &Path,
    hub: iroh::EndpointId,
    uid: u32,
    target: &str,
    client: AppliedClient,
    applied: &Value,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let id = "01".repeat(16);
    let clean = || {
        for table in [
            "promotion_state",
            "promotion_initial_installations_v1",
            "promotion_lkg_current",
            "promotion_lkg_snapshots",
        ] {
            assert_eq!(
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0,
                "{table}"
            );
        }
    };
    clean();
    assert!(
        k.adopt_initial_promotion(uid, &"99".repeat(16), client.clone())
            .await
            .is_err()
    );
    assert!(
        k.adopt_initial_promotion(uid.wrapping_add(1), &id, client.clone())
            .await
            .is_err()
    );
    clean();
    let original: String = db
        .query_row(
            "SELECT progress FROM operator_sagas WHERE uid=?1 AND id=?2",
            params![uid, id],
            |r| r.get(0),
        )
        .unwrap();
    let progress: Value = serde_json::from_str(&original).unwrap();
    for pointer in [
        "/actor",
        "/children/1/params/sha256",
        "/children/2/correlation_id",
        "/outcomes/2/operation_id",
        "/outcomes/4/observation/live_tree",
    ] {
        let mut bad = progress.clone();
        *bad.pointer_mut(pointer).unwrap() = json!("00".repeat(32));
        db.execute(
            "UPDATE operator_sagas SET progress=?1 WHERE uid=?2 AND id=?3",
            params![bad.to_string(), uid, id],
        )
        .unwrap();
        assert!(
            k.adopt_initial_promotion(uid, &id, client.clone())
                .await
                .is_err(),
            "{pointer}"
        );
        clean();
        db.execute(
            "UPDATE operator_sagas SET progress=?1 WHERE uid=?2 AND id=?3",
            params![original, uid, id],
        )
        .unwrap();
    }
    for (table, action) in [
        ("audit", "ABORT,'fault'"),
        ("promotion_initial_installations_v1", "IGNORE"),
        ("promotion_state", "IGNORE"),
    ] {
        db.execute_batch(&format!(
            "CREATE TRIGGER fault BEFORE INSERT ON {table} BEGIN SELECT RAISE({action}); END;"
        ))
        .unwrap();
        assert!(
            k.adopt_initial_promotion(uid, &id, client.clone())
                .await
                .is_err(),
            "{table}"
        );
        clean();
        db.execute_batch("DROP TRIGGER fault").unwrap();
    }
    // Current shared-Authority revocation refuses importing historical evidence.
    let expires: String = db
        .query_row(
            "SELECT expires FROM proto_grants WHERE method='manage.patch'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    db.execute(
        "UPDATE proto_grants SET expires='1' WHERE method='manage.patch'",
        [],
    )
    .unwrap();
    assert!(
        k.adopt_initial_promotion(uid, &id, client.clone())
            .await
            .is_err()
    );
    clean();
    db.execute(
        "UPDATE proto_grants SET expires=?1 WHERE method='manage.patch'",
        [expires],
    )
    .unwrap();
    db.execute(
        "INSERT INTO promotion_state VALUES(?1,'1',NULL,NULL,'activating')",
        [target],
    )
    .unwrap();
    assert!(
        k.adopt_initial_promotion(uid, &id, client.clone())
            .await
            .is_err()
    );
    db.execute("DELETE FROM promotion_state", []).unwrap();
    // A pristine row left by a refused initial request is safely replaceable.
    db.execute(
        "INSERT INTO promotion_state VALUES(?1,'0',NULL,NULL,'empty')",
        [target],
    )
    .unwrap();
    db.execute(
        "INSERT INTO promotion_signing_watermarks VALUES(?1,'100')",
        [target],
    )
    .unwrap();
    let reopened = Kernel::open(root, hub, Arc::new(|| Some(super::NOW))).unwrap();
    let (a, b) = tokio::join!(
        k.adopt_initial_promotion(uid, &id, client.clone()),
        reopened.adopt_initial_promotion(uid, &id, client.clone())
    );
    a.unwrap();
    b.unwrap();
    let state = || {
        db.query_row(
            "SELECT generation,live_commit,proposal,state FROM promotion_state",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .unwrap()
    };
    assert_eq!(
        state(),
        (
            applied["generation"].as_u64().unwrap().to_string(),
            applied["commit"].as_str().unwrap().into(),
            None,
            "baseline".into()
        )
    );
    for table in [
        "promotion_lkg_snapshots",
        "promotion_lkg_current",
        "promotion_signing_reservations",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0,
            "{table}"
        );
    }
    for sql in [
        "UPDATE promotion_initial_installations_v1 SET tree=tree",
        "DELETE FROM promotion_initial_installations_v1",
        "INSERT OR REPLACE INTO promotion_initial_installations_v1 SELECT * FROM promotion_initial_installations_v1",
    ] {
        assert!(db.execute(sql, []).is_err(), "{sql}");
    }
    let audits = || {
        db.query_row("SELECT count(*) FROM audit", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let before = audits();
    reopened
        .adopt_initial_promotion(uid, &id, client.clone())
        .await
        .unwrap();
    assert_eq!(audits(), before);
    k.bind_policy_registry(target, "application", "repo:fixture")
        .await
        .unwrap();
    let revision = "a1".repeat(16);
    let mut policy = json!({"version":"0.1","status":"FROZEN","coglet":target,"revision":revision,
        "control_role":"application","human_approval":false,
        "gates":[{"kind":"journal_replay","suite":"fixture","max_age_ms":100}],
        "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,
            "max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}});
    k.install_policy(wire::encode(&policy).unwrap(), None)
        .await
        .unwrap();
    let caller = PromotionCaller {
        actor: format!("hub:{hub}"),
        ticket: None,
    };
    let authority = Arc::new(FixtureAuthority {
        installed: false,
        wasm: applied["executable_sha256"].as_str().unwrap().into(),
    });
    let generation = applied["generation"].as_u64().unwrap();
    let candidate = "aa".repeat(32);
    let mut request = json!({"version":"0.1","op":"propose","correlation_id":"70".repeat(16),"coglet":target,
        "candidate":candidate,"base":null,"expected_generation":generation,"policy_revision":revision,
        "gates":[{"kind":"journal_replay","suite":"fixture","candidate":candidate,"base":null,
            "policy_revision":revision,"checked_at_ms":10,"status":"passed","evidence_ref":"fixture:gate"}]});
    let rejected = wire::decode(
        &k.promotion_request(
            caller.clone(),
            wire::encode(&request).unwrap(),
            authority.clone(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(rejected["ok"], false, "null is not an installed base");
    request["base"] = applied["commit"].clone();
    request["gates"][0]["base"] = applied["commit"].clone();
    request["correlation_id"] = json!("71".repeat(16));
    let proposed = wire::decode(
        &k.promotion_request(
            caller.clone(),
            wire::encode(&request).unwrap(),
            authority.clone(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(proposed["ok"], true, "{proposed}");
    policy["revision"] = json!("a2".repeat(16));
    k.install_policy(wire::encode(&policy).unwrap(), Some(revision))
        .await
        .unwrap();
    assert_eq!(
        state().3,
        "baseline",
        "policy replacement must not manufacture stable/LKG"
    );
    request["policy_revision"] = policy["revision"].clone();
    request["gates"][0]["policy_revision"] = policy["revision"].clone();
    request["correlation_id"] = json!("72".repeat(16));
    let proposed = wire::decode(
        &k.promotion_request(
            caller.clone(),
            wire::encode(&request).unwrap(),
            authority.clone(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(proposed["ok"], true, "{proposed}");
    let promote = json!({"version":"0.1","op":"promote","correlation_id":"73".repeat(16),"coglet":target,
        "proposal_id":proposed["result"]["proposal_id"],"expected_generation":generation});
    let admitted = wire::decode(
        &k.promotion_request(caller, wire::encode(&promote).unwrap(), authority)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(admitted["ok"], true, "{admitted}");
    let advanced = state();
    assert!(advanced.0.parse::<u64>().unwrap() > generation);
    assert_eq!(advanced.0, "101", "exceeds imported and burned generations");
    assert_eq!(advanced.1, applied["commit"].as_str().unwrap());
    assert_eq!(advanced.3, "activating");
    let before = audits();
    reopened
        .adopt_initial_promotion(uid, &id, client)
        .await
        .unwrap();
    assert_eq!(
        state(),
        advanced,
        "historical retry never rewinds current promotion"
    );
    assert_eq!(audits(), before);
}
