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
    // An observation belongs to one immutable receiver configuration/lifetime.
    // Weak custody must not keep the DeviceHandler or its WAL alive.
    receiver: std::sync::Weak<Inner>,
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
    /// True only after this observation's ORIGINAL receiver has lost every
    /// strong owner. Zero cannot be resurrected by the receiver's weak recovery
    /// tasks. False is not a lease; true is not WAL/service/process retirement:
    /// the embedding must separately drain transport/workers and verify external
    /// service/WAL owners before opening custody in another native receiver.
    /// This read-only lifetime diagnostic never upgrades or replaces the receiver.
    pub fn original_receiver_retired(&self) -> bool {
        self.receiver.strong_count() == 0
    }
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

/// Receiver-created manifest/ABI admission at an exact installed-basis cut.
/// This is NOT build qualification, a state-migration decision, permission to
/// deploy, or a lease on current code/grants. The trusted embedding must retain
/// its original authority/epoch and revalidate before a NEW effect; receipt
/// reconciliation instead authenticates the original operation. No deserializer,
/// public constructor or Clone is provided.
///
/// ```compile_fail
/// use coglet_runtime::{InstalledManifestAdmission, InstalledPatchBasis};
/// use std::collections::BTreeMap;
/// fn forge(basis: InstalledPatchBasis) -> InstalledManifestAdmission {
///     InstalledManifestAdmission { basis, files: BTreeMap::new(), tree: String::new() }
/// }
/// ```
/// ```compile_fail
/// let _: coglet_runtime::InstalledManifestAdmission = serde_json::from_str("{}").unwrap();
/// ```
/// ```compile_fail
/// fn duplicate(w: coglet_runtime::InstalledManifestAdmission) {
///     let _ = w.clone();
/// }
/// ```
#[derive(Debug)]
pub struct InstalledManifestAdmission {
    basis: InstalledPatchBasis,
    files: BTreeMap<String, String>,
    tree: String,
}
impl InstalledManifestAdmission {
    pub fn basis(&self) -> &InstalledPatchBasis {
        &self.basis
    }
    pub fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }
    pub fn tree(&self) -> &str {
        &self.tree
    }
    /// Freshly check this ORIGINAL observation for a NEW effect, without replacing
    /// it or consuming it from an authority/qualification shared by the embedding.
    /// The receiver is selected only by the observation's private weak identity;
    /// a replacement handler, even over identical retained code, cannot repin it.
    ///
    /// Call outside ALL Store writers, Kernel locks and receiver/service locks:
    /// this performs receiver SQL/coordinator/WAL cuts and history authentication.
    /// A successful return is an observation, NOT a lease. The original authority,
    /// deadline, exact generation/base CAS and receiver admission remain required.
    /// Never call this for historical queued/applied receipt reconciliation.
    ///
    /// Sharing in an `Arc` does not make the witness forgeable or retain a handler
    /// between calls. The bounded blocking worker alone upgrades the weak owner;
    /// it retains its capacity permit and owner until actual completion even if
    /// the async waiter is cancelled. The original witness is never refreshed,
    /// including after refusal. No candidate bytes are cloned to enqueue a check.
    pub async fn check_current_for_new_effect(self: &Arc<Self>) -> Result<()> {
        let admission = Arc::clone(self);
        let runtime = tokio::runtime::Handle::current();
        bounded_read(&READERS, move || {
            let inner = admission.basis.receiver.upgrade().ok_or("conflict")?;
            let handler = DeviceHandler { inner };
            let fresh = handler.installed_patch_basis_blocking(
                &runtime,
                &admission.basis.target,
                &admission.basis.reader,
                Some(&admission.files),
            )?;
            if !same_basis(&admission.basis, &fresh) {
                return Err("conflict".into());
            }
            Ok(())
        })
        .await
    }

    /// Compare exact authenticated observations, NOT live receiver currentness.
    /// The weak receiver binding neither keeps the WAL alive nor survives its
    /// owner's retirement. Keeping an obsolete handler alive is not repinning:
    /// the embedding must revoke its original authority epoch on replacement.
    pub fn matches_observation(
        &self,
        basis: &InstalledPatchBasis,
        files: &BTreeMap<String, String>,
    ) -> bool {
        self.basis.receiver.strong_count() > 0
            && same_basis(&self.basis, basis)
            && self.files == *files
    }
}

