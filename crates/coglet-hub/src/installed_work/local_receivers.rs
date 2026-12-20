//! Trusted-local inputs for the existing Store-owning lifecycle, never JSON.
use super::*;
use crate::memory_boundary::{SourceBinding, receiver_publication::SoleStoreLocalFactory};
use coglet_runtime::{
    PublicationSource,
    router_service::{LocalCollaboratorFactory, OriginalDatabase},
};

pub(super) struct Inputs {
    databases: Option<Vec<OriginalDatabase>>,
    bindings: Vec<(PublicationSource, SourceBinding)>,
}
impl Inputs {
    fn prepare(
        &mut self,
        store: Arc<Mutex<Store>>,
    ) -> Result<Arc<dyn LocalCollaboratorFactory>, String> {
        let databases = self
            .databases
            .take()
            .ok_or("Work receiver inputs already consumed")?;
        let bindings = std::mem::take(&mut self.bindings);
        Ok(Arc::new(SoleStoreLocalFactory::new(
            store,
            bindings,
            Arc::new(unix),
            databases,
        )?))
    }
}

impl Host {
    /// Product-owned reviewed inputs only. This grants neither private input nor
    /// enrollment/serving authority. Default construction installs no collaborator.
    pub fn with_local_receivers(
        databases: Vec<OriginalDatabase>,
        bindings: Vec<(PublicationSource, SourceBinding)>,
    ) -> Self {
        Self {
            prepared: Mutex::new(None),
            receivers: Mutex::new(Some(Inputs {
                databases: Some(databases),
                bindings,
            })),
        }
    }

    pub(super) fn prepare_local_receivers(
        &self,
    ) -> Result<Option<Arc<dyn LocalCollaboratorFactory>>, String> {
        let mut inputs = self
            .receivers
            .lock()
            .map_err(|_| "Work receiver owner poisoned")?;
        let Some(inputs) = inputs.as_mut() else {
            return Ok(None);
        };
        let prepared = self.prepared.lock().map_err(|_| "Work owner poisoned")?;
        let prepared = prepared.as_ref().ok_or("Work owner not configured")?;
        // Capture the actual shared Store prepared by entry_authorities. Do not
        // open another Store, manufacture a witness, or deserialize private pins.
        inputs.prepare(prepared.store.clone()).map(Some)
    }
}

#[cfg(test)]
mod tests;
