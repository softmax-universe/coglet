//! ADR-0038 receiver read classification from RETAINED provenance only.
//!
//! `manage.read` already goes through the existing receiver, authority and path
//! limits. When the foundation is on, a read whose bytes can contain private
//! speech observations (the heard archive, or a step record carrying
//! `speech.*` events / heard boundary changes) must additionally be classified
//! from records the runtime retained itself:
//!
//! * heard archive: every `runtime.heard` materialization durably accumulates
//!   the admission-time [`PrivateProvenance`] (source, owner, ownership epoch,
//!   kind) of each contribution together with the digest of the resulting file.
//!   The current file digest must be one the runtime itself produced under that
//!   accumulation. A file that existed before any accumulation, or changed by
//!   anything else, is `tainted` forever (legacy/unknown/mixed never become
//!   public). Contributions keep their OWN epoch; today's binding is never
//!   projected onto historical bytes, so an ownership transfer makes older
//!   bytes unreadable to everyone (no inherited history).
//! * step records: retain cumulative input provenance across turns, including
//!   the heard snapshots. Unknown legacy history taints later records; a timer
//!   turn cannot declassify an earlier private input. This is conservative
//!   whole-target dependency tracking, not information-flow analysis.
//!
//! Every refusal is the bare `permission_denied`, checked BEFORE existence so an
//! unknown and an inaccessible private item are indistinguishable.
use super::*;
#[cfg(feature = "private-ownership-foundation")]
use crate::heard;
use std::collections::BTreeSet;

#[cfg(feature = "private-ownership-foundation")]
const MAX_SOURCES: usize = 64;

/// `(source, kind, ownership epoch, local export revision)` captured at the
/// moment a read was authorized. A later revoke/rebind changes the revision.
#[cfg(feature = "private-ownership-foundation")]
pub(crate) type PrivateStamp = (String, String, u64, u64);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileProvenance {
    /// Unclassifiable bytes were (or may have been) mixed in. Never cleared.
    #[serde(default)]
    pub(super) tainted: bool,
    /// Every contribution's admission-time classification.
    #[serde(default)]
    pub(super) sources: Vec<surface_events::PrivateProvenance>,
    /// Digests of the file states the runtime itself produced: the committed
    /// state plus each currently staged state.
    #[serde(default)]
    pub(super) hashes: BTreeSet<String>,
}

#[cfg(feature = "private-ownership-foundation")]
fn deny() -> String {
    "permission_denied".into()
}

#[cfg(feature = "private-ownership-foundation")]
fn file_digest(encoded: &str) -> String {
    digest(encoded.as_bytes())
}

impl RuntimeService {
    /// Accumulate one materialized heard change. Call after `staged.changes`
    /// includes the new change. `before` is the staged file before the change.
    #[cfg(feature = "private-ownership-foundation")]
    pub(super) fn private_file_note(
        map: &mut BTreeMap<String, FileProvenance>,
        committed: &Runtime,
        staged: &StagedBoundary,
        before: Option<&str>,
        after: &str,
        prov: &surface_events::PrivateProvenance,
    ) {
        let entry = map.entry(heard::PATH.to_owned()).or_default();
        // Previous bytes must be absent or exactly a state we classified.
        if before.is_some_and(|b| !entry.hashes.contains(&file_digest(b))) {
            entry.tainted = true;
        }
        if !entry.sources.contains(prov) {
            if entry.sources.len() == MAX_SOURCES {
                entry.tainted = true;
            } else {
                entry.sources.push(prov.clone());
            }
        }
        let mut keep: BTreeSet<String> = staged
            .changes
            .iter()
            .filter(|c| c["method"] == "runtime.heard")
            .filter_map(|c| c["after"].as_str().map(file_digest))
            .collect();
        if let Some(file) = committed.files.files().get(heard::PATH) {
            keep.insert(file_digest(file));
        }
        keep.insert(file_digest(after));
        entry.hashes = keep;
    }

    /// Receiver read with private classification for the authenticated actor.
    /// `actor` is the authority-bound actor of this exact request.
    #[cfg(feature = "device")]
    pub(crate) fn receiver_read_for(
        &self,
        actor: &str,
        path: &str,
        offset: u64,
        limit: u64,
    ) -> Result<Value> {
        if self.state.browser_custody.contained {
            return Err("permission_denied".into());
        }
        #[cfg(feature = "private-ownership-foundation")]
        self.private_read_gate(actor, path)?;
        #[cfg(not(feature = "private-ownership-foundation"))]
        let _ = actor;
        let result = self.receiver_read(path, offset, limit);
        #[cfg(feature = "private-ownership-foundation")]
        if result.is_err() && self.private_unclassified_export_gate().is_err() {
            // Error replies intentionally have no private publication binding.
            // Encoding/range/existence can depend on private bytes; publish only
            // the same bare refusal as an unknown/inaccessible item. It remains
            // non-disclosing even if ownership changes before the error is sent.
            return Err(deny());
        }
        result
    }

