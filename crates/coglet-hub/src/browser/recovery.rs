//! Fail-closed installed lifetime retirement in the original Store transaction.
//! No receiver event, native operation, retry, consent or provider output is made.
use super::*;

pub(crate) fn retire_browser_local_in(
    tx: &Transaction<'_>,
    owner: &str,
    executor: &str,
    household: &str,
) -> Result<()> {
    let pairs: Vec<(String, String)> = {
        let mut q = tx.prepare("SELECT origin,executor FROM work_browser_local_pairs")?;
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    for (o, e) in pairs {
        let origin = load_link(tx, &o)?;
        let peer = load_link(tx, &e)?;
        if origin.owner != owner || origin.executor != executor || origin.household != household {
            continue;
        }
        if peer.owner != owner
            || peer.executor != executor
            || peer.household != household
            || origin.role != WorkRole::Origin
            || peer.role != WorkRole::Executor
        {
            return Err(Error::Denied);
        }
        for (role, link) in [(WorkRole::Origin, o), (WorkRole::Executor, e)] {
            let requests: Vec<String> = {
                let mut q =
                    tx.prepare("SELECT request FROM work_router_items WHERE role=?1 AND link=?2")?;
                q.query_map(params![role.as_str(), link], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for request in requests {
                let item = load_item(tx, role, &request)?.ok_or(Error::Denied)?;
                // Retained success is history, never a continuing disclosure
                // lease. Preserve it byte-for-byte but fence further publication.
                if tx.execute(
                    "UPDATE work_router_items SET cancel=1 WHERE role=?1 AND request=?2",
                    params![role.as_str(), request],
                )? != 1
                {
                    return Err(Error::Unavailable);
                }
                if item.terminal.is_none() {
                    // Startup has no recovered monotonic mapping. Do not infer a
                    // deadline from wall time, or claim an effect did not occur.
                    let report =
                        failed_report(&skeleton(&item)?, "unavailable", "work interrupted", true)?;
                    set_terminal(tx, role, &request, &report, false)?;
                }
            }
        }
    }
    Ok(())
}
