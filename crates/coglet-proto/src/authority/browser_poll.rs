//! Durable extension of the signed browser poll boundary.
use super::*;

impl Authority {
    pub(super) fn initialize_browser_poll(db: &Connection) -> Result<()> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS proto_browser_poll_holds(
            token TEXT NOT NULL, hub TEXT NOT NULL, target TEXT NOT NULL,
            PRIMARY KEY(token,target), UNIQUE(hub,target));",
        )?;
        for (table, scope) in [
            ("proto_peers", "ROW.peer=h.hub"),
            ("proto_delegations", "ROW.hub=h.hub AND ROW.coglet=h.target"),
            ("proto_grants", "ROW.peer=h.hub AND ROW.target=h.target"),
            ("proto_scopes", "ROW.peer=h.hub AND ROW.target=h.target"),
            ("proto_ended_tickets", "EXISTS(SELECT 1 FROM proto_scopes s
                WHERE s.peer=h.hub AND s.target=h.target AND s.actor=ROW.actor AND s.ticket=ROW.ticket)"),
        ] {
            for (verb, rows) in [("INSERT", &["NEW"][..]), ("DELETE", &["OLD"][..]), ("UPDATE", &["OLD","NEW"][..])] {
                for row in rows {
                    db.execute_batch(&format!(
                        "CREATE TRIGGER IF NOT EXISTS browser_hold_{table}_{verb}_{row} BEFORE {verb} ON {table}
                         WHEN EXISTS(SELECT 1 FROM proto_browser_poll_holds h WHERE {})
                         BEGIN SELECT RAISE(ABORT,'browser poll unresolved'); END;",
                        scope.replace("ROW", row)
                    ))?;
                }
            }
        }
        Ok(())
    }

    /// The caller has performed preflight in this same writer transaction.
    pub fn retain_browser_poll_in(
        tx: &rusqlite::Transaction<'_>,
        token: &str,
        hub: EndpointId,
        targets: [&str; 2],
    ) -> Result<()> {
        for target in targets {
            tx.execute(
                "INSERT INTO proto_browser_poll_holds VALUES(?1,?2,?3)",
                params![token, hub.to_string(), target],
            )?;
        }
        Ok(())
    }

    pub fn resolve_browser_poll_in(tx: &rusqlite::Transaction<'_>, token: &str) -> Result<()> {
        if tx.execute(
            "DELETE FROM proto_browser_poll_holds WHERE token=?1",
            [token],
        )? != 2
        {
            return Err(AuthorityError::PermissionDenied);
        }
        Ok(())
    }

    /// Only the receiver holding the original returned poll can call this.
    pub fn resolve_browser_poll(&self, token: &str) -> Result<()> {
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::resolve_browser_poll_in(&tx, token)?;
        tx.commit()?;
        Ok(())
    }
}
