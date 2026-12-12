//! Browser-specific current execution-delegation fence, NOT private consent.
use super::*;
#[cfg(test)]
#[path = "browser_boundary_tests.rs"]
mod tests;
impl Authority {
    /// Hold both exact owner/executor signed execution delegations in ONE SQL
    /// writer transaction through one final nonblocking syscall. This grants no
    /// peer/actor operation, browser execution or provider disclosure: the caller
    /// must independently hold those original request-scoped runtime guards.
    /// No Authority methods may be called from `apply` or its recheck callback.
    pub fn browser_delegation_boundary<T>(
        &self,
        hub: EndpointId,
        device: EndpointId,
        targets: [(&str, u64); 2],
        clock: impl Fn() -> Option<u64>,
        apply: impl FnOnce(
            &dyn Fn() -> std::result::Result<u64, String>,
        ) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        self.browser_poll_boundary(hub, device, targets, clock, None, apply)
    }

    pub fn browser_poll_boundary<T>(
        &self,
        hub: EndpointId,
        device: EndpointId,
        targets: [(&str, u64); 2],
        clock: impl Fn() -> Option<u64>,
        hold: Option<&str>,
        apply: impl FnOnce(
            &dyn Fn() -> std::result::Result<u64, String>,
        ) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        let deny = || "permission_denied".to_owned();
        let mut state = self.0.lock().map_err(|_| deny())?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| deny())?;
        let enrolled: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
                [hub.to_string()],
                |r| r.get(0),
            )
            .map_err(|_| deny())?;
        if !enrolled
            || targets
                .iter()
                .any(|(t, _)| !valid("coglet-id", &serde_json::json!(t)))
        {
            return Err(deny());
        }
        let mut signed = Vec::new();
        for (target, generation) in targets {
            let raw: Option<String> = tx.query_row(
                "SELECT signed FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation' AND active=1 AND device=?3",
                params![hub.to_string(),target,device.to_string()], |r|r.get(0)).optional().map_err(|_| deny())?;
            let raw = raw.ok_or_else(deny)?;
            let value: serde_json::Value = serde_json::from_str(&raw).map_err(|_| deny())?;
            signed.push((target, generation, value, raw));
        }
        let first = clock().ok_or_else(deny)?;
        let retained = std::cell::Cell::new(None::<i64>);
        let recheck = || {
            // Database custody first, trusted clock and signatures LAST: a wait
            // for the Authority mutex must not age the freshly sampled expiry.
            if let (Some(token), Some(until)) = (hold, retained.get())
                && !self.browser_poll_hold_current(
                    token,
                    hub,
                    device,
                    [0, 1].map(|i| (signed[i].0, signed[i].3.as_str())),
                    until,
                )
            {
                return Err(deny());
            }
            let now = clock().ok_or_else(deny)?;
            if now < first {
                return Err(deny());
            }
            for (target, generation, value, _) in &signed {
                let (current, methods) =
                    delegation::verified_methods(hub, device, target, value, || Some(now))
                        .map_err(|_| deny())?;
                if current != *generation || !methods.iter().any(|m| m == "hub.start") {
                    return Err(deny());
                }
            }
            // Signature checking takes time: sample again and require both
            // delegations to outlive the sample taken just before success.
            let end = clock().ok_or_else(deny)?;
            if end < now
                || signed.iter().any(|(_, _, v, _)| {
                    !v["statement"]["expires"].as_u64().is_some_and(|e| end < e)
                })
            {
                return Err(deny());
            }
            if retained
                .get()
                .is_some_and(|until| !Self::browser_poll_margin_left(until))
            {
                return Err(deny());
            }
            Ok(end)
        };
        recheck()?;
        if let Some(token) = hold {
            let until =
                Self::retain_browser_poll_in(&tx, token, hub, targets.map(|(target, _)| target))
                    .map_err(|_| deny())?;
            tx.commit().map_err(|_| deny())?;
            retained.set(Some(until));
            drop(state);
            return apply(&recheck);
        }
        let result = apply(&recheck);
        // Read-only authority transaction. Its writer fence is held until after
        // apply returns, including on error/Pending; never retained for readiness.
        drop(tx);
        result
    }
}