fn bounded_candidate(files: &BTreeMap<String, String>) -> Result<()> {
    if files.len() > 4096 {
        return Err("resource_exhausted".into());
    }
    let mut total = 0usize;
    for (path, bytes) in files {
        total = total
            .checked_add(path.len())
            .and_then(|n| n.checked_add(bytes.len()))
            .filter(|n| *n <= 2 * MAX_CODE_BYTES)
            .ok_or("resource_exhausted")?;
        if path.len() > 4096 {
            return Err("resource_exhausted".into());
        }
    }
    Ok(())
}

fn same_basis(a: &InstalledPatchBasis, b: &InstalledPatchBasis) -> bool {
    a.receiver.ptr_eq(&b.receiver)
        && a.router == b.router
        && a.device == b.device
        && a.target == b.target
        && a.reader.actor == b.reader.actor
        && a.reader.ticket == b.reader.ticket
        && a.grant_generation == b.grant_generation
        && a.delegation_generation == b.delegation_generation
        && a.files == b.files
        && a.tree == b.tree
        && a.applied_generation == b.applied_generation
        && a.receiver_high_water == b.receiver_high_water
        && a.applied == b.applied
}

impl DeviceHandler {
    /// Admit a complete candidate against this receiver's actual effective guest
    /// grants, catalog and contract profile, within a fresh authenticated basis
    /// cut. The supplied basis must still match EXACTLY, including ABA provenance
    /// and receiver lifetime. manage.patch reader grants are checked separately;
    /// their generation is never mistaken for a guest capability witness.
    ///
    /// Trusted-local in-process only. No guest executes and no code is staged,
    /// reserved or signed. Private-state safety needs a separate protected
    /// decision; a manifest cannot establish arbitrary program compatibility.
    pub async fn admit_installed_patch(
        &self,
        basis: InstalledPatchBasis,
        files: BTreeMap<String, String>,
    ) -> Result<InstalledManifestAdmission> {
        if !basis.receiver.ptr_eq(&Arc::downgrade(&self.inner)) {
            return Err("conflict".into());
        }
        let handler = self.clone();
        let runtime = tokio::runtime::Handle::current();
        bounded_read(&READERS, move || {
            // Bound before code_tree_hash clones the map. Tree hashing rejects
            // invalid filesystem paths; verify_patch_code separately validates
            // decoded code, manifest/grants and ABI in the serialized cut.
            bounded_candidate(&files)?;
            let tree = coglet_proto::manage_patch::code_tree_hash(&files)
                .map_err(|e| e.code().to_owned())?;
            let fresh = handler.installed_patch_basis_blocking(
                &runtime,
                &basis.target,
                &basis.reader,
                Some(&files),
            )?;
            if !same_basis(&basis, &fresh) {
                return Err("conflict".into());
            }
            Ok(InstalledManifestAdmission {
                basis: fresh,
                files,
                tree,
            })
        })
        .await
    }

    /// Fresh admission for a NEW effect; never use this to recover an already
    /// queued/applied operation. Pending custody or a changed basis refuses.
    pub async fn revalidate_installed_patch(
        &self,
        admission: InstalledManifestAdmission,
    ) -> Result<InstalledManifestAdmission> {
        self.admit_installed_patch(admission.basis, admission.files)
            .await
    }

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
            handler.installed_patch_basis_blocking(&runtime, &target, &reader, None)
        })
        .await
    }

    fn installed_patch_basis_blocking(
        &self,
        runtime: &tokio::runtime::Handle,
        target: &str,
        reader: &Scope,
        candidate: Option<&BTreeMap<String, String>>,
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
                if let Some(candidate) = candidate {
                    self.verify_patch_code(target, candidate)
                        .map_err(StoreError::Patch)?;
                }
                gate()?;
                Ok(InstalledPatchBasis {
                    receiver: Arc::downgrade(&self.inner),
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
