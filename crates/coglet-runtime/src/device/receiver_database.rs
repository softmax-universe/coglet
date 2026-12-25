//! Explicit trusted-local database collaborator. No serialized/remote provisioning.
use crate::ContractProfileExt;
use super::*;
use crate::database::{DatabaseStep, Deployment};
use coglet_db::{Catalog, Database, Pins};
use coglet_engine::Engine as SharedEngine;

/// An operator-approved original DB, catalog and executable. Recreate on restart
/// using `RuntimeService::open_database`, never a newly initialized replacement.
/// This supplies no hub authority, private owner, adapter lease or export grant.
pub struct ReceiverDatabase {
    pub(super) target: String,
    inner: Mutex<Box<dyn DatabaseExecution>>,
}
trait DatabaseExecution: Send {
    fn manifest(&self) -> &Value;
    fn code_hash(&self) -> &str;
    fn validate(&self, manifest: &Value, grants: &Value, profile: ContractProfile) -> Result<()>;
    fn run(
        &mut self,
        service: &mut RuntimeService,
        id: &str,
        schedule: &crate::NativeSchedule,
        grants: &Value,
        authorized: &dyn Fn() -> Result<()>,
    ) -> Result<()>;
}
struct OwnedDatabase<E> {
    engine: E,
    code: Vec<u8>,
    manifest: Value,
    pins: Pins,
    db: Database,
    catalog: Catalog,
}
impl ReceiverDatabase {
    pub fn new<E: SharedEngine + Send + 'static>(
        engine: E,
        code: Vec<u8>,
        manifest: Value,
        pins: Pins,
        db: Database,
        catalog: Catalog,
    ) -> Result<Self> {
        let target = manifest["id"]
            .as_str()
            .ok_or("missing database target")?
            .to_owned();
        if manifest["version"] != "1.1"
            || db.owner() != target
            || pins.code_hash != digest(&code)
            || pins.catalog_hash != catalog.digest()?
            || db.schema_pin()? != (pins.schema_version, pins.schema_hash.clone())
        {
            return Err("database collaborator pin mismatch".into());
        }
        Ok(Self {
            target,
            inner: Mutex::new(Box::new(OwnedDatabase {
                engine,
                code,
                manifest,
                pins,
                db,
                catalog,
            })),
        })
    }
    pub(super) fn verify_code(&self, code: &[u8]) -> Result<()> {
        if self.inner.lock().map_err(|_| "unavailable")?.code_hash() != digest(code) {
            return Err("database executable differs from approved pin".into());
        }
        Ok(())
    }
    pub(super) fn validate(
        &self,
        manifest: &Value,
        grants: &Value,
        profile: ContractProfile,
    ) -> Result<()> {
        self.inner
            .lock()
            .map_err(|_| "unavailable")?
            .validate(manifest, grants, profile)
    }
    pub(super) fn run(
        &self,
        service: &mut RuntimeService,
        id: &str,
        schedule: &crate::NativeSchedule,
        grants: &Value,
        authorized: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        self.inner
            .lock()
            .map_err(|_| "unavailable")?
            .run(service, id, schedule, grants, authorized)
    }
}
impl<E: SharedEngine + Send> DatabaseExecution for OwnedDatabase<E> {
    fn code_hash(&self) -> &str {
        &self.pins.code_hash
    }
    fn manifest(&self) -> &Value {
        &self.manifest
    }
    fn validate(&self, manifest: &Value, grants: &Value, profile: ContractProfile) -> Result<()> {
        profile.validate_manifest(manifest)?;
        if manifest != &self.manifest
            || grants["coglet"] != self.db.owner()
            || manifest["database"]["catalog_hash"] != self.pins.catalog_hash
            || self.pins.grants.read
                != grants["operations"]
                    .as_array()
                    .is_some_and(|g| g.contains(&json!("db.read")))
            || self.pins.grants.write
                != grants["operations"]
                    .as_array()
                    .is_some_and(|g| g.contains(&json!("db.write")))
            || self.pins.intent_kinds.iter().any(|k| {
                !grants["operations"]
                    .as_array()
                    .is_some_and(|g| g.contains(&json!(k)))
            })
            || self.db.schema_pin()? != (self.pins.schema_version, self.pins.schema_hash.clone())
        {
            return Err("database collaborator admission mismatch".into());
        }
        Ok(())
    }
    fn run(
        &mut self,
        service: &mut RuntimeService,
        id: &str,
        schedule: &crate::NativeSchedule,
        grants: &Value,
        authorized: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        authorized()?;
        // Reconcile original decisions first, even if receiver_pending hides an
        // unresolved attempt. Nothing/held never authorizes a replacement guest.
        let mut publication = |_, _: &coglet_db::StepId| authorized();
        service.recover_database(&mut self.db, Some(&mut publication))?;
        if service.has_unresolved_attempt() {
            return Err("unavailable".into());
        }
        if service
            .receiver_pending()
            .is_none_or(|r| r["correlation_id"] != id)
        {
            return Ok(());
        }
        let operations: Vec<String> =
            serde_json::from_value(grants["operations"].clone()).map_err(|e| e.to_string())?;
        let Some(context) =
            service.receiver_prepare_database_step(id, schedule, &operations, authorized)?
        else {
            return Ok(());
        };
        let result = service.run_next_database_authorized(
            &context,
            DatabaseStep {
                engine: &self.engine,
                code: &self.code,
                deployment: Deployment {
                    manifest: &self.manifest,
                    grants: &operations,
                    pins: self.pins.clone(),
                },
                db: &mut self.db,
                catalog: &self.catalog,
                runtime_bytes: schedule.runtime_bytes,
                stack_bytes: schedule.stack_bytes,
                gate: Some(&mut publication),
            },
            Some(authorized),
        );
        service.receiver_database_retire(id, result.is_err())?;
        result.map(|_| ())
    }
}

