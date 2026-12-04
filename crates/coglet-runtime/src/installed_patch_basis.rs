//! Trusted-local in-process observation, not an extension of policy-local/1.
use super::*;
use coglet_proto::authority::patches::{BasisReader, StoreError};

// The permit belongs to the blocking executor, not its cancellable async waiter.
static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

async fn bounded_read<T: Send + 'static>(
    limit: &'static tokio::sync::Semaphore,
    read: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let permit = limit.try_acquire().map_err(|_| "resource_exhausted")?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        read()
    })
    .await
    .map_err(|_| "unavailable".to_owned())?
}

/// Receiver-created immutable observation of installed code and original applied
/// provenance. No deserializer or public constructor: caller JSON is not evidence.
/// This snapshot is not dispatch authority, a generation reservation, an output
/// lease, or installed-R3 qualification. It may become stale immediately.
#[derive(Debug)]
pub struct InstalledPatchBasis {
    router: String,
    device: String,
    target: String,
    reader: Scope,
    grant_generation: u64,
    delegation_generation: u64,
    files: BTreeMap<String, String>,
    tree: String,
    applied_generation: u64,
    receiver_high_water: u64,
    applied: Value,
}
impl InstalledPatchBasis {
    pub fn router(&self) -> &str {
        &self.router
    }
    pub fn device(&self) -> &str {
        &self.device
    }
    pub fn target(&self) -> &str {
        &self.target
    }
    pub fn reader(&self) -> &Scope {
        &self.reader
    }
    pub fn grant_generation(&self) -> u64 {
        self.grant_generation
    }
    pub fn delegation_generation(&self) -> u64 {
        self.delegation_generation
    }
    pub fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }
    pub fn tree(&self) -> &str {
        &self.tree
    }
    pub fn applied_generation(&self) -> u64 {
        self.applied_generation
    }
    /// Witnessed SQL floor, NOT the router's independently burned allocator.
    pub fn receiver_high_water(&self) -> u64 {
        self.receiver_high_water
    }
    pub fn applied(&self) -> &Value {
        &self.applied
    }
    /// A new allocation must exceed this floor AND every router-burned value.
    pub fn generation_floor(&self) -> u64 {
        self.applied_generation.max(self.receiver_high_water)
    }
}

impl DeviceHandler {
    /// Observe a basis for a future installed filesystem patch. Trusted embedding
    /// API only: the caller must authenticate its local operator and reader scope.
    /// Supplying an actor/ticket does not authenticate a remote caller. This API is
    /// deliberately NOT exposed on any hub or policy-local socket and never reads
    /// the preinstall staging row as live code. Separate-process integration still
    /// requires a reviewed bounded transport; the 64 KiB local contract is unchanged.
    pub async fn installed_patch_basis(
        &self,
        target: &str,
        reader: &Scope,
    ) -> Result<InstalledPatchBasis> {
        let handler = self.clone();
        let target = target.to_owned();
        let reader = reader.clone();
        let runtime = tokio::runtime::Handle::current();
        bounded_read(&READERS, move || {
            handler.installed_patch_basis_blocking(&runtime, &target, &reader)
        })
        .await
    }

    fn installed_patch_basis_blocking(
        &self,
        runtime: &tokio::runtime::Handle,
        target: &str,
        reader: &Scope,
    ) -> Result<InstalledPatchBasis> {
        let pin = self.pin(target)?;
        let pins = coglet_proto::authority::patches::PatchPins {
            hub: self.inner.config.hub,
            device: self.inner.config.device,
            grant_generation: pin.grant_generation,
            delegation_generation: pin.delegation_generation,
        };
        // One monotonic domain across BOTH writer cuts, including the final
        // post-callback samples and the potentially long authentication gap.
        let last = std::cell::Cell::new(None);
        let clock = || {
            let now = (self.inner.clock)()?;
            if last.get().is_some_and(|prior| now < prior) {
                return None;
            }
            last.set(Some(now));
            Some(now)
        };
        let context = BasisReader {
            peer: pins.hub,
            target,
            scope: reader,
        };
        // Authenticate every original artifact outside the SQL writer. The final
        // serialized pass checks exact history equality, not just tree equality.
        let (service, history) = self
            .inner
            .patches
            .with_installed_basis(context, &pins, clock, |_, gate, _verify| {
                let root = self
                    .original_setup(target)
                    .map_err(|_| StoreError::Storage)?
                    .ok_or(StoreError::Conflict)?;
                let service = self
                    .open_service(target, &root)
                    .map_err(|_| StoreError::Storage)?;
                let history = {
                    let locked = service.lock().map_err(|_| StoreError::Storage)?;
                    if locked.code_pending() {
                        return Err(StoreError::Conflict);
                    }
                    let history = locked
                        .managed_code_history()
                        .map_err(|_| StoreError::Storage)?;
                    gate()?;
                    history
                };
                Ok((service, history))
            })
            .map_err(manage_patch_receiver::store_text)?;
        let setup = runtime.block_on(self.authenticate_code_history(target, &history))?;
        self.inner
            .patches
            .with_installed_basis(context, &pins, clock, |high, gate, verify| {
                let locked = service.lock().map_err(|_| StoreError::Storage)?;
                if locked.code_pending()
                    || locked
                        .managed_code_history()
                        .map_err(|_| StoreError::Storage)?
                        != history
                {
                    return Err(StoreError::Conflict);
                }
                if locked
                    .managed_identity()
                    .and_then(|i| i.pointer("/delegation/statement/generation"))
                    .and_then(Value::as_u64)
                    != Some(pins.delegation_generation)
                {
                    return Err(StoreError::Authority(
                        coglet_proto::authority::AuthorityError::PermissionDenied,
                    ));
                }
                locked
                    .managed_verify_code(&setup)
                    .map_err(|_| StoreError::Storage)?;
                let (files, tree, generation) = locked
                    .managed_patch_basis()
                    .map_err(|_| StoreError::Storage)?;
                let applied = locked
                    .policy_attest_applied(target, generation, &tree)
                    .map_err(|_| StoreError::Storage)?;
                verify(&applied)?;
                if applied["router"] != pins.hub.to_string()
                    || applied["code"]["patch"].is_null()
                    || applied["executable_sha256"]
                        != digest(
                            &hex::decode(files.get("bin/step.wasm").ok_or(StoreError::Storage)?)
                                .map_err(|_| StoreError::Storage)?,
                        )
                {
                    return Err(StoreError::Conflict);
                }
                gate()?;
                Ok(InstalledPatchBasis {
                    router: pins.hub.to_string(),
                    device: pins.device.to_string(),
                    target: target.to_owned(),
                    reader: reader.clone(),
                    grant_generation: pins.grant_generation,
                    delegation_generation: pins.delegation_generation,
                    files,
                    tree,
                    applied_generation: generation,
                    receiver_high_water: high,
                    applied,
                })
            })
            .map_err(manage_patch_receiver::store_text)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn installed_basis_dropped_waiter_retains_blocking_capacity() {
        static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        let task = tokio::spawn(bounded_read(&LIMIT, move || {
            let _ = started.send(());
            held.recv().unwrap();
            Ok(())
        }));
        tokio::time::timeout(std::time::Duration::from_secs(5), ready)
            .await
            .unwrap()
            .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(LIMIT.available_permits(), 0);
        assert_eq!(
            bounded_read(&LIMIT, || Ok(())).await.unwrap_err(),
            "resource_exhausted"
        );
        release.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while LIMIT.available_permits() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        bounded_read(&LIMIT, || Ok(())).await.unwrap();
    }
}
