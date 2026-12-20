//! Adopt only this Store's completed initial deployment as an unqualified baseline.
//! Retained applied evidence is NOT current staged-tip or output authority.
use super::{dispatch_check, local_applied::AppliedClient, registration};
use crate::{Error, Kernel, Result, audit, build, kernel::saga};
use coglet_proto::{manage_patch::Patch, wire};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS promotion_initial_installations_v1(
        target TEXT PRIMARY KEY NOT NULL, uid INTEGER NOT NULL, deploy_id TEXT NOT NULL,
        generation TEXT NOT NULL, tree TEXT NOT NULL, identity BLOB NOT NULL,
        applied_reply BLOB NOT NULL CHECK(length(applied_reply) BETWEEN 1 AND 65536),
        UNIQUE(uid,deploy_id)) WITHOUT ROWID;
      CREATE TRIGGER IF NOT EXISTS promotion_initial_no_replace BEFORE INSERT ON promotion_initial_installations_v1
        WHEN EXISTS(SELECT 1 FROM promotion_initial_installations_v1 WHERE target=NEW.target OR (uid=NEW.uid AND deploy_id=NEW.deploy_id))
        BEGIN SELECT RAISE(ABORT,'retained initial installation'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_initial_no_update BEFORE UPDATE ON promotion_initial_installations_v1
        BEGIN SELECT RAISE(ABORT,'immutable initial installation'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_initial_no_delete BEFORE DELETE ON promotion_initial_installations_v1
        BEGIN SELECT RAISE(ABORT,'retained initial installation'); END;")?;
    Ok(())
}

fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::Denied) }
}
fn written(rows: usize) -> Result<()> {
    if rows == 1 {
        Ok(())
    } else {
        Err(Error::Unavailable)
    }
}

