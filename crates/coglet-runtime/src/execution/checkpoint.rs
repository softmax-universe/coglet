//! Hosted checkpoints: a fresh journal that continues a running coglet.
//!
//! A journal replays from its first setup with the code that wrote it, so it
//! grows without bound and pins that code. A checkpoint is a new setup that
//! holds everything the old journal had established, optionally with other
//! code. Opening it at an empty path starts a journal with no history.
//!
//! The setup is the trust basis of the new journal, exactly as the first setup
//! is of an ordinary one: the host keeps it and passes it on every open. This
//! module only provides the mechanism. When to take a checkpoint, and which
//! code to run, is the caller's decision.
use super::*;

const KEY: &str = "checkpoint";
const INBOX: &str = "/data/inbox.jsonl";

/// Coordinator state that a plain setup cannot express.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Carried {
    base: CheckpointBase,
    router: Router,
    dispatches: BTreeMap<String, dispatch::Dispatch>,
    surface_sequences: BTreeMap<String, (u64, u64)>,
}

/// Where the new journal continues the old one's clock and own-event numbers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckpointBase {
    pub(super) time: u64,
    pub(super) source_seq: u64,
}

/// What a checkpoint changes. The default changes nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct CheckpointChange<'a> {
    /// Another manifest and every `/code/` file:
    /// `{"manifest": …, "initial_files": {"/code/…": hex}}`. The coglet id and
    /// contract profile stay, and the new manifest must subscribe to every
    /// queued event. The new code sees the current files; nothing is undone.
    pub code: Option<&'a Value>,
    /// Queued events, by `source` and `seq`, that the guest will never see.
    pub without: &'a [(&'a str, u64)],
    /// Leaves out inbox rows before the first one whose wake is still queued,
    /// and the ids of effects that are no longer open. Without this, both grow
    /// for as long as the coglet lives.
    ///
    /// Rows are numbered from zero again, and so are the queued wakes. Only for
    /// guests that notice this, by the `id` of the last row they read.
    ///
    /// A row without a wake need not have been read: an aborted step consumes
    /// the wakes and leaves the rows. A caller that wants the guest to see them
    /// goes back to the state before such a step first. A row whose wake is in
    /// `without` is gone too. And an effect id can be used again afterwards, so
    /// the caller must not repeat a step's `seed`.
    pub forget: bool,
}

