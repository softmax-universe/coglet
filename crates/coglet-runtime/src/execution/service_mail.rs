//! Supervisor-only local mail custody. No guest paths or additional stores.
use super::*;
use crate::mail_routing::CogletMailRouter;
use coglet_types::mail_routing::RouteTarget;

impl RuntimeService {
    /// Mutate supervisor routing metadata in the same WAL as runtime delivery.
    /// The closure is trusted host code, not a guest or external worker API.
    /// A failed closure/commit publishes nothing. No mutable router escapes.
    pub fn update_mail_routing<T>(
        &mut self,
        update: impl FnOnce(&mut CogletMailRouter) -> Result<T>,
    ) -> Result<T> {
        self.require_deliverable()?;
        let mut next = self.state.clone();
        if next.mail_router.is_none() {
            next.mail_router = Some(CogletMailRouter::new(
                next.runtime.manifest["id"]
                    .as_str()
                    .ok_or("missing coglet id")?,
            )?);
        }
        let result = update(next.mail_router.as_mut().unwrap())?;
        next.mail_router.as_ref().unwrap().validate_recovered(
            next.runtime.manifest["id"]
                .as_str()
                .ok_or("missing coglet id")?,
        )?;
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(result)
    }

    /// Immutable committed observation; callers cannot consume outside WAL custody.
    pub fn mail_routing(&self) -> Option<&CogletMailRouter> {
        self.state.mail_router.as_ref()
    }

    /// Atomically acknowledge a worker prefix. Retried stale acknowledgements
    /// cannot consume the next batch, including after reopen or attempt recovery.
    pub fn consume_local(
        &mut self,
        target: &RouteTarget,
        expected_offset: u64,
        count: usize,
    ) -> Result<Vec<coglet_types::Event>> {
        self.update_mail_routing(|router| {
            if router.local_offset(target) != expected_offset {
                return Err("local consumption offset conflict".into());
            }
            router.consume_local(target, count)
        })
    }

    pub(super) fn route_local_mail(
        next: &mut ServiceState,
        ordinal: u64,
        event: &Value,
    ) -> Result<()> {
        let Some(router) = &mut next.mail_router else {
            return Ok(());
        };
        // Only ordinary authenticated ingress can be delegated. Native private
        // leases, timer/inbox wakes and single-owner catalog events stay on the
        // existing execution path and never acquire a second mailbox copy.
        if event["source"] == next.runtime.manifest["id"] {
            return Ok(());
        }
        if coglet_types::mail_routing::is_nondivertible_kind(
            event["kind"].as_str().ok_or("missing event kind")?,
        ) {
            return Ok(());
        }
        let typed = coglet_types::Event::from_cbor(&crate::cbor(event)?)?;
        let (target, _) = router.route_and_destructure_local(typed)?;
        if target == RouteTarget::SelfSupervisor {
            router.consume_local(&target, 1)?;
        } else {
            next.router.retain_ordinals(|n| n != ordinal);
        }
        Ok(())
    }
}
