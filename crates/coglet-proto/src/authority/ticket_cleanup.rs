//! Trusted-local terminal cleanup, never effect or disclosure authorization.
use super::*;

impl Authority {
    /// Serialize a denied operation's terminal cleanup against exact ticket end.
    /// Lock order is Authority mutex, SQLite IMMEDIATE transaction, then whatever
    /// the callbacks lock (the service), matching the guarded apply path. The
    /// callbacks may only cancel or fail already-admitted work; neither branch
    /// grants execution or receipt disclosure. `ended` runs only when the exact
    /// actor/ticket pair carries a durable end tombstone. The SQL transaction
    /// performs no writes and is dropped (rolled back) after the callback.
    pub fn ticket_terminal_cleanup<T>(
        &self,
        scope: &Scope,
        ended: impl FnOnce() -> std::result::Result<T, String>,
        otherwise: impl FnOnce() -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        let Some(ticket) = scope.ticket.as_deref() else {
            return otherwise();
        };
        if !scope.valid() {
            return otherwise();
        }
        let mut state = self.0.lock().map_err(|_| "unavailable".to_string())?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "unavailable".to_string())?;
        let is_ended: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM proto_ended_tickets WHERE actor=?1 AND ticket=?2)",
                params![scope.actor, ticket],
                |r| r.get(0),
            )
            .map_err(|_| "unavailable".to_string())?;
        let result = if is_ended { ended() } else { otherwise() };
        drop(tx);
        result
    }
}
