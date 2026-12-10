//! ADR-0038 runtime-side private export binding. Retained in this target's
//! existing WAL frame (`ServiceState::private_bindings`), never a second
//! database and never reconstructed from startup config or old grants.
//!
//! Fail-closed state machine per `(target WAL, source)`:
//!
//! ```text
//! absent --provision--> Owner(epoch 1) | Observer(epoch n)
//! Owner    --prepare(old)--> pending (deny all) --commit--> Revoked(new_epoch)
//! Observer/Revoked --prepare(new)--> pending (deny all) --commit--> Owner(new_epoch)
//! ```
//! Absent, pending, Observer and Revoked all deny private export. Epochs only
//! increase. A retained pending preparation is never aborted or timed out.
use super::*;
use crate::execution::surface_events::PrivateProvenance;
use coglet_proto::private_ownership::{Ack, Commit, Preparation, Role};
use std::collections::BTreeSet;

const MAX_ACTORS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum PrivateRole {
    /// This target may export the listed exact kinds, but only to the explicitly
    /// bound actors (trusted-local binding, never an asserted actor string).
    Owner {
        kinds: Vec<String>,
        actors: BTreeSet<String>,
    },
    /// Explicit local pin that this target does NOT own the source (yet).
    Observer,
    /// Tombstone: this target lost ownership. Never falls back to any pin.
    Revoked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PendingTransfer {
    pub(crate) transfer_id: String,
    pub(crate) new_epoch: u64,
    pub(crate) is_old: bool,
    /// Exact retained router-signed preparation bytes and our signed ack.
    pub(crate) preparation: String,
    pub(crate) preparation_digest: String,
    pub(crate) ack: Option<String>,
    pub(crate) ack_digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompletedTransfer {
    pub(crate) transfer_id: String,
    pub(crate) preparation_digest: String,
    pub(crate) commit_digest: String,
}

/// Exact signed terminal artifacts; retry custody never changes live policy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompletedArtifacts {
    preparation: String,
    ack: String,
    commit: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PrivateBinding {
    pub(crate) epoch: u64,
    /// Monotonic local revocation revision: revoke/re-grant at the same owner
    /// epoch must never resurrect an already captured publication permit.
    #[serde(default)]
    export_revision: u64,
    pub(crate) role: PrivateRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending: Option<PendingTransfer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last: Option<CompletedTransfer>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    completed: BTreeMap<String, CompletedArtifacts>,
    /// Trusted-local approval of the exact signed intent, including BOTH
    /// participants/source/generations. Router signature alone is not this pin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approved_preparation: Option<String>,
}

/// Administrator-visible state. `Fenced` means a preparation is pending: all
/// export is denied and kinds/actors are deliberately not reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateState {
    Owner,
    Observer,
    Revoked,
    Fenced,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateStatus {
    pub epoch: u64,
    pub state: PrivateState,
    pub kinds: Vec<String>,
    pub actors: Vec<String>,
    /// Pending transfer ID while fenced.
    pub transfer_id: Option<String>,
}

impl PrivateBinding {
    pub(crate) fn status(&self) -> PrivateStatus {
        let (state, kinds, actors) = match (&self.pending, &self.role) {
            (Some(_), _) => (PrivateState::Fenced, vec![], vec![]),
            (None, PrivateRole::Owner { kinds, actors }) => (
                PrivateState::Owner,
                kinds.clone(),
                actors.iter().cloned().collect(),
            ),
            (None, PrivateRole::Observer) => (PrivateState::Observer, vec![], vec![]),
            (None, PrivateRole::Revoked) => (PrivateState::Revoked, vec![], vec![]),
        };
        PrivateStatus {
            epoch: self.epoch,
            state,
            kinds,
            actors,
            transfer_id: self.pending.as_ref().map(|p| p.transfer_id.clone()),
        }
    }
}

/// Explicit local administrator provisioning for an absent binding.
#[derive(Clone, Debug)]
enum Provision {
    /// Initial owner at epoch one.
    Owner {
        kinds: Vec<String>,
        actors: BTreeSet<String>,
    },
    /// Not the owner; `epoch` is the currently known source epoch (>= 1).
    Observer { epoch: u64 },
}

pub(crate) fn valid_actor(actor: &str) -> bool {
    (1..=256).contains(&actor.len())
        && actor
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
}

fn deny() -> String {
    "permission_denied".into()
}

impl RuntimeService {
    pub(crate) fn private_ingress_revision(&self, source: &str) -> Result<u64> {
        Ok(self
            .state
            .private_bindings
            .get(source)
            .ok_or("permission_denied")?
            .export_revision)
    }

    pub(crate) fn private_binding(&self, source: &str) -> Option<&PrivateBinding> {
        self.state.private_bindings.get(source)
    }

    pub(crate) fn private_provision_owner(
        &mut self,
        source: &str,
        kinds: Vec<String>,
        actors: BTreeSet<String>,
    ) -> Result<()> {
        self.private_provision(source, Provision::Owner { kinds, actors })
    }

    pub(crate) fn private_provision_observer(&mut self, source: &str, epoch: u64) -> Result<()> {
        self.private_provision(source, Provision::Observer { epoch })
    }

    fn private_provision(&mut self, source: &str, provision: Provision) -> Result<()> {
        let binding = match provision {
            Provision::Owner { kinds, actors } => {
                if kinds.is_empty()
                    || kinds.len() > coglet_proto::private_ownership::MAX_KINDS
                    || !kinds.iter().all(|k| {
                        k.split_once('.')
                            .filter(|_| crate::catalog::private_kind(k))
                            .is_some_and(|(_, c)| {
                                !c.is_empty()
                                    && c.len() <= 32
                                    && c.as_bytes()[0].is_ascii_lowercase()
                                    && c.bytes().all(|b| {
                                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'
                                    })
                            })
                    })
                    || !kinds.windows(2).all(|w| w[0] < w[1])
                    || actors.len() > MAX_ACTORS
                    || !actors.iter().all(|a| valid_actor(a))
                {
                    return Err("invalid_argument: private owner provision".into());
                }
                PrivateBinding {
                    epoch: 1,
                    export_revision: 0,
                    role: PrivateRole::Owner { kinds, actors },
                    pending: None,
                    last: None,
                    completed: BTreeMap::new(),
                    approved_preparation: None,
                }
            }
            Provision::Observer { epoch } => {
                if epoch == 0 {
                    return Err("invalid_argument: private observer epoch".into());
                }
                PrivateBinding {
                    epoch,
                    export_revision: 0,
                    role: PrivateRole::Observer,
                    pending: None,
                    last: None,
                    completed: BTreeMap::new(),
                    approved_preparation: None,
                }
            }
        };
        match self.state.private_bindings.get(source) {
            // Identical retry only. Never overwrites or resurrects.
            Some(existing) if *existing == binding => return Ok(()),
            Some(_) => return Err("conflict: private binding exists".into()),
            None => {}
        }
        let mut next = self.state.clone();
        next.private_bindings.insert(source.to_owned(), binding);
        self.commit_managed(next)
    }

    /// Bind one authenticated actor to the CURRENT owner epoch (additive).
    pub(crate) fn private_bind_actor(
        &mut self,
        source: &str,
        epoch: u64,
        actor: &str,
    ) -> Result<()> {
        if !valid_actor(actor) {
            return Err("invalid_argument: actor".into());
        }
        let binding = self.state.private_bindings.get(source).ok_or_else(deny)?;
        if binding.epoch != epoch || binding.pending.is_some() {
            return Err("conflict: stale or fenced owner epoch".into());
        }
        let PrivateRole::Owner { actors, .. } = &binding.role else {
            return Err(deny());
        };
        if actors.contains(actor) {
            return Ok(());
        }
        if actors.len() >= MAX_ACTORS {
            return Err("resource_exhausted: private actors".into());
        }
        let mut next = self.state.clone();
        if let Some(PrivateRole::Owner { actors, .. }) =
            next.private_bindings.get_mut(source).map(|b| &mut b.role)
        {
            actors.insert(actor.to_owned());
        }
        self.commit_managed(next)
    }

    /// Remove an actor binding (revocation). Absent actor is already revoked.
    pub(crate) fn private_unbind_actor(&mut self, source: &str, actor: &str) -> Result<()> {
        let binding = self.state.private_bindings.get(source).ok_or_else(deny)?;
        let PrivateRole::Owner { actors, .. } = &binding.role else {
            return Ok(());
        };
        if !actors.contains(actor) {
            return Ok(());
        }
        let revision = binding
            .export_revision
            .checked_add(1)
            .ok_or("resource_exhausted: private export revision")?;
        let mut next = self.state.clone();
        next.private_bindings
            .get_mut(source)
            .ok_or_else(deny)?
            .export_revision = revision;
        if let Some(PrivateRole::Owner { actors, .. }) =
            next.private_bindings.get_mut(source).map(|b| &mut b.role)
        {
            actors.remove(actor);
        }
        self.commit_managed(next)
    }

    /// Uniform non-disclosing answer: Ok((epoch, revision)) only for the exact current,
    /// unfenced owner binding of this actor and exact kind.
    pub(crate) fn private_check(
        &self,
        source: &str,
        kind: &str,
        actor: &str,
    ) -> Result<(u64, u64)> {
        let binding = self.state.private_bindings.get(source).ok_or_else(deny)?;
        match (&binding.role, &binding.pending) {
            (PrivateRole::Owner { kinds, actors }, None)
                if kinds.iter().any(|k| k == kind) && actors.contains(actor) =>
            {
                Ok((binding.epoch, binding.export_revision))
            }
            _ => Err(deny()),
        }
    }

    /// Durably install the pending deny-all binding for this local `role` and
    /// retain the exact preparation and our ack. For BOTH participants the same
    /// transaction purges private queued/leased/heard state and invalidates the
    /// source's live adapter sessions. Idempotent for identical bytes.
    pub(crate) fn private_prepare(&mut self, role: Role, preparation: &Preparation) -> Result<()> {
        let terms = preparation.terms();
        let source = terms.source.as_str();
        let binding = self.state.private_bindings.get(source).ok_or_else(deny)?;
        if let Some(done) = binding.completed.get(&terms.transfer_id) {
            return if done.preparation == hex::encode(preparation.encode()) {
                Ok(())
            } else {
                Err(deny())
            };
        }
        if binding.approved_preparation.as_deref() != Some(preparation.digest().as_str()) {
            return Err(deny());
        }
        if let Some(pending) = &binding.pending {
            if pending.transfer_id == terms.transfer_id
                && pending.preparation_digest == preparation.digest()
                && pending.is_old == (role == Role::Old)
            {
                return Ok(());
            }
            return Err("conflict: private transfer pending".into());
        }
        if binding
            .last
            .as_ref()
            .is_some_and(|l| l.transfer_id == terms.transfer_id)
            || binding.epoch >= terms.new_epoch
        {
            return Err("conflict: stale private transfer".into());
        }
        match (role, &binding.role) {
            (Role::Old, PrivateRole::Owner { kinds, .. })
                if binding.epoch == terms.old_epoch
                    && terms.event_kinds.iter().all(|k| kinds.contains(k)) => {}
            (Role::New, PrivateRole::Observer | PrivateRole::Revoked)
                if binding.epoch <= terms.old_epoch => {}
            _ => return Err("conflict: private owner or epoch mismatch".into()),
        }
        let mut next = self.state.clone();
        // Both participants: a stale observer/new-owner queue is as private as
        // the old owner's. Journals/history and attempted ordinals are kept.
        Self::purge_source_private_state(&mut next, source)?;
        let entry = next
            .private_bindings
            .get_mut(source)
            .expect("checked present");
        entry.pending = Some(PendingTransfer {
            transfer_id: terms.transfer_id.clone(),
            new_epoch: terms.new_epoch,
            is_old: role == Role::Old,
            preparation: hex::encode(preparation.encode()),
            preparation_digest: preparation.digest(),
            ack: None,
            ack_digest: None,
        });
        self.commit_managed(next)?;
        Ok(())
    }

    /// Admission fence for one private observation event: an explicit, current, unfenced
    /// OWNER binding naming this exact kind. Actor bindings are export-only and
    /// irrelevant here; the adapter grant epoch can never substitute. Returns the
    /// classification persisted with the queued lease / heard barrier.
    pub(in crate::execution) fn private_classify(
        &self,
        source: &str,
        kind: &str,
    ) -> Result<Option<PrivateProvenance>> {
        if !crate::catalog::private_kind(kind) {
            return Ok(None);
        }
        let binding = self.state.private_bindings.get(source).ok_or_else(deny)?;
        match (&binding.role, &binding.pending) {
            (PrivateRole::Owner { kinds, .. }, None) if kinds.iter().any(|k| k == kind) => {
                Ok(Some(PrivateProvenance {
                    source: source.to_owned(),
                    owner: self.heard_owner(),
                    ownership_epoch: binding.epoch,
                    kind: kind.to_owned(),
                }))
            }
            _ => Err(deny()),
        }
    }

    /// True only if `prov` is present and still EXACTLY the current unfenced
    /// owner binding (same source, this manifest, same ownership epoch/kind).
    pub(in crate::execution) fn private_provenance_ok(
        &self,
        surface: &str,
        prov: Option<&PrivateProvenance>,
    ) -> bool {
        let Some(p) = prov else { return false };
        p.source == surface
            && p.owner == self.heard_owner()
            && self
                .private_classify(surface, &p.kind)
                .ok()
                .flatten()
                .is_some_and(|current| &current == p)
    }

    /// Recovery check for a stored lease. Absent provenance (legacy) is accepted
    /// here only because restart purges it; it is never deliverable.
    pub(in crate::execution) fn validate_private_provenance(
        state: &ServiceState,
        source: &str,
        kind: Option<&str>,
        prov: Option<&PrivateProvenance>,
    ) -> Result<()> {
        let private = kind.is_some_and(crate::catalog::private_kind);
        let Some(p) = prov else {
            return Ok(());
        };
        if !private
            || Some(p.kind.as_str()) != kind
            || p.source != source
            || p.owner != state.runtime.manifest["id"].as_str().unwrap_or_default()
            || p.ownership_epoch == 0
            || state
                .private_bindings
                .get(source)
                .is_none_or(|b| b.epoch < p.ownership_epoch)
        {
            return Err("invalid recovered private ownership provenance".into());
        }
        Ok(())
    }

    /// Unclassified private adapter entries, plus private-store entries from any
    /// source (never a generic enqueue escape). Optionally source-limited.
    pub(in crate::execution) fn private_unleased_events(
        state: &ServiceState,
        only: Option<&str>,
    ) -> Vec<u64> {
        state
            .router
            .entries()
            .filter(|(ordinal, event)| {
                !state.private_events.contains_key(ordinal)
                    && event["kind"]
                        .as_str()
                        .is_some_and(crate::catalog::private_kind)
                    && event["source"].as_str().is_some_and(|s| {
                        (s.starts_with("surface:")
                            || event["kind"]
                                .as_str()
                                .is_some_and(crate::catalog::private_store_kind))
                            && only.is_none_or(|o| o == s)
                    })
            })
            .map(|(ordinal, _)| *ordinal)
            .collect()
    }

    /// Called ONLY through the local administrator API. Retains exact intent
    /// before preparation; changing an in-progress decision is forbidden.
    pub(crate) fn private_pin_transfer(&mut self, preparation: &Preparation) -> Result<()> {
        let terms = preparation.terms();
        let binding = self
            .state
            .private_bindings
            .get(&terms.source)
            .ok_or_else(deny)?;
        if let Some(done) = binding.completed.get(&terms.transfer_id) {
            return if done.preparation == hex::encode(preparation.encode()) {
                Ok(())
            } else {
                Err(deny())
            };
        }
        if binding
            .pending
            .as_ref()
            .is_some_and(|p| p.preparation_digest != preparation.digest())
            || binding.epoch >= terms.new_epoch
        {
            return Err(deny());
        }
        let digest = preparation.digest();
        if binding.approved_preparation.as_ref() == Some(&digest) {
            return Ok(());
        }
        let mut next = self.state.clone();
        next.private_bindings
            .get_mut(&terms.source)
            .ok_or_else(deny)?
            .approved_preparation = Some(digest);
        self.commit_managed(next)
    }

    /// Called only after the receiver has installed every local fence and
    /// drained publication critical sections. Signing must not precede that
    /// barrier; a failure to retain the ack leaves the pending deny-all state.
    pub(crate) fn private_acknowledge(
        &mut self,
        preparation: &Preparation,
        ack: &Ack,
        runtime: &str,
    ) -> Result<Ack> {
        ack.verify(preparation, runtime).map_err(|_| deny())?;
        if let Some(retained) = self.private_retained_ack(preparation, runtime)? {
            return Ok(retained);
        }
        let terms = preparation.terms();
        let pending = self
            .state
            .private_bindings
            .get(&terms.source)
            .and_then(|b| b.pending.as_ref())
            .ok_or_else(deny)?;
        if pending.preparation_digest != preparation.digest()
            || pending.transfer_id != terms.transfer_id
        {
            return Err(deny());
        }
        let mut next = self.state.clone();
        let pending = next
            .private_bindings
            .get_mut(&terms.source)
            .and_then(|b| b.pending.as_mut())
            .ok_or_else(deny)?;
        pending.ack = Some(hex::encode(ack.encode()));
        pending.ack_digest = Some(ack.digest());
        self.commit_managed(next)?;
        Ok(ack.clone())
    }

    /// Verify retained identity and exact preparation before returning an ack.
    /// Lookup is independent of current epochs: historical retry is not authority.
    pub(crate) fn private_retained_ack(
        &self,
        preparation: &Preparation,
        runtime: &str,
    ) -> Result<Option<Ack>> {
        let terms = preparation.terms();
        let binding = self
            .state
            .private_bindings
            .get(&terms.source)
            .ok_or_else(deny)?;
        let encoded = hex::encode(preparation.encode());
        let retained = if let Some(done) = binding.completed.get(&terms.transfer_id) {
            if done.preparation != encoded {
                return Err(deny());
            }
            Some(&done.ack)
        } else if let Some(pending) = &binding.pending {
            if pending.preparation != encoded {
                return Err(deny());
            }
            pending.ack.as_ref()
        } else {
            return Ok(None);
        };
        retained
            .map(|bytes| {
                let ack = decode_ack(bytes)?;
                ack.verify(preparation, runtime).map_err(|_| deny())?;
                Ok(ack)
            })
            .transpose()
    }

    /// Activate the new owner / tombstone the old one only for the retained
    /// preparation, a router-signed certificate listing OUR ack digest, and
    /// unchanged `router` pin. Identical retry returns Ok without effects.
    pub(crate) fn private_commit(&mut self, router: &str, commit: &Commit) -> Result<()> {
        let terms = commit.terms();
        let source = terms.source.as_str();
        let binding = self.state.private_bindings.get(source).ok_or_else(deny)?;
        if let Some(done) = binding.completed.get(&terms.transfer_id) {
            return if done.commit == hex::encode(commit.encode()) {
                Ok(())
            } else {
                Err(deny())
            };
        }
        let Some(pending) = &binding.pending else {
            return match &binding.last {
                Some(last)
                    if last.transfer_id == terms.transfer_id
                        && last.commit_digest == commit.digest() =>
                {
                    Ok(())
                }
                _ => Err(deny()),
            };
        };
        let bytes = hex::decode(&pending.preparation).map_err(|_| "corrupt private pending")?;
        let preparation =
            Preparation::decode(&bytes).map_err(|_| "corrupt private pending".to_owned())?;
        preparation
            .verify(router)
            .map_err(|_| "corrupt private pending".to_owned())?;
        if preparation.digest() != pending.preparation_digest
            || pending.transfer_id != terms.transfer_id
        {
            return Err(deny());
        }
        commit.verify(router, &preparation).map_err(|_| deny())?;
        if !pending
            .ack_digest
            .as_ref()
            .is_some_and(|digest| commit.ack_digests().contains(digest))
        {
            return Err(deny());
        }
        let mut next = self.state.clone();
        let entry = next
            .private_bindings
            .get_mut(source)
            .expect("checked present");
        entry.epoch = pending.new_epoch;
        entry.role = if pending.is_old {
            PrivateRole::Revoked
        } else {
            // Activation grants no actor, adapter lease or peer grant: actors
            // must be bound again, explicitly and locally, at the new epoch.
            PrivateRole::Owner {
                kinds: terms.event_kinds.clone(),
                actors: BTreeSet::new(),
            }
        };
        entry.last = Some(CompletedTransfer {
            transfer_id: pending.transfer_id.clone(),
            preparation_digest: pending.preparation_digest.clone(),
            commit_digest: commit.digest(),
        });
        entry.completed.insert(
            terms.transfer_id.clone(),
            CompletedArtifacts {
                preparation: pending.preparation.clone(),
                ack: pending.ack.clone().ok_or_else(deny)?,
                commit: hex::encode(commit.encode()),
            },
        );
        entry.pending = None;
        entry.approved_preparation = None;
        self.commit_managed(next)
    }
}

fn decode_ack(hexed: &str) -> Result<Ack> {
    let bytes = hex::decode(hexed).map_err(|_| "corrupt private pending".to_owned())?;
    Ack::decode(&bytes).map_err(|_| "corrupt private pending".to_owned())
}