impl RuntimeService {
    /// The setup of a new journal that continues from the committed state.
    ///
    /// Changes nothing here. The caller stores the setup, drops this service
    /// and opens the setup at an empty path. Files, queued events, timers,
    /// open dispatches, used effect ids, the clock and event numbers carry
    /// over; step records and answered dispatches do not, so a repeated answer
    /// to one of those is refused as unknown afterwards. Steps count from zero
    /// again, so the caller must use a new `trace_id`.
    ///
    /// Only services driven through the hosted API can be checkpointed. State
    /// that belongs to any other path is refused, never dropped.
    ///
    /// Always refused with `private-ownership-foundation`. Step records are what
    /// marks a coglet's content as private, also in a journal written without the
    /// feature, and a checkpoint drops them: its files could then count as public.
    /// Supporting both needs the classification carried into the new journal.
    pub fn checkpoint(&self, change: CheckpointChange<'_>) -> Result<Value> {
        if cfg!(feature = "private-ownership-foundation") {
            return Err(
                "checkpoints are not supported with private-ownership-foundation: \
                 they would drop the step records that mark private content"
                    .into(),
            );
        }
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("unresolved attempt prevents a checkpoint".into());
        }
        let state = &self.state;
        // Staged outcomes are already durable; the new journal starts with them
        // applied, and their wakes are in the router.
        let runtime = state
            .staged_boundary
            .as_ref()
            .map_or(&state.runtime, |s| &s.runtime);
        if database_version(&runtime.manifest["version"])
            || guest_read::selected(&runtime.manifest)
            || legacy_version(&runtime.manifest["version"])
        {
            return Err("checkpoint does not support this ABI version".into());
        }
        let mut router = state.router.clone();
        let mut inbox_wakes = runtime.inbox_wakes.clone();
        let mut timers = runtime.pending_timers.clone();
        for (source, seq) in change.without {
            let is_it = |e: &Value| e["source"] == *source && e["seq"] == *seq;
            let (ordinal, event) = router
                .entries()
                .find(|(_, e)| is_it(e))
                .ok_or("the event to leave out is not queued")?;
            match event["kind"].as_str() {
                // The inbox keeps its line; only the wake for it goes.
                Some("runtime.inbox") => {
                    inbox_wakes.retain(|index| event["payload"]["index"] != *index);
                }
                // A timer that is still set would be queued again.
                Some("runtime.timer") => timers.retain(|id, _| event["payload"]["id"] != **id),
                _ => {}
            }
            let ordinal = *ordinal;
            router.retain_ordinals(|n| n != ordinal);
        }
        let mut files = runtime.files.files().clone();
        let mut ledger = runtime.ledger.clone();
        if change.forget {
            let rows = crate::boundary::inbox_shared(&runtime.files, runtime.contract_profile)?;
            let first = inbox_wakes
                .front()
                .map_or(rows.len() as u64, |index| *index);
            let mut inbox = Vec::new();
            for (index, row) in rows.iter().skip(first as usize).enumerate() {
                let mut row = row.clone();
                row["index"] = json!(index);
                serde_json::to_writer(&mut inbox, &row).map_err(|e| e.to_string())?;
                inbox.push(b'\n');
            }
            if let Some(file) = files.get_mut(INBOX) {
                *file = hex::encode(inbox);
            }
            inbox_wakes.iter_mut().for_each(|index| *index -= first);
            router.renumber_inbox_wakes(first);
            let open = |kind: &str, id: &str| match kind {
                "timers" => runtime.pending_timers.contains_key(id),
                "llm_requests" => runtime.pending_llm.contains_key(id),
                _ => runtime.pending_actions.contains_key(id),
            };
            for (kind, ids) in ledger.iter_mut() {
                ids.retain(|id| open(kind, id));
            }
        }
        let mut manifest = runtime.manifest.clone();
        if let Some(code) = change.code {
            files.retain(|path, _| !path.starts_with("/code/"));
            let new = code["initial_files"]
                .as_object()
                .ok_or("missing replacement code")?;
            for (path, bytes) in new {
                if !path.starts_with("/code/") {
                    return Err("replacement code cannot contain private files".into());
                }
                let bytes = bytes.as_str().ok_or("invalid code bytes")?;
                files.insert(path.clone(), bytes.to_owned());
            }
            manifest = code["manifest"].clone();
            if manifest["id"] != runtime.manifest["id"] {
                return Err("replacement manifest identity differs".into());
            }
            if manifest["version"] != runtime.manifest["version"] {
                return Err("replacement ABI version differs".into());
            }
            for event in router.events() {
                let kind = event["kind"].as_str().ok_or("missing event kind")?;
                let subscribed = manifest["subscriptions"]
                    .as_array()
                    .is_some_and(|subs| subs.iter().any(|s| s == kind));
                if !kind.starts_with("runtime.") && !subscribed {
                    return Err(format!(
                        "replacement manifest does not subscribe to queued {kind}"
                    ));
                }
            }
        }
        let actions = state
            .dispatch_order
            .iter()
            .filter_map(|id| runtime.pending_actions.get(id))
            .collect::<Vec<_>>();
        if actions.len() != runtime.pending_actions.len() {
            return Err("pending action without a committed order".into());
        }
        let carried = Carried {
            base: CheckpointBase {
                time: runtime.time,
                source_seq: runtime.next_source_seq,
            },
            router,
            dispatches: state
                .dispatches
                .iter()
                .filter(|(id, _)| runtime.pending_actions.contains_key(*id))
                .map(|(id, d)| (id.clone(), d.clone()))
                .collect(),
            surface_sequences: state.surface_sequences.clone(),
        };
        let setup = json!({
            "manifest": manifest,
            "contract_profile": runtime.contract_profile,
            "initial_files": files,
            "initial_effect_ids": ledger,
            "initial_actions": actions,
            "initial_inbox_wakes": inbox_wakes,
            "initial_timers": timers.values().collect::<Vec<_>>(),
            "initial_llm_requests": runtime.pending_llm.values().collect::<Vec<_>>(),
            KEY: carried,
        });
        let configured = Runtime::from_fixture(&setup)?;
        let seed = Self::bootstrap(&setup, &configured, &self.catalog, BTreeMap::new(), 1)?;
        Self::refuse_uncarried(state, &seed)?;
        Self::validate_dispatches(&seed, &self.catalog)?;
        Ok(setup)
    }

    /// Fail closed: a field this module does not know must be at its default.
    fn refuse_uncarried(old: &ServiceState, seed: &ServiceState) -> Result<()> {
        const CARRIED: [&str; 10] = [
            "runtime",
            "router",
            "dispatches",
            "surface_sequences",
            KEY,
            // History, or derived from what is carried.
            "completed_segments",
            "dispatch_order",
            // Bound again by the host on every open.
            "message_names",
            "staged_boundary",
            "fenced_staged_prefix",
        ];
        let fields = |s: &ServiceState| -> Result<serde_json::Map<String, Value>> {
            let Value::Object(mut map) = serde_json::to_value(s).map_err(|e| e.to_string())? else {
                return Err("service state is not a map".into());
            };
            map.retain(|k, _| !CARRIED.contains(&k.as_str()));
            Ok(map)
        };
        let (old, seed) = (fields(old)?, fields(seed)?);
        match old
            .keys()
            .chain(seed.keys())
            .find(|k| old.get(*k) != seed.get(*k))
        {
            Some(field) => Err(format!("checkpoint does not support {field} state")),
            None => Ok(()),
        }
    }

    /// Continue the carried state in a freshly configured one.
    pub(super) fn adopt_checkpoint(
        state: &mut ServiceState,
        setup: &Value,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<bool> {
        let Some(carried) = setup.get(KEY) else {
            return Ok(false);
        };
        let carried: Carried = serde_json::from_value(carried.clone())
            .map_err(|e| format!("invalid checkpoint: {e}"))?;
        // Otherwise the outcome of an open action, or every step from a queued
        // event on, would be refused later.
        for dispatch in carried.dispatches.values() {
            Self::hosted_in_catalog(catalog, dispatch.operation(), "action")
                .map_err(|e| format!("open action: {e}"))?;
        }
        for event in carried.router.events() {
            let kind = event["kind"].as_str().ok_or("missing event kind")?;
            if !kind.starts_with("runtime.") {
                Self::hosted_in_catalog(catalog, kind, "event")
                    .map_err(|e| format!("queued event: {e}"))?;
            }
        }
        state.runtime.time = carried.base.time;
        state.runtime.next_source_seq = carried.base.source_seq;
        state.router = carried.router;
        state.dispatches = carried.dispatches;
        state.surface_sequences = carried.surface_sequences;
        state.dispatch_order = setup["initial_actions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["id"].as_str().map(str::to_owned))
            .collect();
        state.checkpoint = Some(carried.base);
        Ok(true)
    }

    /// A journal belongs to the checkpoint it was opened with: its first frame
    /// is exactly what that setup produces, and later frames keep its base.
    pub(super) fn validate_checkpoint(
        original: &ServiceState,
        latest: &Value,
        setup: &Value,
        seed: impl FnOnce() -> Result<ServiceState>,
    ) -> Result<()> {
        if setup.get(KEY).is_none() && original.checkpoint.is_none() {
            return match latest.get(KEY) {
                None => Ok(()),
                Some(_) => Err("journal gained a checkpoint".into()),
            };
        }
        let value = |s: &ServiceState| serde_json::to_value(s).map_err(|e| e.to_string());
        let original = value(original)?;
        if original != value(&seed()?)? || latest.get(KEY) != original.get(KEY) {
            return Err("original WAL checkpoint differs from configuration".into());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "checkpoint_tests.rs"]
pub(super) mod tests;
