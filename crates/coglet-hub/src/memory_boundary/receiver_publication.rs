//! Explicit trusted-local receiver composition. No default activation or RPC.
use super::{Purpose, SourceBinding, Witness, clock, dependencies, observe};
use crate::Store;
use coglet_proto::authority::{Authority, Grant};
use coglet_runtime::Result;
pub use coglet_runtime::{
    PublicationSource, ReceiverPublicationApply, ReceiverPublicationAuthority,
    ReceiverPublicationRequest,
};
use rusqlite::TransactionBehavior;
use std::{
    cell::Cell,
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

fn denied() -> String {
    "permission_denied".into()
}

/// Uses the existing sole Store, never an independently provisioned entry provider.
/// Mappings are immutable reviewed contribution stamps, NOT caller provenance.
/// Callbacks must not await, call guests/RPC, or reenter Store/Authority.
pub struct StoreReceiverPublicationAuthority {
    store: Arc<Mutex<Store>>,
    bindings: BTreeMap<PublicationSource, SourceBinding>,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    failed: AtomicBool,
}
impl StoreReceiverPublicationAuthority {
    pub fn new(
        store: Arc<Mutex<Store>>,
        bindings: impl IntoIterator<Item = (PublicationSource, SourceBinding)>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self> {
        let mut reviewed = BTreeMap::new();
        for (stamp, binding) in bindings {
            binding.validate().map_err(|_| denied())?;
            if stamp.0.is_empty()
                || stamp.1.is_empty()
                || reviewed.len() >= 4096
                || reviewed.insert(stamp, binding).is_some()
            {
                return Err(denied());
            }
        }
        Ok(Self {
            store,
            bindings: reviewed,
            clock,
            failed: AtomicBool::new(false),
        })
    }
}
/// Trusted-local sole-Store factory; no serialized selector or second Store.
#[cfg(feature = "installed-work-host")]
pub struct SoleStoreLocalFactory(coglet_runtime::router_service::OriginalDatabaseFactory);
#[cfg(feature = "installed-work-host")]
impl SoleStoreLocalFactory {
    pub fn new(
        store: Arc<Mutex<Store>>,
        bindings: impl IntoIterator<Item = (PublicationSource, SourceBinding)>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        databases: Vec<coglet_runtime::router_service::OriginalDatabase>,
    ) -> Result<Self> {
        let publication = Arc::new(StoreReceiverPublicationAuthority::new(
            store, bindings, clock,
        )?);
        Ok(Self(
            coglet_runtime::router_service::OriginalDatabaseFactory::new(databases, publication)?,
        ))
    }
}
#[cfg(feature = "installed-work-host")]
impl coglet_runtime::router_service::LocalCollaboratorFactory for SoleStoreLocalFactory {
    fn prepare(
        &self,
        config: &coglet_runtime::DeviceConfig,
        authority: &Authority,
    ) -> Result<coglet_runtime::router_service::ReceiverCollaborators> {
        coglet_runtime::router_service::LocalCollaboratorFactory::prepare(
            &self.0, config, authority,
        )
    }
}

impl ReceiverPublicationAuthority for StoreReceiverPublicationAuthority {
    fn with_current(
        &self,
        r: &ReceiverPublicationRequest<'_>,
        apply: &mut ReceiverPublicationApply<'_>,
    ) -> Result<()> {
        if self.failed.load(Ordering::Acquire)
            || r.request["method"].as_str() != Some(r.method)
            || r.request["target"].as_str() != Some(r.target)
            || !matches!(
                r.method,
                "manage.read" | "manage.step" | "manage.tail_log" | "hub.status" | "hub.receipt"
            )
            || (r.method == "hub.receipt") != r.original_method.is_some()
            || r.original_method.is_some_and(|m| {
                !matches!(
                    m,
                    "hub.install"
                        | "hub.start"
                        | "hub.stop"
                        | "manage.step"
                        | "manage.write"
                        | "manage.patch"
                        | "hub.inbox"
                        | "manage.pause"
                        | "hub.cancel"
                        | "hub.actions"
                )
            })
        {
            return Err(denied());
        }
        let mut store = self.store.lock().map_err(|_| denied())?;
        // Serialize even the sticky check: a prior caller may have failed its
        // clock write while this caller was waiting for the Store mutex.
        if self.failed.load(Ordering::Acquire) {
            return Err(denied());
        }
        // Commit the sampled high-water BEFORE any physical publication. The
        // next transaction revalidates everything; this is not a permission gap.
        let now = {
            let tx = store
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| denied())?;
            let now = clock(&tx, (self.clock)()).map_err(|_| denied())?;
            tx.commit().map_err(|_| denied())?;
            now
        };
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| denied())?;
        clock(&tx, Some(now)).map_err(|_| denied())?;
        let grant = |method: &str| Grant {
            method: method.into(),
            target: Some(r.target.into()),
            expires: 0,
            generation: r.grant_generation,
        };
        let primary = grant(r.original_method.unwrap_or(r.method));
        let window = Authority::authorize_runtime_window_in(
            &tx,
            r.hub,
            r.device,
            r.target,
            r.scope,
            &primary,
            r.delegation_generation,
            Some(now),
        )
        .map_err(|_| denied())?;
        let lookup = grant(r.method);
        let receipt_window = if r.original_method.is_some() {
            Some(
                Authority::authorize_runtime_window_in(
                    &tx,
                    r.hub,
                    r.device,
                    r.target,
                    r.scope,
                    &lookup,
                    r.delegation_generation,
                    Some(now),
                )
                .map_err(|_| denied())?,
            )
        } else {
            None
        };
        let witness = Witness {
            hub: r.hub,
            device: r.device,
            target: r.target.into(),
            scope: r.scope.clone(),
            grant: primary,
            delegation_generation: r.delegation_generation,
        };
        // Empty ordinary classifications still require receiver Authority. Only
        // a genuinely empty Store dependency union omits audience checks.
        let deps = dependencies(&tx, r.target).map_err(|_| denied())?;
        let observation = if deps.is_empty() {
            None
        } else {
            Some(observe(&tx, &witness, &Purpose::Query, Some(now), &[]).map_err(|_| denied())?)
        };
        let high = Cell::new(now);
        let checked = Cell::new(false);
        let result = apply(&|sources| {
            let sample = (self.clock)().ok_or_else(denied)?;
            let previous = high.get();
            high.set(previous.max(sample));
            if sample < previous {
                return Err(denied());
            }
            window.check_at(Some(sample)).map_err(|_| denied())?;
            if let Some(w) = &receipt_window {
                w.check_at(Some(sample)).map_err(|_| denied())?;
            }
            if let Some(o) = &observation
                && o.grants.iter().any(|g| sample >= g.expires_unix_s)
            {
                return Err(denied());
            }
            if sources.len() > 4096 {
                return Err(denied());
            }
            for source in sources {
                let binding = self.bindings.get(source).ok_or_else(denied)?;
                if observation
                    .as_ref()
                    .is_none_or(|o| !o.dependencies.contains(binding))
                {
                    return Err(denied());
                }
            }
            checked.set(true);
            Ok(())
        });
        // Fresh SQL-free samples, including Pending/FIN and failed checks, must
        // survive rollback/reopen. This commit is ONLY clock custody, never a
        // post-poll admission decision. A failure poisons all subsequent polls;
        // preserve the callback result because accepted bytes cannot be recalled.
        if clock(&tx, Some(high.get())).is_err() || tx.commit().is_err() {
            self.failed.store(true, Ordering::Release);
        }
        result?;
        if !checked.get() {
            return Err(denied());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::AccessGrant;
    use super::*;
    use coglet_proto::{authority::Scope, signing};
    use iroh::{EndpointId, SecretKey};
    use rusqlite::{Connection, params};
    use serde_json::{Value, json};
    use std::sync::atomic::AtomicU64;

    struct Fixture {
        root: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        adapter: StoreReceiverPublicationAuthority,
        now: Arc<AtomicU64>,
        hub: EndpointId,
        device: EndpointId,
        target: String,
        scope: Scope,
        access: AccessGrant,
        stamp: PublicationSource,
    }
    impl Fixture {
        fn new(private: bool) -> Self {
            let root = tempfile::tempdir().unwrap();
            let store = Store::open(root.path().join("store.db")).unwrap();
            let _authority = Authority::open(root.path().join("store.db")).unwrap();
            let owner = SecretKey::from_bytes(&[1; 32]);
            let hub = SecretKey::from_bytes(&[2; 32]).public();
            let device = SecretKey::from_bytes(&[3; 32]).public();
            let target = format!("coglet:{}", owner.public());
            let scope = Scope {
                actor: format!("hub:{hub}"),
                ticket: Some("ab".repeat(16)),
            };
            let methods = [
                "manage.read",
                "manage.step",
                "hub.receipt",
                "hub.status",
                "manage.tail_log",
                "hub.install",
                "hub.start",
                "hub.stop",
                "manage.write",
                "manage.patch",
                "hub.inbox",
                "manage.pause",
                "hub.cancel",
                "hub.actions",
            ];
            store
                .db
                .execute("INSERT INTO proto_peers VALUES(?1)", [hub.to_string()])
                .unwrap();
            for method in methods {
                store
                    .db
                    .execute(
                        "INSERT INTO proto_grants VALUES(?1,?2,?3,'100','7')",
                        params![hub.to_string(), method, target],
                    )
                    .unwrap();
                store
                    .db
                    .execute(
                        "INSERT INTO proto_scopes VALUES(?1,?2,?3,?4,?5,'100','7')",
                        params![hub.to_string(), scope.actor, scope.ticket, method, target],
                    )
                    .unwrap();
            }
            let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":13,"expires":100,"methods":methods});
            let signature = owner.sign(&signing::preimage("delegation", &statement).unwrap());
            let signed = json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(signature.to_bytes())});
            store
                .db
                .execute(
                    "INSERT INTO proto_delegations VALUES(?1,?2,'delegation',?3,'13',?4,1)",
                    params![
                        hub.to_string(),
                        target,
                        device.to_string(),
                        signed.to_string()
                    ],
                )
                .unwrap();
            let access = AccessGrant {
                source: SourceBinding {
                    source: "memory-source".into(),
                    target: target.clone(),
                    owner: "owner".into(),
                    scope: "household".into(),
                    generation: 5,
                },
                actor: scope.actor.clone(),
                purpose: Purpose::Query,
                generation: 1,
                expires_unix_s: 90,
            };
            let stamp = ("surface-source".into(), "memory.result".into(), 3, 4);
            let mut store = store;
            if private {
                store.memory_bind_source(&access.source).unwrap();
                store.memory_provision_grant(&access, Some(10)).unwrap();
                let w = Witness {
                    hub,
                    device,
                    target: target.clone(),
                    scope: scope.clone(),
                    grant: Grant {
                        method: "manage.read".into(),
                        target: Some(target.clone()),
                        generation: 7,
                        expires: 100,
                    },
                    delegation_generation: 13,
                };
                store
                    .memory_append_dependencies(
                        &w,
                        &Purpose::Query,
                        std::slice::from_ref(&access.source),
                        Some(10),
                    )
                    .unwrap();
            }
            let store = Arc::new(Mutex::new(store));
            let now = Arc::new(AtomicU64::new(20));
            let sampled = now.clone();
            let adapter = StoreReceiverPublicationAuthority::new(
                store.clone(),
                [(stamp.clone(), access.source.clone())],
                Arc::new(move || {
                    let n = sampled.load(Ordering::SeqCst);
                    (n != u64::MAX).then_some(n)
                }),
            )
            .unwrap();
            Self {
                root,
                store,
                adapter,
                now,
                hub,
                device,
                target,
                scope,
                access,
                stamp,
            }
        }
        fn db(&self) -> Connection {
            Connection::open(self.root.path().join("store.db")).unwrap()
        }
        fn request<'a>(
            &'a self,
            body: &'a Value,
            original: Option<&'a str>,
        ) -> ReceiverPublicationRequest<'a> {
            ReceiverPublicationRequest {
                hub: self.hub,
                device: self.device,
                target: &self.target,
                scope: &self.scope,
                request: body,
                method: body["method"].as_str().unwrap(),
                original_method: original,
                grant_generation: 7,
                delegation_generation: 13,
            }
        }
        fn body(&self, method: &str) -> Value {
            json!({"method":method,"target":self.target})
        }
        fn check(&self, stamps: &[PublicationSource]) -> Result<()> {
            self.adapter.with_current(
                &self.request(&self.body("manage.read"), None),
                &mut |check| check(stamps),
            )
        }
        fn high(&self) -> String {
            self.db()
                .query_row("SELECT high FROM scoped_memory_clock", [], |r| r.get(0))
                .unwrap()
        }
    }

    #[cfg(feature = "installed-work-host")]
    #[test]
    fn sole_store_factory_keeps_live_original_authority_and_no_default_activation() {
        use coglet_runtime::router_service::LocalCollaboratorFactory;
        let f = Fixture::new(true);
        let config = coglet_runtime::DeviceConfig {
            hub: f.hub,
            device: f.device,
            wal_root: f.root.path().join("absent-wal"),
            quarantine: f.root.path().join("absent-quarantine"),
            catalog: json!({}),
            grants: json!({}),
            kill_switch: None,
            targets: BTreeMap::new(),
            adapter: None,
            profile: None,
        };
        let factory = SoleStoreLocalFactory::new(
            f.store.clone(),
            [(f.stamp.clone(), f.access.source.clone())],
            Arc::new(|| Some(20)),
            vec![],
        )
        .unwrap();
        let authority = Authority::open(f.root.path().join("store.db")).unwrap();
        let prepared = factory.prepare(&config, &authority).unwrap();
        assert!(prepared.databases.is_empty());
        assert!(!config.wal_root.exists());
        let gate = prepared.publication.unwrap();
        let body = f.body("manage.read");
        let request = f.request(&body, None);
        gate.with_current(&request, &mut |check| check(std::slice::from_ref(&f.stamp)))
            .unwrap();
        f.store
            .lock()
            .unwrap()
            .memory_revoke_grant(&f.access, 2, Some(20))
            .unwrap();
        assert!(
            gate.with_current(&request, &mut |check| check(std::slice::from_ref(&f.stamp)))
                .is_err()
        );
        assert!(factory.prepare(&config, &authority).is_err());
    }

    #[test]
    fn exact_mapping_and_conservative_union_never_declassify_empty_stamps() {
        let f = Fixture::new(true);
        f.check(std::slice::from_ref(&f.stamp)).unwrap();
        f.check(&[]).unwrap();
        for index in 0..4 {
            let mut s = f.stamp.clone();
            match index {
                0 => s.0.push('x'),
                1 => s.1.push('x'),
                2 => s.2 += 1,
                _ => s.3 += 1,
            }
            assert!(f.check(&[s]).is_err());
        }
        let mut wrong = f.access.source.clone();
        wrong.generation += 1;
        let bad = StoreReceiverPublicationAuthority::new(
            f.store.clone(),
            [(f.stamp.clone(), wrong)],
            Arc::new(|| Some(20)),
        )
        .unwrap();
        assert!(
            bad.with_current(
                &f.request(&f.body("manage.read"), None),
                &mut |check| check(std::slice::from_ref(&f.stamp))
            )
            .is_err()
        );
        f.store
            .lock()
            .unwrap()
            .memory_revoke_grant(&f.access, 2, Some(20))
            .unwrap();
        for stamps in [vec![], vec![f.stamp.clone()]] {
            assert!(f.check(&stamps).is_err());
        }
    }

    #[test]
    fn empty_store_still_requires_receiver_authority_and_cannot_adopt_private_stamp() {
        let f = Fixture::new(false);
        f.check(&[]).unwrap();
        assert!(f.check(std::slice::from_ref(&f.stamp)).is_err());
        let body = f.body("hub.status");
        let mut r = f.request(&body, None);
        let foreign = Scope {
            actor: format!("hub:{}", SecretKey::from_bytes(&[9; 32]).public()),
            ticket: f.scope.ticket.clone(),
        };
        r.scope = &foreign;
        assert!(
            f.adapter
                .with_current(&r, &mut |_| panic!("foreign actor admitted"))
                .is_err()
        );
        r.scope = &f.scope;
        r.grant_generation += 1;
        assert!(
            f.adapter
                .with_current(&r, &mut |_| panic!("stale generation admitted"))
                .is_err()
        );
        r.grant_generation = 7;
        r.method = "manage.read";
        assert!(
            f.adapter
                .with_current(&r, &mut |_| panic!("method mismatch admitted"))
                .is_err()
        );
        r.method = "hub.status";
        r.delegation_generation += 1;
        assert!(
            f.adapter
                .with_current(&r, &mut |_| panic!("stale delegation admitted"))
                .is_err()
        );
        r.delegation_generation = 13;
        let wrong_ticket = Scope {
            actor: f.scope.actor.clone(),
            ticket: None,
        };
        r.scope = &wrong_ticket;
        assert!(
            f.adapter
                .with_current(&r, &mut |_| panic!("foreign ticket admitted"))
                .is_err()
        );
        r.scope = &f.scope;
        r.device = SecretKey::from_bytes(&[8; 32]).public();
        assert!(
            f.adapter
                .with_current(&r, &mut |_| panic!("foreign device admitted"))
                .is_err()
        );
    }

    #[test]
    fn original_receipt_method_and_lookup_are_both_current() {
        for original in [
            "hub.install",
            "hub.start",
            "hub.stop",
            "manage.step",
            "manage.write",
            "manage.patch",
            "hub.inbox",
            "manage.pause",
            "hub.cancel",
            "hub.actions",
        ] {
            for revoked in [original, "hub.receipt"] {
                let f = Fixture::new(true);
                let body = f.body("hub.receipt");
                f.adapter
                    .with_current(&f.request(&body, Some(original)), &mut |check| {
                        check(std::slice::from_ref(&f.stamp))
                    })
                    .unwrap();
                f.db()
                    .execute("DELETE FROM proto_scopes WHERE method=?1", [revoked])
                    .unwrap();
                assert!(
                    f.adapter
                        .with_current(&f.request(&body, Some(original)), &mut |_| panic!(
                            "revoked receipt admitted"
                        ))
                        .is_err()
                );
            }
        }
        let f = Fixture::new(true);
        for unsupported in [
            "manage.read",
            "hub.receipt",
            "unknown",
            coglet_proto::retired_method::RetiredMethod::CodePush.as_str(),
        ] {
            assert!(
                f.adapter
                    .with_current(
                        &f.request(&f.body("hub.receipt"), Some(unsupported)),
                        &mut |_| panic!("unsupported receipt admitted")
                    )
                    .is_err()
            );
        }
    }

    #[test]
    fn physical_poll_is_inside_store_writer_and_precommitted_clock() {
        let f = Fixture::new(true);
        let mut other = f.db();
        crate::sqlite::busy_timeout(&other, std::time::Duration::ZERO).unwrap();
        f.adapter
            .with_current(&f.request(&f.body("manage.read"), None), &mut |check| {
                assert_eq!(f.high(), "20", "clock committed before poll");
                assert!(f.store.try_lock().is_err(), "same Store remains owned");
                assert!(
                    other
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .is_err(),
                    "independent writer cannot revoke during poll"
                );
                check(std::slice::from_ref(&f.stamp))
            })
            .unwrap();
        other
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap()
            .rollback()
            .unwrap();
    }

    #[test]
    fn pending_fresh_samples_persist_and_time_loss_expiry_rollback_refuse() {
        for later in [21, 90, 100, u64::MAX, 19] {
            let f = Fixture::new(true);
            let result =
                f.adapter
                    .with_current(&f.request(&f.body("manage.read"), None), &mut |check| {
                        f.now.store(later, Ordering::SeqCst);
                        check(std::slice::from_ref(&f.stamp)) // no-I/O Pending recheck
                    });
            assert_eq!(result.is_ok(), later == 21);
            assert_eq!(
                f.high(),
                if later == u64::MAX || later < 20 {
                    20
                } else {
                    later
                }
                .to_string()
            );
            f.now.store(19, Ordering::SeqCst);
            assert!(f.check(&[]).is_err());
        }
        let f = Fixture::new(true);
        f.adapter
            .with_current(&f.request(&f.body("manage.read"), None), &mut |check| {
                f.now.store(30, Ordering::SeqCst);
                check(&[])?;
                f.now.store(29, Ordering::SeqCst);
                assert!(check(&[]).is_err());
                Ok(())
            })
            .unwrap();
        assert_eq!(f.high(), "30");
        let reopened = StoreReceiverPublicationAuthority::new(
            Arc::new(Mutex::new(
                Store::open(f.root.path().join("store.db")).unwrap(),
            )),
            [],
            Arc::new(|| Some(29)),
        )
        .unwrap();
        assert!(
            reopened
                .with_current(&f.request(&f.body("manage.read"), None), &mut |_| panic!(
                    "rollback after reopen admitted"
                ))
                .is_err()
        );
    }

    #[test]
    fn post_poll_clock_failure_is_sticky_not_fictional_unpublication() {
        let f = Fixture::new(true);
        f.db().execute_batch("CREATE TRIGGER inject_clock BEFORE UPDATE ON scoped_memory_clock WHEN NEW.high='21' BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
        let mut escaped = false;
        f.adapter
            .with_current(&f.request(&f.body("manage.read"), None), &mut |check| {
                f.now.store(21, Ordering::SeqCst);
                check(&[])?;
                escaped = true;
                Ok(())
            })
            .unwrap();
        assert!(escaped);
        assert_eq!(f.high(), "20");
        f.db().execute_batch("DROP TRIGGER inject_clock").unwrap();
        assert!(
            f.adapter
                .with_current(&f.request(&f.body("manage.read"), None), &mut |_| panic!(
                    "poisoned stream admitted"
                ))
                .is_err()
        );
    }
}
