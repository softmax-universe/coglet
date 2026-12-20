//! Adversarial native installed controls. Every case owns one original live
//! evaluation/clock; no replacement authority, rearm, or retry-to-green.
#![allow(clippy::too_many_arguments)]
use super::*;
use coglet_hub::build::operator::OperatorAuthority;
use serde_json::Value;
use std::sync::atomic::AtomicU64;

#[derive(Clone)]
pub(super) struct Control {
    pub boot_changed: Arc<std::sync::atomic::AtomicBool>,
    pub mode: u8,
    pub clock: Arc<AtomicU64>,
    epoch: Arc<AuthorityEpoch>,
}
impl Control {
    pub fn new(epoch: Arc<AuthorityEpoch>) -> Self {
        Self {
            boot_changed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            mode: 0,
            clock: Arc::new(AtomicU64::new(100)),
            epoch,
        }
    }
    async fn revoke(&self, k: &Kernel) {
        k.revoke_optimizer_authority(self.epoch.clone())
            .await
            .unwrap();
    }
    pub async fn before_propose(
        &self,
        k: &Kernel,
        root: &Path,
        handler: &DeviceHandler,
        reader: &Scope,
        basis: &coglet_runtime::InstalledPatchBasis,
        authority: &Arc<OperatorAuthority>,
        caller: &PromotionCaller,
        proposal: &Value,
    ) -> bool {
        if !matches!(self.mode, 1 | 2) {
            return false;
        }
        if self.mode == 2 {
            self.revoke(k).await;
        }
        refused(
            k.promotion_request(
                caller.clone(),
                wire::encode(proposal).unwrap(),
                authority.clone(),
            )
            .await,
        );
        unchanged(root, handler, reader, basis).await;
        true
    }
    pub async fn before_promote(
        &self,
        k: &Kernel,
        root: &Path,
        handler: &DeviceHandler,
        reader: &Scope,
        basis: &coglet_runtime::InstalledPatchBasis,
        operator: &Operator,
        peer: &tokio::net::UnixStream,
        authority: &Arc<OperatorAuthority>,
        caller: &PromotionCaller,
        promote: &Value,
    ) -> bool {
        if self.mode != 3 {
            return false;
        }
        // Acquire receiver basis while live, then revoke before the independent
        // promote call. A basis is not consent or a refresh of the authority.
        let installed = operator.installed_basis(peer, handler).await.unwrap();
        self.revoke(k).await;
        refused(
            k.promotion_request_installed(
                caller.clone(),
                wire::encode(promote).unwrap(),
                installed,
                authority.clone(),
            )
            .await,
        );
        unchanged(root, handler, reader, basis).await;
        true
    }
    pub async fn before_dispatch(
        &self,
        k: &Kernel,
        root: &Path,
        handler: &DeviceHandler,
        reader: &Scope,
        basis: &coglet_runtime::InstalledPatchBasis,
        authority: &Arc<OperatorAuthority>,
        sign: &SignRequest,
        session: &coglet_proto::transport::Session,
        signer: Arc<InstalledBoundary>,
    ) -> bool {
        if !(4..=9).contains(&self.mode) {
            return false;
        }
        if self.mode == 4 {
            self.revoke(k).await;
        }
        if self.mode == 8 {
            self.boot_changed.store(true, Ordering::SeqCst);
        }
        if self.mode == 5 {
            self.clock.store(900, Ordering::SeqCst);
            // BOTH qualifications were issued before the consent attached.
            // Exercise their signing entry directly, not only dispatch's gate.
            for candidate in [&signer.candidate, &signer.spare] {
                let candidate = candidate.lock().unwrap().take().unwrap();
                let calls = candidate.signing_invocations();
                assert!(
                    candidate
                        .sign_reserved_installed_and_retain(
                            &mut signer.store.lock().unwrap(),
                            &signer.sign,
                            &signer.delegation,
                            &signer.key,
                            &signer.authority,
                            || Some(super::super::NOW),
                        )
                        .is_err()
                );
                assert_eq!(calls.count(), 0, "expired preissued qualification");
            }
        }
        let result = k
            .dispatch_promotion(
                basis.target(),
                &sign.operation_id,
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await;
        assert!(
            result.is_err() || result.as_ref().unwrap()["ok"] == false,
            "mode {}: {result:?}",
            self.mode
        );
        if self.mode == 7 {
            assert_eq!(
                self.clock.load(Ordering::SeqCst),
                900,
                "actual-key barrier reached"
            );
        }
        if self.mode == 9 {
            assert!(
                self.boot_changed.load(Ordering::SeqCst),
                "actual-key boot barrier reached"
            );
        }
        let expected = usize::from(matches!(self.mode, 6 | 7 | 9));
        assert_eq!(
            signer.calls.load(Ordering::SeqCst),
            expected,
            "mode {}",
            self.mode
        );
        assert_eq!(
            signer.key_calls.count(),
            0,
            "no R3 issuer or router key invocation"
        );
        unchanged(root, handler, reader, basis).await;
        assert!(
            Store::open(root.join("kernel.db"))
                .unwrap()
                .build_artifact(sign.uid, &sign.operation_id)
                .unwrap()
                .is_none()
        );
        eprintln!(
            "approval control mode={} callback_entries={} key_invocations=0 retained_artifacts=0",
            self.mode, expected
        );
        true
    }
}
fn refused(result: coglet_hub::Result<Vec<u8>>) {
    if let Ok(raw) = result {
        let v = wire::decode(&raw).unwrap();
        assert_eq!(v["ok"], false, "{v}");
    }
}
pub(super) async fn unchanged(
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    basis: &coglet_runtime::InstalledPatchBasis,
) {
    let current = handler
        .installed_patch_basis(basis.target(), reader)
        .await
        .unwrap();
    assert_eq!(current.applied(), basis.applied());
    assert_eq!(current.files(), basis.files());
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let count: i64 = db.query_row("SELECT count(*) FROM build_artifacts a JOIN promotion_signing_reservations r ON a.id=r.operation_id", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 0);
}
#[allow(dead_code)]
pub async fn exercise(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
    mode: u8,
) {
    let mut prepared = prepare_control(
        k,
        root,
        fixture,
        uid,
        handler,
        executor,
        session,
        false,
        None,
        0,
        None,
        matches!(mode, 5 | 7),
        mode,
    )
    .await;
    prepared.approval_control.mode = mode;
    let held = activate_control(
        k, root, fixture, uid, handler, executor, session, false, None, 0, prepared,
    )
    .await;
    if mode == 26 {
        let held = held.expect("Factory completion must reach installed activation");
        assert_eq!(held.applied["code"]["scope"]["ticket"], "f1".repeat(16));
        assert_eq!(held.applied["receipt"]["state"], "applied");
    } else {
        assert!(held.is_none(), "negative control must refuse activation");
    }
}
