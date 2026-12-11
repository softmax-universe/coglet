//! Exact administrator-pinned multi-origin selection; no wire-derived witnesses.
use super::*;
impl Store {
    pub fn work_router_pinned_witness_for(
        &self,
        role: WorkRole,
        coglet: &str,
        (origin, local, remote): (&str, &str, &str),
    ) -> Result<Witness> {
        let mut st = self.db.prepare(
            "SELECT body FROM work_router_links WHERE role=?1 AND active=1 \
             AND json_extract(body,'$.origin')=?2 AND json_extract(body,'$.local_router')=?3 \
             AND json_extract(body,'$.remote_router')=?4 AND json_extract(body,'$.witness.target')=?5",
        )?;
        let bodies = st
            .query_map(params![role.as_str(), origin, local, remote, coglet], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let [body] = bodies.as_slice() else {
            return Err(Error::Denied);
        };
        let link: WorkLink = serde_json::from_str(body)?;
        if link.private.is_some() || link.witness.target != coglet {
            return Err(Error::Denied);
        }
        link.witness.witness()
    }
    pub fn work_executor_next_delivery_for_peer(
        &self,
        coglet: &str,
        skip: &std::collections::BTreeSet<String>,
        remote: Option<&str>,
    ) -> Result<Option<String>> {
        let Some(remote) = remote else {
            return self.work_adapter_next_delivery(WorkRole::Executor, "", coglet, skip);
        };
        let mut st = self.db.prepare(
            "SELECT i.request FROM work_router_items i JOIN work_router_links l ON l.link=i.link \
             WHERE i.role='executor' AND i.state='claimed' AND l.executor=?1 AND l.active=1 \
             AND json_extract(l.body,'$.remote_router')=?2 ORDER BY i.request",
        )?;
        let all = st
            .query_map(params![coglet, remote], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(all.into_iter().find(|r| !skip.contains(r)))
    }
}
