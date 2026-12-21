//! Opt-in dynamic coglet spawn policy & pending `coglet.provision` drain loop (ADR-0054).
use super::{PeerIdentity, Service, SpawnPolicy};
use crate::{Error, Result};

impl Service {
    /// Opt-in router-side spawn policy enabling live `coglet.register` and
    /// `coglet.provision` over `operator.sock` (ADR-0054).
    pub fn with_dynamic_spawns(mut self, policy: SpawnPolicy) -> Result<Self> {
        if self.provisioning.is_none() {
            return Err(Error::Invalid);
        }
        policy.validate()?;
        self.dynamic_spawns = Some(policy);
        Ok(self)
    }

    pub fn with_optional_dynamic_spawns(self, policy: Option<SpawnPolicy>) -> Result<Self> {
        match policy {
            Some(p) => self.with_dynamic_spawns(p),
            None => Ok(self),
        }
    }

    pub(super) async fn drain_pending_provisions(&self) {
        let (Some(p), Some(policy)) = (&self.provisioning, &self.dynamic_spawns) else {
            return;
        };
        let Ok(pending) = self.kernel.provision_pending(p.uid).await else {
            return;
        };
        for request in pending {
            let _execution = self.execution.lock().await;
            let id = request.value()["operation_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let sessions = match self.sessions.lock() {
                Ok(s) => s.iter().map(|(k, (_, v))| (k.clone(), v.clone())).collect(),
                Err(_) => return,
            };
            let peer = PeerIdentity {
                uid: p.uid,
                gid: None,
                pid: None,
            };
            let outcome = self
                .kernel
                .provision_pass(peer, request.clone(), p.clone(), policy.clone(), sessions)
                .await;
            let outcome = match outcome {
                Ok(response) => Ok(response),
                Err(error) => {
                    self.kernel
                        .finish_provision_error(p.uid, request, error)
                        .await
                }
            };
            if let Ok(response) = outcome
                && let Ok(mut observers) = self.observers.lock()
            {
                if let Some(sender) = observers.get(&id) {
                    sender.send_replace(response.clone());
                }
                if response["receipt"]["state"] != "queued" {
                    observers.remove(&id);
                }
            }
        }
    }
}
