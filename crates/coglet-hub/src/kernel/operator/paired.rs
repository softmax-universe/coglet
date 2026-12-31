//! Atomic policy admission; permanent pins also fence legacy policy writers.
use super::*;

pub(crate) fn initialize(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS paired_policy_pins(peer TEXT PRIMARY KEY);
        CREATE TRIGGER IF NOT EXISTS paired_policy_update BEFORE UPDATE ON peer_policies
        WHEN EXISTS(SELECT 1 FROM paired_policy_pins WHERE peer=OLD.peer)
          AND (NEW.peer IS NOT OLD.peer OR NEW.allowed_role IS NOT OLD.allowed_role
            OR NEW.node_id IS NOT OLD.node_id OR NEW.browser_allowed IS NOT OLD.browser_allowed)
        BEGIN SELECT RAISE(ABORT,'immutable paired policy'); END;
        CREATE TRIGGER IF NOT EXISTS paired_policy_delete BEFORE DELETE ON peer_policies
        WHEN EXISTS(SELECT 1 FROM paired_policy_pins WHERE peer=OLD.peer)
        BEGIN SELECT RAISE(ABORT,'immutable paired policy'); END;",
    )?;
    Ok(())
}

pub(super) fn admit_in(tx: &Transaction<'_>, p: &Value) -> Result<Value> {
    let policies = p["policies"].as_array().ok_or(Error::Invalid)?;
    // Absence checks and both inserts share operator_finish's IMMEDIATE writer.
    for policy in policies {
        let peer = node(policy, "peer")?.to_string();
        let bound: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peer_policies WHERE peer=?1)
              OR EXISTS(SELECT 1 FROM devices WHERE peer=?1)
              OR EXISTS(SELECT 1 FROM revoked_peers WHERE peer=?1)",
            [&peer],
            |r| r.get(0),
        )?;
        if bound {
            return Err(Error::Conflict(0));
        }
    }
    for policy in policies {
        let peer = node(policy, "peer")?.to_string();
        tx.execute(
            "INSERT INTO peer_policies(peer,allowed_role,node_id,browser_allowed) VALUES(?1,?2,?3,?4)",
            params![peer, policy["role"].as_str(), policy["node_id"].as_str(), policy["browser_allowed"].as_bool()],
        )?;
        tx.execute("INSERT INTO paired_policy_pins(peer) VALUES(?1)", [&peer])?;
    }
    Ok(Value::Null)
}

impl Kernel {
    pub(crate) async fn operator_issuance_get(
        &self,
        peer: PeerIdentity,
        request: Request,
        provisioning: Provisioning,
        dynamic: DynamicEnrollment,
    ) -> Result<Value> {
        self.work(move |s| {
            let id = request.value()["params"]["operation_id"]
                .as_str()
                .ok_or(Error::Invalid)?;
            let saved: Option<(Vec<u8>, String)> = s
                .store
                .db
                .query_row(
                    "SELECT intent,response FROM operator_operations WHERE uid=?1 AND id=?2",
                    params![peer.uid, id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (intent, response) = saved.ok_or(Error::Denied)?;
            let value = coglet_proto::wire::decode(&intent).map_err(|_| Error::Invalid)?;
            let mut value = value;
            value["timeout_ms"] = json!(1000);
            let original = Request::parse(&serde_json::to_vec(&value)?)?;
            if !matches!(
                original.value()["op"].as_str(),
                Some("peer.policy.admit_pair" | "enrollment.window" | "enrollment.invite")
            ) || !provisioning.permits_with_dynamic(peer, &original, &dynamic)
            {
                return Err(Error::Denied);
            }
            // Only the original receipt/result, never retained intent or invite hash.
            Ok(serde_json::from_str(&response)?)
        })
        .await
    }
}
