//! Local recovery authentication, not a retired-wire admission path.
//! Authenticate every historical artifact, even if a later patch overwrites it.
use super::*;
use crate::ContractProfileExt;
use crate::execution::CodeRevision;
use coglet_proto::manage_patch::{Patch, code_tree_hash};

fn code_projection(setup: &Value) -> Result<BTreeMap<String, String>> {
    setup["initial_files"]
        .as_object()
        .ok_or_else(|| "missing retained code".to_owned())?
        .iter()
        .filter(|(p, _)| p.starts_with("/code/"))
        .map(|(p, b)| {
            Ok((
                p[6..].to_owned(),
                b.as_str().ok_or("invalid retained code")?.to_owned(),
            ))
        })
        .collect()
}

fn bind_setup(authenticated: &Value, retained: &Value) -> Result<()> {
    if crate::ContractProfile::from_setup(authenticated)?
        != crate::ContractProfile::from_setup(retained)?
        || authenticated["manifest"] != retained["manifest"]
        || code_projection(authenticated)? != code_projection(retained)?
    {
        return Err("retained code differs from authenticated artifact".into());
    }
    Ok(())
}

impl DeviceHandler {
    async fn historical_code(&self, target: &str, signed: &Value) -> Result<Value> {
        let handler = self.clone();
        let target_owned = target.to_owned();
        let signed = signed.clone();
        let (metadata, bytes) = tokio::task::spawn_blocking(move || -> Result<_> {
            let metadata = VerifiedRef::verify(
                &signed,
                RefKind::Hub,
                &handler.inner.config.hub.to_string(),
                &target_owned,
            )
            .map_err(|_| "invalid historical code signature")?;
            let bytes = handler
                .inner
                .store
                .installed_bundle(&metadata)
                .map_err(store_text)?;
            Ok((metadata, bytes))
        })
        .await
        .map_err(|_| "historical artifact task failed")??;
        self.setup_from_bundle(&bytes, &metadata, target).await
    }

    pub(super) async fn authenticate_code_history(
        &self,
        target: &str,
        history: &Value,
    ) -> Result<Value> {
        let identity = &history["identity"];
        self.verify_install_identity(target, identity)?;
        let router = self.inner.config.hub.to_string();
        let patch_root = identity["initial"].is_string();
        let mut patch_started = patch_root;
        let mut generation;
        let mut legacy_pin;
        let mut setup;
        if patch_root {
            let patch = Patch::from_value(identity["patch"].clone()).map_err(|e| e.to_string())?;
            let files = patch
                .prepare(&router, target, &BTreeMap::new(), None, 0, |_| Ok(()))
                .map_err(|e| e.to_string())?
                .files()
                .clone();
            generation = patch.value()["generation"]
                .as_u64()
                .ok_or("missing generation")?;
            legacy_pin = Value::Null;
            setup = setup_from_files(&files, target, self.pin(target)?.contract_profile)?;
        } else {
            setup = self.historical_code(target, &identity["initial"]).await?;
            generation = identity["initial"]["statement"]["generation"]
                .as_u64()
                .ok_or("missing historical generation")?;
            legacy_pin = identity["initial"]["statement"]["new"].clone();
        }
        bind_setup(&setup, &history["root"])?;
        let revisions: Vec<CodeRevision> = serde_json::from_value(history["revisions"].clone())
            .map_err(|_| "invalid retained code history")?;
        for revision in revisions {
            let next_generation = revision.generation()?;
            if next_generation <= generation {
                return Err("historical code generation did not advance".into());
            }
            if let Some(value) = &revision.patch {
                if !revision.signed_ref.is_null()
                    || revision.router.as_deref() != Some(&router)
                    || revision.target.as_deref() != Some(target)
                {
                    return Err("mixed patch identity".into());
                }
                let files = code_projection(&setup)?;
                let tree = code_tree_hash(&files).map_err(|e| e.to_string())?;
                let files = Patch::from_value(value.clone())
                    .and_then(|p| {
                        p.prepare(&router, target, &files, Some(&tree), generation, |_| Ok(()))
                    })
                    .map_err(|e| e.to_string())?
                    .files()
                    .clone();
                setup = setup_from_files(&files, target, self.pin(target)?.contract_profile)?;
                patch_started = true;
            } else {
                if patch_started
                    || revision.router.is_some()
                    || revision.target.is_some()
                    || revision.signed_ref["statement"]["old"] != legacy_pin
                {
                    return Err("invalid historical code predecessor".into());
                }
                setup = self.historical_code(target, &revision.signed_ref).await?;
                legacy_pin = revision.signed_ref["statement"]["new"].clone();
            }
            bind_setup(&setup, &revision.setup)?;
            generation = next_generation;
        }
        if patch_started {
            let handler = self.clone();
            let target = target.to_owned();
            let files = code_projection(&setup)?;
            tokio::task::spawn_blocking(move || {
                handler
                    .verify_patch_code(&target, &files)
                    .map_err(|e| match e {
                        coglet_proto::manage_patch::PatchError::PermissionDenied(_) => {
                            e.code().to_owned()
                        }
                        _ => e.reason().to_owned(),
                    })
            })
            .await
            .map_err(|_| "code policy task failed")??;
        }
        Ok(setup)
    }
}

#[cfg(test)]
#[path = "../code_recovery_tests.rs"]
mod tests;
