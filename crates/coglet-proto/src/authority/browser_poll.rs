//! Durable extension of the signed browser poll boundary.
use super::*;

/// Longest a signed browser poll may keep revocation fenced without resolving.
pub const BROWSER_POLL_HOLD_SECS: i64 = 60;
/// A physical poll must start with at least this much hold left, so the short
/// check-to-syscall gap cannot realistically straddle expiry (the Authority
/// lock cannot span the poll: the same Authority resolves it from `apply`).
///
/// Residual (bounded, documented): a receiver suspended longer than this margin
/// between the final check and its one nonblocking syscall, or a forward wall
/// clock step across it, can let an ordinary revocation commit first. The
/// physical poll is then one nonblocking read whose outcome is still resolved
/// through the original authenticated hub resolution. Fencing the syscall
/// itself would need the Authority lock held across `apply`, which the same
/// Authority's resolve callback would deadlock on.
pub const BROWSER_POLL_FINAL_MARGIN_SECS: i64 = 10;

impl Authority {
    pub(super) fn initialize_browser_poll(db: &Connection) -> Result<()> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS proto_browser_poll_holds(
            token TEXT NOT NULL, hub TEXT NOT NULL, target TEXT NOT NULL,
            until INTEGER NOT NULL,
            PRIMARY KEY(token,target), UNIQUE(hub,target));
            CREATE TABLE IF NOT EXISTS proto_browser_poll_tokens(token TEXT PRIMARY KEY);",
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
    ) -> Result<i64> {
        // One physical nonblocking poll is short. A hold whose receiver died
        // lapses by wall time, so it cannot block revocation forever; the poll
        // row stays unresolved and still forbids any replay or new cursor.
        // A token names exactly one hold instance for all time: a delayed
        // final check or resolve of a reclaimed hold can never match a later
        // replacement (the primary key denies reuse, live or lapsed).
        tx.execute("INSERT INTO proto_browser_poll_tokens VALUES(?1)", [token])?;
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
        Ok(until)
    }

    /// True only while this exact hold instance (token, hub, both targets and
    /// the `until` stamped at retention) still fences revocation with margin
    /// to spare. A physical poll must call this immediately before its final
    /// syscall: a lapsed, reclaimed, replaced or resolved hold means mutations
    /// may have proceeded, so cached delegations are no longer current.
    pub(super) fn browser_poll_hold_current(
        &self,
        token: &str,
        hub: EndpointId,
        device: EndpointId,
        targets: [(&str, &str); 2],
        until: i64,
    ) -> bool {
        let Ok(state) = self.0.lock() else {
            return false;
        };
        // Also re-read the exact signed delegations: a wall-clock step back
        // must not revive a hold whose lapse already let a revocation commit.
        let rows = targets.iter().all(|(target, signed)| {
            let count = |sql: &str, p: &[&dyn rusqlite::ToSql]| {
                state
                    .db
                    .query_row(sql, p, |r| r.get::<_, i64>(0))
                    .is_ok_and(|n| n == 1)
            };
            let (hub, device) = (hub.to_string(), device.to_string());
            count(
                "SELECT COUNT(*) FROM proto_peers WHERE peer=?1",
                &[&hub],
            ) && count(
                "SELECT COUNT(*) FROM proto_browser_poll_holds WHERE token=?1 AND hub=?2 AND target=?3 AND until=?4",
                &[&token, &hub, target, &until],
            ) && count(
                "SELECT COUNT(*) FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation' AND active=1 AND device=?3 AND signed=?4",
                &[&hub, target, &device, signed],
            )
        });
        rows && Self::browser_poll_margin_left(until)
    }

    /// Cheap pure clock comparison, repeated as the very last step of the final
    /// check so slow reads or signature work cannot consume the margin unseen.
    pub(super) fn browser_poll_margin_left(until: i64) -> bool {
        until.saturating_sub(BROWSER_POLL_FINAL_MARGIN_SECS) > wall_secs()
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

pub(super) fn wall_secs() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(i64::MAX, |d| d.as_secs() as i64);
    #[cfg(test)]
    let now = WALL_FIXED.with(|f| f.get()).unwrap_or(now);
    now
}

#[cfg(test)]
thread_local! {
    pub(super) static WALL_FIXED: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}