/// Match original scopes/operation IDs and the signed build under one writer.
fn own_install(
    tx: &Transaction<'_>,
    uid: u32,
    id: &str,
    hub: &str,
    device: &str,
    applied: &Value,
) -> Result<()> {
    let (intent, digest, response): (Vec<u8>, String, String) = tx
        .query_row(
            "SELECT intent,digest,response FROM operator_operations WHERE uid=?1 AND id=?2
         AND length(intent)<=1048576 AND length(CAST(response AS BLOB))<=1048576",
            params![uid, id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    require(hex::encode(Sha256::digest(&intent)) == digest)?;
    let request = wire::decode(&intent).map_err(|_| Error::Invalid)?;
    let response: Value = serde_json::from_str(&response)?;
    require(
        request["version"] == "local-1"
            && request["op"] == "deploy"
            && request["operation_id"] == id
            && request["params"]["target"] == applied["target"]
            && request["params"]["device"] == device
            && response["version"] == "local-1"
            && response["operation_id"] == id
            && response["op"] == "deploy"
            && response["receipt"]["operation_id"] == id
            && response["receipt"]["state"] == "applied"
            && response["receipt"]["error"].is_null(),
    )?;
    let progress: String = tx.query_row(
        "SELECT progress FROM operator_sagas WHERE uid=?1 AND id=?2 AND length(CAST(progress AS BLOB))<=1048576",
        params![uid,id], |r| r.get(0),
    ).optional()?.ok_or(Error::Denied)?;
    let progress: Value = serde_json::from_str(&progress)?;
    let children = progress["children"].as_array().ok_or(Error::Invalid)?;
    let outcomes = progress["outcomes"].as_array().ok_or(Error::Invalid)?;
    require(
        progress["format"] == "manage.patch/v1"
            && children.len() == 5
            && outcomes.len() == 5
            && progress["attempted"] == json!([true, true, true, true, true])
            && progress["tree"] == applied["commit"]
            && progress["generation"] == applied["generation"],
    )?;
    let actor = progress["actor"].as_str().ok_or(Error::Invalid)?;
    // The protected initial-deploy executor has no ticket. Never borrow a receipt
    // from another actor or quietly turn absent ticket into JSON null.
    let context = json!({"actor":actor});
    for (i, (method, kind)) in [
        ("hub.status", "preflight"),
        ("manage.patch", "patch"),
        ("hub.install", "install"),
        ("hub.start", "start"),
        ("hub.status", "running"),
    ]
    .iter()
    .enumerate()
    {
        let c = &children[i];
        require(
            c["method"] == *method
                && c["target"] == applied["target"]
                && c["correlation_id"] == saga::child(uid, id, kind)
                && c["context"] == context
                && outcomes[i]["state"] == "applied",
        )?;
        if i != 0 && i != 4 {
            require(
                outcomes[i]["operation_id"] == c["correlation_id"]
                    && outcomes[i]["error"].is_null(),
            )?;
        }
    }
    require(
        outcomes[4]["observation"]["state"] == "running"
            && outcomes[4]["observation"]["live_tree"] == applied["commit"]
            && outcomes[4]["observation"]["generation"] == applied["generation"],
    )?;
    let artifact = build::load_artifact(tx, uid, id)?.ok_or(Error::Denied)?;
    let patch = Patch::decode(&artifact.patch).map_err(|_| Error::Invalid)?;
    require(
        patch.value().get("base").is_none()
            && applied["router"] == hub
            && applied["boundary"]["kind"] == "install"
            && applied["code"] == applied["initial"]["code"]
            && applied["code"]["patch"] == artifact.signed
            && wire::encode(&applied["code"]["patch"]).map_err(|_| Error::Invalid)?
                == artifact.patch
            && children[1]["params"]
                == json!({"size":artifact.patch.len(),"sha256":hex::encode(Sha256::digest(&artifact.patch))})
            && children[2]["params"]["initial"] == applied["commit"],
    )?;
    for (a, c) in [
        (&applied["code"], &children[1]),
        (&applied["initial"]["install"], &children[2]),
    ] {
        require(
            a["operation_id"] == c["correlation_id"]
                && a["scope"] == json!({"actor":actor,"method":c["method"]}),
        )?;
        // Admission intent is the receiver's deterministic hash of the exact
        // original request (not a later receipt observation envelope).
        let intent = if c["method"] == "manage.patch" {
            coglet_proto::authority::patches::PatchOperation::new(
                hub.parse().map_err(|_| Error::Invalid)?,
                c,
            )
            .map_err(|_| Error::Invalid)?
            .intent()
            .to_owned()
        } else {
            hex::encode(Sha256::digest(wire::encode(&json!({"peer":hub,
                "method":c["method"],"target":c["target"],"params":c["params"],"context":c["context"]}))
                .map_err(|_|Error::Invalid)?))
        };
        require(a["intent"] == intent)?;
    }
    require(
        applied["receipt"] == outcomes[2]
            && applied["boundary"]["operation_id"] == children[2]["correlation_id"],
    )?;
    dispatch_check::prepare_code(
        &patch,
        hub,
        applied["target"].as_str().ok_or(Error::Invalid)?,
        b"{}",
        None,
        0,
        applied["executable_sha256"]
            .as_str()
            .ok_or(Error::Invalid)?,
    )?;
    Ok(())
}

impl Kernel {
    /// Trusted-local administrative API only. UID/ID select this Store's original
    /// completed deployment; they do not authenticate a caller. Never expose this
    /// to a guest, factory or wire route. The operator independently pins the client.
    /// Fetches fresh authenticated retained evidence, then atomically adopts the
    /// applied generation/tree as `baseline`, NOT stable/LKG or current staged tip.
    /// No output lease, probation, signing or restore authority is returned.
    pub async fn adopt_initial_promotion(
        &self,
        uid: u32,
        deploy_id: &str,
        client: AppliedClient,
    ) -> Result<()> {
        if !super::super::valid("correlation-id", &json!(deploy_id)) {
            return Err(Error::Invalid);
        }
        let attestation = client.attest().await.map_err(|_| Error::Unavailable)?;
        let pins = client.binding().clone();
        let id = deploy_id.to_owned();
        let boundary = self.boundary.clone();
        self.work(move |s| {
            let _fence = boundary.lock().map_err(|_|Error::Denied)?;
            let tx = s.store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let r = registration::load(&tx,&pins.target)?;
            require(pins.router == s.hub.to_string())?;
            let now = (s.clock)().ok_or(Error::Denied)?;
            registration::check(&tx,s.hub,&r,now)?;
            own_install(&tx,uid,&id,&pins.router,&r.device,attestation.result())?;
            let identity = wire::encode(&json!({"uid":uid,"deploy_id":id,
                "socket":pins.socket,"producer_uid":pins.producer_uid,"principal":pins.principal,
                "actor":pins.actor,"ticket":pins.ticket,"applied":attestation.result()})).map_err(|_|Error::Full)?;
            let saved: Option<Vec<u8>> = tx.query_row(
                "SELECT identity FROM promotion_initial_installations_v1 WHERE target=?1 AND length(identity)<=65536",
                [&pins.target], |r|r.get(0),
            ).optional()?;
            if let Some(saved) = saved {
                // An exact retry never resets a target that has since progressed.
                return require(saved == identity);
            }
            let old: Option<(String,Option<String>,Option<String>,String)> = tx.query_row(
                "SELECT generation,live_commit,proposal,state FROM promotion_state WHERE target=?1",
                [&pins.target], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
            ).optional()?;
            require(old.as_ref().is_none_or(|v| v == &("0".into(),None,None,"empty".into())))?;
            let prior: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM promotion_proposals WHERE target=?1 UNION ALL
                    SELECT 1 FROM promotion_signing_reservations WHERE target=?1 UNION ALL
                    SELECT 1 FROM promotion_outbox WHERE target=?1 UNION ALL
                    SELECT 1 FROM promotion_unsigned_intents_v1 WHERE target=?1)",
                [&pins.target], |r|r.get(0),
            )?;
            require(!prior && pins.generation > 0)?;
            written(tx.execute("INSERT INTO promotion_initial_installations_v1 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![pins.target,uid,id,pins.generation.to_string(),pins.commit,identity,attestation.raw_reply()])?)?;
            written(tx.execute("INSERT INTO promotion_state VALUES(?1,?2,?3,NULL,'baseline')
                ON CONFLICT(target) DO UPDATE SET generation=excluded.generation,live_commit=excluded.live_commit,state='baseline'",
                params![pins.target,pins.generation.to_string(),pins.commit])?)?;
            // Preserve the independently burned signing watermark unchanged. Its
            // allocator takes max(imported applied generation, burned watermark).
            let final_now = (s.clock)().filter(|v|*v>=now).ok_or(Error::Denied)?;
            registration::check(&tx,s.hub,&r,final_now)?;
            audit(&tx,json!({"method":"operator.promotion_initial_install","target":pins.target,
                "uid":uid,"deploy_id":id,"generation":pins.generation,"tree":pins.commit,
                "outcome":"baseline","evidence_sha256":hex::encode(Sha256::digest(attestation.raw_reply()))}))?;
            tx.commit()?;
            Ok(())
        }).await
    }
}
