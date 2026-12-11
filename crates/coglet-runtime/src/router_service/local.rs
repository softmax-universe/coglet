//! Trusted-local construction only. Never serialized or selected by daemon JSON.
use super::*;

pub(super) fn select_factory(
    composition: Option<&dyn Composition>,
    explicit: Option<Arc<dyn LocalCollaboratorFactory>>,
) -> Result<Option<Arc<dyn LocalCollaboratorFactory>>, String> {
    let owned = composition
        .map(Composition::local_collaborator_factory)
        .transpose()?
        .flatten();
    match (owned, explicit) {
        (Some(_), Some(_)) => Err("ambiguous local collaborator owner".into()),
        (owned, explicit) => Ok(owned.or(explicit)),
    }
}

/// Original receiver collaborators. These carry no enrollment or start authority.
#[derive(Default)]
pub struct ReceiverCollaborators {
    #[cfg(feature = "native-engine")]
    pub databases: Vec<crate::ReceiverDatabase>,
    #[cfg(feature = "private-ownership-foundation")]
    pub publication: Option<Arc<dyn crate::ReceiverPublicationAuthority>>,
}

/// Reopens approved original databases and captures the existing Store authority.
/// Must not initialize replacements, provision grants, or start another receiver.
pub trait LocalCollaboratorFactory: Send + Sync {
    fn prepare(
        &self,
        config: &DeviceConfig,
        authority: &Authority,
    ) -> Result<ReceiverCollaborators, String>;
}

/// Reviewed original database inputs; not deserializable and never a grant.
#[cfg(all(feature = "native-engine", feature = "private-ownership-foundation"))]
pub struct OriginalDatabase {
    pub root: PathBuf,
    pub setup: Value,
    pub code: Vec<u8>,
    pub pins: coglet_db::Pins,
    pub catalog: coglet_db::Catalog,
}

/// Concrete local preparation. The publication collaborator retains the sole
/// Store in its owning layer; runtime must never open a second Hub Store.
#[cfg(all(feature = "native-engine", feature = "private-ownership-foundation"))]
pub struct OriginalDatabaseFactory {
    databases: std::sync::Mutex<Option<Vec<OriginalDatabase>>>,
    publication: Arc<dyn crate::ReceiverPublicationAuthority>,
}
#[cfg(all(feature = "native-engine", feature = "private-ownership-foundation"))]
impl OriginalDatabaseFactory {
    pub fn new(
        databases: Vec<OriginalDatabase>,
        publication: Arc<dyn crate::ReceiverPublicationAuthority>,
    ) -> Result<Self, String> {
        let mut targets = std::collections::BTreeSet::new();
        if databases.len() > 4096 {
            return Err("too many original databases".into());
        }
        for db in &databases {
            let target = db.setup["manifest"]["id"]
                .as_str()
                .ok_or("missing database target")?;
            if target.is_empty() || !targets.insert(target.to_owned()) {
                return Err("duplicate or empty database target".into());
            }
        }
        Ok(Self {
            databases: std::sync::Mutex::new(Some(databases)),
            publication,
        })
    }
}
#[cfg(all(feature = "native-engine", feature = "private-ownership-foundation"))]
impl LocalCollaboratorFactory for OriginalDatabaseFactory {
    fn prepare(
        &self,
        config: &DeviceConfig,
        _: &Authority,
    ) -> Result<ReceiverCollaborators, String> {
        let originals = self
            .databases
            .lock()
            .map_err(|_| "local factory unavailable")?
            .take()
            .ok_or("local factory already consumed")?;
        let mut databases = Vec::new();
        for original in originals {
            let target = original.setup["manifest"]["id"]
                .as_str()
                .ok_or("missing database target")?;
            let pin = config
                .targets
                .get(target)
                .ok_or("unapproved database target")?;
            if pin.gateway_origin.is_some() || pin.native_schedule.is_none() {
                return Err("invalid database receiver selection".into());
            }
            // Existing-only, nonmutating original WAL inspection. Missing, torn,
            // foreign and discontinuous pairs fail closed; no bootstrap/repair.
            let wal = config.wal_root.join(crate::digest(target.as_bytes()));
            let service = crate::RuntimeService::open_completed(&wal, &original.setup, 1)?;
            let db = service
                .open_database(&original.root)
                .map_err(|e| e.to_string())?;
            databases.push(crate::ReceiverDatabase::new(
                coglet_engine_wamr::Wamr::interpreter().allow_db(),
                original.code,
                original.setup["manifest"].clone(),
                original.pins,
                db,
                original.catalog,
            )?);
            // Release inspection custody before the stock receiver opens its WAL.
            drop(service);
        }
        Ok(ReceiverCollaborators {
            databases,
            publication: Some(self.publication.clone()),
        })
    }
}

/// The stock router lifecycle with an explicit in-process collaborator factory.
/// No JSON field can select this path. Product activation remains independent.
pub fn run_with_local_factory(
    path: &str,
    composition: Option<Arc<dyn Composition>>,
    factory: Arc<dyn LocalCollaboratorFactory>,
) -> Result<(), String> {
    run_configured(path, composition, Some(factory))
}
