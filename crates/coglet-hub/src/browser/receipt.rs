//! Shared immutable receiver-ack custody. Call only inside the caller's writer;
//! validation and the role-specific audit remain in that same transaction.
use super::*;

pub(super) fn ack_table(role: WorkRole) -> &'static str {
    match role {
        WorkRole::Origin => "work_browser_report_acks",
        WorkRole::Executor => "work_browser_assignment_acks",
    }
}

/// False means byte-equivalent historical retry: do not append another audit.
/// Table names come only from WorkRole, never a request or peer value.
pub(super) fn retain_ack(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
    data: &Value,
) -> Result<bool> {
    let table = ack_table(role);
    let previous: Option<String> = tx
        .query_row(
            &format!("SELECT body FROM {table} WHERE request=?1"),
            [request],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = previous {
        return if serde_json::from_str::<Value>(&old)? == *data {
            Ok(false)
        } else {
            Err(Error::Conflict(0))
        };
    }
    let count: i64 = tx.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?;
    if count >= MAX_ITEMS {
        return Err(Error::Full);
    }
    if tx.execute(
        &format!("INSERT INTO {table}(request,body) VALUES(?1,?2)"),
        params![request, serde_json::to_string(data)?],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    Ok(true)
}
