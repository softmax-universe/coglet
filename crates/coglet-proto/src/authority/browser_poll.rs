//! Durable extension of the signed browser poll boundary.
use super::*;

/// Longest a signed browser poll may keep revocation fenced without resolving.
pub const BROWSER_POLL_HOLD_SECS: i64 = 60;

impl Authority {
    pub(super) fn initialize_browser_poll(db: &Connection) -> Result<()> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS proto_browser_poll_holds(
            token TEXT NOT NULL, hub TEXT NOT NULL, target TEXT NOT NULL,
            until INTEGER NOT NULL,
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
                         WHEN EXISTS(SELECT 1 FROM proto_browser_poll_holds h WHERE h.until > CAST(strftime('%s','now') AS INTEGER) AND {})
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
        // One physical nonblocking poll is short. A hold whose receiver died
        // lapses by wall time, so it cannot block revocation forever; the poll
        // row stays unresolved and still forbids any replay or new cursor.
        let now = wall_secs();
        // A lapsed hold no longer fences anything (its triggers ignore it) and
        // its late physical writer is denied by `browser_poll_hold_current`;
        // reclaim it so the UNIQUE(hub,target) key cannot deny fresh work.
        tx.execute(
            "DELETE FROM proto_browser_poll_holds WHERE until <= ?1",
            [now],
        )?;
        let until = now.saturating_add(BROWSER_POLL_HOLD_SECS);
        for target in targets {
            tx.execute(
                "INSERT INTO proto_browser_poll_holds VALUES(?1,?2,?3,?4)",
                params![token, hub.to_string(), target, until],
            )?;
        }
        Ok(())
    }

    /// True only while the exact original hold row still fences revocation.
    /// A physical poll must call this immediately before its final syscall: a
    /// lapsed, reclaimed or resolved hold means mutations may have proceeded,
    /// so cached delegations are no longer current.
    pub(super) fn browser_poll_hold_current(&self, token: &str, hub: EndpointId) -> bool {
        let Ok(state) = self.0.lock() else {
            return false;
        };
        state
            .db
            .query_row(
                "SELECT COUNT(*) FROM proto_browser_poll_holds WHERE token=?1 AND hub=?2 AND until>?3",
                params![token, hub.to_string(), wall_secs()],
                |r| r.get::<_, i64>(0),
            )
            .is_ok_and(|n| n == 2)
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

fn wall_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(i64::MAX, |d| d.as_secs() as i64)
}