    /// A stream admitted as public may NEVER acquire private authority later.
    /// Its samples, cursor and errors retain public semantics for that invocation.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn private_tail_sample_gate(
        &self,
        actor: &str,
        private_stream: bool,
    ) -> Result<Vec<PrivateStamp>> {
        if private_stream {
            self.private_tail_gate(actor)
        } else {
            self.private_unclassified_export_gate().map(|()| Vec::new())
        }
    }

    /// Classify the retained ordered append stream, not the current log files.
    /// Kept separate from transport authorization: callers still need a guarded
    /// streaming publication, method/path scope and current Authority.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn private_tail_gate(&self, actor: &str) -> Result<Vec<PrivateStamp>> {
        if self.state.browser_custody.contained {
            return Err(deny());
        }
        if self.private_unclassified_export_gate().is_ok() {
            return Ok(Vec::new());
        }
        // Even an empty/no-credit tail can disclose a cursor. Require a healthy
        // attributable current trace and refuse pending/unresolved/fault state.
        let mut stamps: BTreeSet<_> = self.private_status_gate(actor)?.into_iter().collect();
        let mut counts = BTreeMap::<u64, usize>::new();
        for step in self
            .store
            .record_heads()
            .iter()
            .filter_map(|r| r["step"].as_u64())
        {
            *counts.entry(step).or_default() += 1;
        }
        let mut end = 0;
        for &(next, index) in self.store.private_log_records() {
            if next <= end || next > self.store.log_highwater() {
                return Err(deny());
            }
            let record = self.store.record_heads().get(index).ok_or_else(deny)?;
            let step = record["step"].as_u64().ok_or_else(deny)?;
            // A boundary/legacy append has no step custody. Do not borrow a
            // later snapshot's provenance, even when its file bytes match.
            if record["status"] != "committed" || counts.get(&step) != Some(&1) {
                return Err(deny());
            }
            let provenance = self
                .state
                .private_step_provenance
                .get(&step)
                .ok_or_else(deny)?;
            stamps.extend(self.private_sources_authorized(actor, provenance)?);
            end = next;
        }
        if end != self.store.log_highwater() {
            return Err(deny());
        }
        Ok(stamps.into_iter().collect())
    }

    /// Whole-target status depends on the current committed trace, not a path.
    /// Unknown failures/pending work have no attributable output custody. They
    /// remain unavailable instead of borrowing the last successful turn's pins.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn private_status_gate(&self, actor: &str) -> Result<Vec<PrivateStamp>> {
        if self.state.browser_custody.contained {
            return Err(deny());
        }
        if self.private_unclassified_export_gate().is_ok() {
            return Ok(Vec::new());
        }
        let status = self.managed_status();
        if self.state.staged_boundary.is_some()
            || self.state.runtime.unresolved_attempt.is_some()
            || !self.store.is_healthy()
            || !status["error"].is_null()
            || status["pending"] != 0
        {
            return Err(deny());
        }
        let record = self.store.record_heads().last().ok_or_else(deny)?;
        let step = record["step"].as_u64().ok_or_else(deny)?;
        if record["status"] != "committed"
            || self.state.runtime.trace_id.as_ref() != record.get("trace_id")
            || self
                .store
                .record_heads()
                .iter()
                .filter(|r| r["step"].as_u64() == Some(step))
                .count()
                != 1
        {
            return Err(deny());
        }
        let provenance = self
            .state
            .private_step_provenance
            .get(&step)
            .ok_or_else(deny)?;
        self.private_sources_authorized(actor, provenance)
    }

    /// Fresh classification only. Does not bind a request; callers hold the
    /// per-target export fence and re-run this immediately before replying.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn private_read_gate(&self, actor: &str, path: &str) -> Result<Vec<PrivateStamp>> {
        if self.state.browser_custody.contained {
            return Err(deny());
        }
        if path == heard::PATH {
            return self.private_file_authorized(actor, path);
        }
        if let Some(step) = path.strip_prefix("@step/") {
            // Missing, malformed and legacy records share the private refusal:
            // probing an authorized prefix must not reveal record existence.
            let step = step.parse::<u64>().map_err(|_| deny())?;
            let entry = self
                .state
                .private_step_provenance
                .get(&step)
                .ok_or_else(deny)?;
            // Step numbers restart at code cuts. The paging receiver chooses
            // the first numeric match, so ambiguity MUST NOT use newer custody.
            if self
                .store
                .record_heads()
                .iter()
                .filter(|r| r["step"].as_u64() == Some(step))
                .count()
                != 1
            {
                return Err(deny());
            }
            return self.private_sources_authorized(actor, entry);
        }
        if self.private_unclassified_export_gate().is_ok() {
            return Ok(Vec::new());
        }
        self.private_derived_file_authorized(actor, path)
    }

    /// Classify a guest-derived file from the latest exact committed output,
    /// never an older matching snapshot. Unsupported/staged origins stay closed.
    #[cfg(feature = "private-ownership-foundation")]
    fn private_derived_file_authorized(
        &self,
        actor: &str,
        path: &str,
    ) -> Result<Vec<PrivateStamp>> {
        if !crate::valid_path(path)
            || !(path.starts_with("/data/") || path.starts_with("/logs/"))
            || self.state.staged_boundary.is_some()
            || self.state.runtime.unresolved_attempt.is_some()
            || !self.store.is_healthy()
        {
            return Err(deny());
        }
        let record = self.store.record_heads().last().ok_or_else(deny)?;
        let step = record["step"].as_u64().ok_or_else(deny)?;
        if record["status"] != "committed"
            || self.state.runtime.trace_id.as_ref() != record.get("trace_id")
            || self
                .store
                .record_heads()
                .iter()
                .filter(|r| r["step"].as_u64() == Some(step))
                .count()
                != 1
        {
            return Err(deny());
        }
        let provenance = self
            .state
            .private_step_provenance
            .get(&step)
            .ok_or_else(deny)?;
        // Bind the complete encoded file, including bytes outside the page.
        // Missing current/output paths share the same refusal as inaccessible.
        let current = self
            .receiver_snapshot()
            .files
            .files()
            .get(path)
            .ok_or_else(deny)?;
        let output = self.store.last_snapshots();
        let output = output.and_then(|s| s.file("output_files", path));
        if output.and_then(Value::as_str) != Some(current.as_str()) {
            return Err(deny());
        }
        self.private_sources_authorized(actor, provenance)
    }

    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn private_unclassified_export_gate(&self) -> Result<()> {
        if self.state.browser_custody.contained {
            return Err(deny());
        }
        if !self.state.private_bindings.is_empty()
            || !self.state.private_file_provenance.is_empty()
            || self
                .state
                .private_step_provenance
                .values()
                .any(|p| p.tainted || !p.sources.is_empty())
            || self
                .store
                .record_heads()
                .iter()
                .any(Self::record_has_private_content)
            || self
                .receiver_snapshot()
                .files
                .files()
                .contains_key(heard::PATH)
        {
            Err(deny())
        } else {
            Ok(())
        }
    }

    #[cfg(feature = "private-ownership-foundation")]
    pub(super) fn private_sources_authorized(
        &self,
        actor: &str,
        entry: &FileProvenance,
    ) -> Result<Vec<PrivateStamp>> {
        if entry.tainted {
            return Err(deny());
        }
        let mut stamps = Vec::new();
        for p in &entry.sources {
            // Exact current owner/kind/actor binding AND the contribution's own
            // epoch: never today's epoch applied to older bytes.
            let (epoch, revision) = self.private_check(&p.source, &p.kind, actor)?;
            if epoch != p.ownership_epoch || p.owner != self.heard_owner() {
                return Err(deny());
            }
            stamps.push((p.source.clone(), p.kind.clone(), epoch, revision));
        }
        Ok(stamps)
    }

    /// Conservative per-step accumulation, run while building the step inputs:
    /// every delivered private observation event must match a classified lease and every
    /// consumed heard change its staged classification; anything else taints.
    #[cfg(feature = "private-ownership-foundation")]
    pub(super) fn private_step_note(
        &self,
        next: &mut ServiceState,
        events: &[Value],
        context: &Value,
    ) {
        // Every journal includes full input/output file snapshots. Carry all
        // earlier dependencies, even when this turn only receives a timer.
        let mut entry = if let Some(previous) = self.store.record_heads().last() {
            previous["step"]
                .as_u64()
                .filter(|step| {
                    self.store
                        .record_heads()
                        .iter()
                        .filter(|r| r["step"].as_u64() == Some(*step))
                        .count()
                        == 1
                })
                .and_then(|step| self.state.private_step_provenance.get(&step))
                .cloned()
                .unwrap_or(FileProvenance {
                    tainted: true,
                    ..Default::default()
                })
        } else {
            FileProvenance::default()
        };
        // External boundary inputs have no retained private source custody.
        // Do not let a later guest copy/write launder them into classified output.
        entry.tainted |= context["boundary"].as_array().is_none_or(|b| !b.is_empty());
        if let Some(staged) = &next.staged_boundary {
            entry.tainted |= staged
                .changes
                .iter()
                .any(|c| c["method"] != "runtime.heard");
        }
        // Initial arbitrary data/log files have unknown origin. Only code and
        // the runtime-produced, hash-checked heard file can be classified here.
        for (path, file) in self.receiver_snapshot().files.files() {
            if path.starts_with("/code/") {
                continue;
            }
            if path == heard::PATH {
                if let Some(file_prov) = self.state.private_file_provenance.get(path) {
                    entry.tainted |=
                        file_prov.tainted || !file_prov.hashes.contains(&file_digest(file));
                    for p in &file_prov.sources {
                        if !entry.sources.contains(p) {
                            if entry.sources.len() == MAX_SOURCES {
                                entry.tainted = true;
                            } else {
                                entry.sources.push(p.clone());
                            }
                        }
                    }
                } else {
                    entry.tainted = true;
                }
            } else if self
                .store
                .last_snapshots()
                .and_then(|s| s.file("output_files", path))
                .and_then(Value::as_str)
                != Some(file.as_str())
            {
                entry.tainted = true;
            }
        }
        if let Some(previous) = self.store.last_snapshots() {
            if let Some(mut files) = previous.files("output_files") {
                entry.tainted |= files.any(|(path, value)| {
                    !path.starts_with("/code/")
                        && path != heard::PATH
                        && self
                            .receiver_snapshot()
                            .files
                            .files()
                            .get(path)
                            .map(String::as_str)
                            != value.as_str()
                });
            } else {
                entry.tainted = true;
            }
        }
        let mut add = |prov: Option<&surface_events::PrivateProvenance>| match prov {
            Some(p) if !entry.sources.contains(p) => {
                if entry.sources.len() == MAX_SOURCES {
                    entry.tainted = true;
                } else {
                    entry.sources.push(p.clone());
                }
            }
            Some(_) => {}
            None => entry.tainted = true,
        };
        for event in events {
            if event["kind"]
                .as_str()
                .is_some_and(crate::catalog::private_kind)
            {
                add(self
                    .state
                    .private_events
                    .values()
                    .find(|lease| lease.event == *event)
                    .and_then(|lease| lease.provenance.as_ref()));
            }
        }
        if let Some(staged) = &next.staged_boundary {
            for change in staged
                .changes
                .iter()
                .filter(|c| c["method"] == "runtime.heard")
            {
                add(change["audit_id"]
                    .as_str()
                    .and_then(|id| next.staged_heard_provenance.get(id)));
            }
        }
        if entry.sources.len() > MAX_SOURCES {
            entry.tainted = true;
        }
        next.private_step_provenance
            .insert(next.runtime.step, entry);
    }

    #[cfg(feature = "private-ownership-foundation")]
    pub(super) fn record_has_private_content(record: &Value) -> bool {
        let private = |v: &Value| {
            v.as_array().is_some_and(|events| {
                events
                    .iter()
                    .any(|e| e["kind"].as_str().is_some_and(crate::catalog::private_kind))
            })
        };
        private(&record["events"])
            || record["boundary"].as_array().is_some_and(|changes| {
                changes
                    .iter()
                    .any(|c| c["method"] == "runtime.heard" || c["path"] == heard::PATH)
            })
    }

    #[cfg(feature = "private-ownership-foundation")]
    fn private_file_authorized(&self, actor: &str, path: &str) -> Result<Vec<PrivateStamp>> {
        let entry = self
            .state
            .private_file_provenance
            .get(path)
            .ok_or_else(deny)?;
        if entry.tainted || entry.sources.is_empty() {
            return Err(deny());
        }
        let file = self
            .receiver_snapshot()
            .files
            .files()
            .get(path)
            .ok_or_else(deny)?;
        if !entry.hashes.contains(&file_digest(file)) {
            return Err(deny());
        }
        self.private_sources_authorized(actor, entry)
    }
}
