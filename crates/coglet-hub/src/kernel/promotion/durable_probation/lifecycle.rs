//! Local lifecycle publication and historical code custody in the sole Store.
use super::{ProbationSupervisor, dispatch_check};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS promotion_lkg_snapshots(
            target TEXT NOT NULL, generation TEXT NOT NULL, operation TEXT NOT NULL UNIQUE,
            proposal TEXT NOT NULL, commit_hash TEXT NOT NULL, health_token TEXT NOT NULL UNIQUE,
            files BLOB NOT NULL CHECK(typeof(files)='blob' AND length(files) BETWEEN 2 AND {}),
            PRIMARY KEY(target,generation)
         ) WITHOUT ROWID;
         CREATE TRIGGER IF NOT EXISTS promotion_probation_checks_no_rowid_update
            BEFORE UPDATE ON promotion_probation_checks WHEN NEW.rowid IS NOT OLD.rowid
            BEGIN SELECT RAISE(ABORT,'retained probation check'); END;
         CREATE TABLE IF NOT EXISTS promotion_lkg_current(
            target TEXT PRIMARY KEY NOT NULL, generation TEXT NOT NULL,
            FOREIGN KEY(target,generation) REFERENCES promotion_lkg_snapshots(target,generation)
         ) WITHOUT ROWID;
         CREATE TRIGGER IF NOT EXISTS promotion_lkg_no_replace
            BEFORE INSERT ON promotion_lkg_snapshots
            WHEN EXISTS(SELECT 1 FROM promotion_lkg_snapshots
                WHERE (target=NEW.target AND generation=NEW.generation)
                    OR operation=NEW.operation OR health_token=NEW.health_token)
            BEGIN SELECT RAISE(ABORT,'retained LKG snapshot'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_lkg_no_update
            BEFORE UPDATE ON promotion_lkg_snapshots
            BEGIN SELECT RAISE(ABORT,'immutable LKG snapshot'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_lkg_no_delete
            BEFORE DELETE ON promotion_lkg_snapshots
            BEGIN SELECT RAISE(ABORT,'retained LKG snapshot'); END;",
        dispatch_check::MAX_BASE_JSON,
    ))?;
    // These existing evidence tables have implicit rowids in addition to
    // named keys. REPLACE can collide on either, even with recursive triggers off.
    for table in [
        "promotion_outbox",
        "promotion_outbox_bases",
        "promotion_outbox_commitments",
        "promotion_dispatch_attempts",
        "promotion_dispatch_receipts",
        "promotion_probation_checks",
        "promotion_probation_pins",
    ] {
        db.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS {table}_no_rowid_replace
             BEFORE INSERT ON {table}
             WHEN EXISTS(SELECT 1 FROM {table} WHERE rowid=NEW.rowid)
             BEGIN SELECT RAISE(ABORT,'retained promotion evidence'); END;"
        ))?;
    }
    Ok(())
}

pub(super) struct Current {
    target: String,
    generation: String,
    proposal: String,
    candidate: String,
    live: Option<String>,
    phase: String,
}

impl Current {
    /// Resolve only the original committed outbox identity. Dispatch eligibility
    /// is checked separately on begin and is deliberately unnecessary for containment.
    pub(super) fn load(
        tx: &Transaction<'_>,
        supervisor: &ProbationSupervisor,
    ) -> Result<Option<Self>> {
        let binding = supervisor.applied.binding();
        let identity = dispatch_check::probation_binding(
            tx,
            &supervisor.operation,
            binding,
            supervisor.device,
        )?;
        let generation = binding.generation.to_string();
        let state = tx
            .query_row(
                "SELECT s.state,s.live_commit FROM promotion_state s
             JOIN promotion_proposals p ON p.id=s.proposal AND p.target=s.target AND p.state=s.state
             WHERE s.target=?1 AND s.generation=?2 AND s.proposal=?3
               AND ((s.state='activating' AND s.live_commit IS ?4)
                 OR (s.state='probation' AND s.live_commit=?5))",
                params![
                    binding.target,
                    generation,
                    identity.proposal,
                    identity.base,
                    binding.commit
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(state.map(|(phase, live)| Self {
            target: binding.target.clone(),
            generation,
            proposal: identity.proposal,
            candidate: binding.commit.clone(),
            live,
            phase,
        }))
    }

    pub(super) fn require_phase(self, phase: &str) -> Result<Self> {
        if self.phase != phase {
            return Err(Error::Denied);
        }
        Ok(self)
    }

    pub(super) fn transition(&self, tx: &Transaction<'_>, next: &str) -> Result<()> {
        let live = if next == "probation" {
            Some(self.candidate.as_str())
        } else {
            self.live.as_deref()
        };
        let pending = (next != "stable").then_some(self.proposal.as_str());
        written(tx.execute(
            "UPDATE promotion_state SET state=?1,live_commit=?2,proposal=?3
             WHERE target=?4 AND generation=?5 AND proposal=?6 AND state=?7 AND live_commit IS ?8",
            params![
                next,
                live,
                pending,
                self.target,
                self.generation,
                self.proposal,
                self.phase,
                self.live
            ],
        )?)?;
        written(tx.execute(
            "UPDATE promotion_proposals SET state=?1 WHERE id=?2 AND target=?3 AND state=?4",
            params![next, self.proposal, self.target, self.phase],
        )?)
    }

    pub(super) fn retain_lkg(
        &self,
        tx: &Transaction<'_>,
        supervisor: &ProbationSupervisor,
        token: &str,
    ) -> Result<()> {
        let files = dispatch_check::probation_code(
            tx,
            &supervisor.operation,
            supervisor.applied.binding(),
        )?;
        // Operation identifies the immutable outbox, dispatch attempt, terminal
        // receipt and start pins (policy and applied attestation). The token
        // identifies the stable health observation in probation history.
        written(tx.execute(
            "INSERT INTO promotion_lkg_snapshots
                 (target,generation,operation,proposal,commit_hash,health_token,files)
             SELECT ?1,?2,?3,?4,?5,h.token,?7
             FROM promotion_probation_history h
             JOIN promotion_probation_pins p USING(operation)
             JOIN promotion_dispatch_receipts r ON r.operation_id=h.operation AND r.terminal=1
             WHERE h.operation=?3 AND h.token=?6 AND h.decision='stable'",
            params![
                self.target,
                self.generation,
                supervisor.operation,
                self.proposal,
                self.candidate,
                token,
                files
            ],
        )?)?;
        written(tx.execute(
            "INSERT INTO promotion_lkg_current(target,generation) VALUES (?1,?2)
             ON CONFLICT(target) DO UPDATE SET generation=excluded.generation",
            params![self.target, self.generation],
        )?)
    }
}

pub(super) fn written(count: usize) -> Result<()> {
    if count != 1 {
        return Err(Error::Unavailable);
    }
    Ok(())
}