impl DeviceHandler {
    /// Finite opt-in library composition, installed before recovery or serving.
    /// Stock constructors/daemon JSON never acquire database admission.
    pub fn new_with_databases(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        databases: Vec<ReceiverDatabase>,
    ) -> Result<Self> {
        Self::new_with_databases_configured(config, authority, validator, clock, databases, Ok)
    }

    #[cfg(feature = "private-ownership-foundation")]
    pub fn new_with_databases_and_publication_authority(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        databases: Vec<ReceiverDatabase>,
        publication: Arc<dyn crate::ReceiverPublicationAuthority>,
    ) -> Result<Self> {
        Self::new_with_databases_configured(
            config,
            authority,
            validator,
            clock,
            databases,
            |handler| handler.with_receiver_publication_authority(publication),
        )
    }

    fn new_with_databases_configured(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        databases: Vec<ReceiverDatabase>,
        configure: impl FnOnce(Self) -> Result<Self>,
    ) -> Result<Self> {
        let handler = Self::new_for_work_recovery(config, authority, validator, clock)?;
        Self::attach_databases_before_recovery(handler, databases, configure)
    }

    /// Finite trusted-local inputs for the existing router lifecycle. Validate all
    /// collaborators before constructor-started recovery can open any WAL.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_receiver_collaborators(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        providers: BTreeMap<String, Arc<dyn crate::RuntimeEntryAuthority>>,
        collaborators: crate::router_service::ReceiverCollaborators,
    ) -> Result<Self> {
        Self::new_with_receiver_collaborators_and_dynamic_targets(
            config,
            authority,
            validator,
            clock,
            adapters,
            providers,
            collaborators,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_receiver_collaborators_and_dynamic_targets(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        providers: BTreeMap<String, Arc<dyn crate::RuntimeEntryAuthority>>,
        collaborators: crate::router_service::ReceiverCollaborators,
        dynamic_targets: Option<DynamicTargetPolicy>,
    ) -> Result<Self> {
        let adapters = validate_adapters(&config, adapters)?;
        let handler = Self::new_with_validated_adapters_and_policy(
            config,
            authority,
            validator,
            clock,
            adapters,
            None,
            None,
            true,
            providers,
            dynamic_targets,
        )?;
        Self::attach_databases_before_recovery(handler, collaborators.databases, |handler| {
            #[cfg(feature = "private-ownership-foundation")]
            if let Some(publication) = collaborators.publication {
                return handler.with_receiver_publication_authority(publication);
            }
            Ok(handler)
        })
    }

    fn attach_databases_before_recovery(
        mut handler: Self,
        databases: Vec<ReceiverDatabase>,
        configure: impl FnOnce(Self) -> Result<Self>,
    ) -> Result<Self> {
        let mut selected = BTreeMap::new();
        for database in databases {
            let target = database.target.clone();
            let pin = handler.pin(&target)?;
            if pin.gateway_origin.is_some()
                || pin.native_schedule.is_none()
                || selected.contains_key(&target)
                || handler.inner.entry_authorities.contains_key(&target)
            {
                return Err("invalid database receiver selection".into());
            }
            let schedule: crate::NativeSchedule =
                serde_json::from_value(pin.native_schedule.clone().ok_or("unavailable")?)
                    .map_err(|e| e.to_string())?;
            if schedule.runtime_bytes == 0 || schedule.stack_bytes == 0 {
                return Err("invalid database schedule limits".into());
            }
            {
                let owned = database.inner.lock().map_err(|_| "unavailable")?;
                let grants = handler.effective_grants(&target)?;
                owned.validate(owned.manifest(), &grants, pin.contract_profile)?;
                crate::admission::admit_manifest_permissions(
                    owned.manifest(),
                    &handler.inner.config.catalog,
                    &grants,
                    pin.contract_profile,
                )
                .map_err(|e| e.to_string())?;
            }
            selected.insert(target, database);
        }
        let inner = Arc::get_mut(&mut handler.inner).ok_or("database startup already shared")?;
        inner.databases = selected;
        let mut handler = configure(handler)?;
        let inner = Arc::get_mut(&mut handler.inner).ok_or("database startup already shared")?;
        inner.offline_recovery = false;
        handler.resume_manage_patches()?;
        handler.resume_receiver()?;
        Ok(handler)
    }
    pub(super) fn receiver_database_step(
        &self,
        coglet: &str,
        pin: &TargetPin,
        request: &Value,
        service: &Arc<Mutex<RuntimeService>>,
        setup: &Value,
    ) -> Result<()> {
        let original = crate::execution::receiver::receiver_scope(request);
        let scope = Scope {
            actor: original.actor,
            ticket: original.ticket,
        };
        let id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?;
        let outcome = self.inner.authority.runtime_boundary_operation(
            self.inner.config.hub,
            self.inner.config.device,
            coglet,
            &scope,
            &Self::grant("manage.step", coglet, pin.grant_generation),
            pin.delegation_generation,
            None,
            Some(id),
            self.clock_fn(),
            |_, recheck| {
                let mut locked = service.lock().map_err(|_| "unavailable")?;
                if locked.code_pending() {
                    return Ok(());
                }
                let latched = std::cell::Cell::new(false);
                let gate = || {
                    recheck()?;
                    self.require_kill_clear()
                        .inspect_err(|error| latched.set(error == "permission_denied"))
                };
                let preflight = gate().and_then(|()| {
                    locked.managed_verify_code(setup)?;
                    self.admit_target_manifest(coglet, setup)
                });
                let outcome = match preflight {
                    Err(error) if locked.has_unresolved_attempt() => Err(error),
                    Err(error) => return locked.receiver_apply(id, &|| Err(error.clone())),
                    Ok(()) => {
                        let grants = self.effective_grants(coglet)?;
                        self.inner.databases[coglet].run(
                            &mut locked,
                            id,
                            &serde_json::from_value(
                                pin.native_schedule.clone().ok_or("unavailable")?,
                            )
                            .map_err(|e| e.to_string())?,
                            &grants,
                            &gate,
                        )
                    }
                };
                // A step held behind the latched kill switch stays queued and
                // applies once it clears. The request and the retry driver can
                // each be the one to find it, so report it as retryable rather
                // than as a denial of the caller's authority.
                outcome.map_err(|error| {
                    if latched.get() && locked.has_unresolved_attempt() {
                        "unavailable".into()
                    } else {
                        error
                    }
                })
            },
        );
        match outcome {
            Err(error) if error == "permission_denied" => {
                let mut locked = service.lock().map_err(|_| "unavailable")?;
                if locked.has_unresolved_attempt() {
                    return Err(error);
                }
                locked.receiver_database_denied(id)
            }
            other => other,
        }
    }
}
