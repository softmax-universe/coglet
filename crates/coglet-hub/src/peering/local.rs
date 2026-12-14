//! Peering local operations in the owning Store.
use super::*;

impl Store {
    /// Provision a capability in the local pinned risk catalog (e.g. low-risk
    /// mini-local `speech.room_voice`).
    pub fn peering_set_local_risk(&mut self, capability: &str, low_risk: bool) -> Result<()> {
        if !valid_common("capability-name", &json!(capability)) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO peering_local_risk_catalog(capability, low_risk)
             VALUES(?1, ?2)
             ON CONFLICT(capability) DO UPDATE SET low_risk=excluded.low_risk",
            params![capability, i64::from(low_risk)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Provision an independent local direct grant (bound to current local kill
    /// generation; does NOT depend on attending-router liveness).
    pub fn peering_grant_local_direct(&mut self, grant: &LocalDirectGrant) -> Result<()> {
        if !valid_common("node-id", &json!(grant.actor))
            || !valid_common("coglet-id", &json!(grant.coglet))
            || !valid_common("capability-name", &json!(grant.capability))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (killed, kill_gen) = kill_state_in(&tx)?;
        if killed {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO peering_local_direct_grants(actor, coglet, capability, kill_generation, active)
             VALUES(?1, ?2, ?3, ?4, 1)
             ON CONFLICT(actor, coglet, capability) DO UPDATE SET
               kill_generation=excluded.kill_generation, active=1",
            params![grant.actor, grant.coglet, grant.capability, kill_gen.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Admit an independently granted local low-risk direct call (e.g. mini-local
    /// room-voice during Softmax outage). Uses ONLY local authentication, local
    /// kill state, local risk catalog, and local direct grants.
    pub fn peering_admit_local_direct_call(
        &self,
        local_runtime_authenticated: bool,
        actor: &str,
        coglet: &str,
        capability: &str,
    ) -> Result<()> {
        if !local_runtime_authenticated {
            return Err(Error::Unauthenticated);
        }
        let tx = self.db.unchecked_transaction()?;
        let (killed, kill_gen) = kill_state_in(&tx)?;
        if killed {
            return Err(Error::Denied);
        }
        let low_risk: bool = tx
            .query_row(
                "SELECT low_risk FROM peering_local_risk_catalog WHERE capability=?1",
                [capability],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some_and(|v| v != 0);
        if !low_risk {
            return Err(Error::Denied);
        }
        let granted: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_local_direct_grants
             WHERE actor=?1 AND coglet=?2 AND capability=?3 AND kill_generation=?4 AND active=1)",
            params![actor, coglet, capability, kill_gen.to_string()],
            |r| r.get(0),
        )?;
        if !granted {
            return Err(Error::Denied);
        }
        Ok(())
    }

    /// Latch this router's LOCAL kill switch. Fences ONLY this router/runtime's
    /// adapters and grants; never fences a remote peer.
    pub fn peering_latch_local_kill(&mut self) -> Result<u64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (_, kill_gen) = kill_state_in(&tx)?;
        tx.execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])?;
        audit(
            &tx,
            json!({"method":"operator.peering.local_kill","generation":kill_gen,"outcome":"latched"}),
        )?;
        tx.commit()?;
        Ok(kill_gen)
    }

    /// Reset this router's LOCAL kill switch and bump generation so ALL pre-kill
    /// grants remain invalidated and require explicit fresh provisioning.
    pub fn peering_reset_local_kill(&mut self) -> Result<u64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (_, kill_gen) = kill_state_in(&tx)?;
        let next_gen = kill_gen.checked_add(1).ok_or(Error::Full)?;
        tx.execute(
            "UPDATE peering_kill_state SET killed=0, generation=?1 WHERE id=1",
            [next_gen.to_string()],
        )?;
        audit(
            &tx,
            json!({"method":"operator.peering.local_kill_reset","generation":next_gen,"outcome":"reset"}),
        )?;
        tx.commit()?;
        Ok(next_gen)
    }

    /// A remote kill claim across a partition is NEVER accepted (ADR-0046).
    pub fn peering_reject_remote_kill(&self, _claimed_remote_router: &str) -> Result<()> {
        Err(Error::Denied)
    }

    pub fn peering_is_locally_killed(&self) -> Result<bool> {
        let killed: i64 = self.db.query_row(
            "SELECT killed FROM peering_kill_state WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        Ok(killed != 0)
    }

    pub fn peering_inbox_len(&self) -> Result<usize> {
        let n: i64 = self
            .db
            .query_row("SELECT count(*) FROM peering_inbox", [], |r| r.get(0))?;
        usize::try_from(n).map_err(|_| Error::Invalid)
    }

    pub fn peering_receipt_count(&self) -> Result<usize> {
        let n: i64 = self
            .db
            .query_row("SELECT count(*) FROM peering_receipts", [], |r| r.get(0))?;
        usize::try_from(n).map_err(|_| Error::Invalid)
    }
}
