//! Trusted-local construction only. Never serialized or selected by daemon JSON.
use super::*;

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

/// The stock router lifecycle with an explicit in-process collaborator factory.
/// No JSON field can select this path. Product activation remains independent.
pub fn run_with_local_factory(
    path: &str,
    composition: Option<Arc<dyn Composition>>,
    factory: Arc<dyn LocalCollaboratorFactory>,
) -> Result<(), String> {
    run_configured(path, composition, Some(factory))
}
