//! Durable manage mutation coordinator. Only the authenticated device
//! handler may admit/apply these requests; this is not an authorization API.
use super::*;

#[path = "../receiver_action_dispatch.rs"]
mod action_dispatch;
#[path = "../receiver_control.rs"]
mod control;
#[cfg(test)]
#[path = "../receiver_tests.rs"]
mod tests;

const LEDGER_LIMIT: usize = 4096;
const PENDING_LIMIT: usize = 256;
const PENDING_BYTES: usize = 4 * 1024 * 1024;

/// One immutable committed record, never authorization or snapshot metadata.
/// Bound retained extra memory independently of the complete WAL history.
pub(crate) struct RecordReadCache {
    index: usize,
    bytes: std::sync::Arc<Vec<u8>>,
}
const RECORD_READ_CACHE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReceiverState {
    #[serde(default)]
    active_step: Option<String>,
    #[serde(default)]
    retired_wakes: Vec<Value>,
    #[serde(default)]
    cancellations: BTreeMap<String, ReceiverCancellation>,
    #[serde(default)]
    rejected_actions: BTreeMap<String, ReceiverRejectedAction>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    incoming_actions: BTreeMap<String, action_dispatch::IncomingAction>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    incoming_action_aliases: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    action_events: Vec<Value>,
    #[serde(default, skip_serializing_if = "zero_action_offset")]
    action_events_ack: usize,
    operations: BTreeMap<String, ReceiverOperation>,
    pending: Vec<String>,
    messages: BTreeMap<String, String>,
    audit: Vec<Value>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiverOperation {
    #[serde(default)]
    response: Option<Value>,
    /// Local durable custody only; absent historical rows cannot attest which
    /// trace a numeric step belongs to. Never changes the frozen wire receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completed_trace: Option<Value>,
    /// Exact journal and classification retained atomically with completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    private_completion: Option<(String, private_read::FileProvenance)>,
    intent: String,
    request: Value,
    scope: ReceiptScope,
    receipt: Value,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiverCancellation {
    request: Value,
    receipt: Value,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiverRejectedAction {
    request: Value,
    accept: Value,
}

fn zero_action_offset(offset: &usize) -> bool {
    *offset == 0
}

impl ReceiverState {
    pub(super) fn is_pristine_for_work_retirement(&self) -> bool {
        self.active_step.is_none()
            && self.retired_wakes.is_empty()
            && self.ledger_len() == 0
            && self.pending.is_empty()
            && self.messages.is_empty()
            && self.audit.is_empty()
            && self.action_events.is_empty()
            && self.action_events_ack == 0
    }
    fn ledger_len(&self) -> usize {
        self.operations.len()
            + self.cancellations.len()
            + self.rejected_actions.len()
            + self.incoming_actions.len()
            + self.incoming_action_aliases.len()
    }
    pub(super) fn validate(&self) -> Result<()> {
        if self.ledger_len() > LEDGER_LIMIT
            || self.pending.len() > PENDING_LIMIT
            || self.retired_wakes.len() > LEDGER_LIMIT
            || self.action_events.len() > LEDGER_LIMIT
            || self.action_events_ack > self.action_events.len()
        {
            return Err("invalid recovered receiver bounds".into());
        }
        for (id, saved) in &self.rejected_actions {
            validate("hub-request", &saved.request)?;
            validate("action-accept", &saved.accept)?;
            let action = &saved.request["params"]["action"];
            if saved.request["method"] != "hub.actions"
                || saved.request["correlation_id"] != *id
                || saved.accept["id"] != action["id"]
                || saved.accept["correlation_id"] != action["correlation_id"]
                || saved.accept["accepted"] != false
                || saved.accept["error"]["code"] != "deadline_exceeded"
                || self.operations.contains_key(id)
                || self.cancellations.contains_key(id)
            {
                return Err("invalid recovered action rejection".into());
            }
        }
        for (id, saved) in &self.cancellations {
            validate("hub-request", &saved.request)?;
            validate("hub-mutation-receipt", &saved.receipt)?;
            if saved.request["method"] != "hub.cancel"
                || saved.request["correlation_id"] != *id
                || saved.request["params"]["operation_id"] != saved.receipt["operation_id"]
                || saved.receipt["state"] != "cancelled"
                || self.operations.contains_key(id)
            {
                return Err("invalid recovered cancellation".into());
            }
        }
        let mut queued = std::collections::BTreeSet::new();
        let mut bytes = 0usize;
        for id in &self.pending {
            let saved = self
                .operations
                .get(id)
                .ok_or("missing receiver operation")?;
            if !queued.insert(id) || saved.receipt["state"] != "queued" {
                return Err("invalid receiver queue".into());
            }
            bytes = bytes
                .checked_add(cbor(&saved.request)?.len())
                .ok_or("receiver byte overflow")?;
        }
        if bytes > PENDING_BYTES {
            return Err("invalid recovered receiver byte bound".into());
        }
        for (id, saved) in &self.operations {
            validate("hub-request", &saved.request)?;
            validate("hub-mutation-receipt", &saved.receipt)?;
            if let Some(trace) = &saved.completed_trace {
                validate("correlation-id", trace)?;
                if !is_step_method(&saved.scope.method) || saved.receipt["state"] != "applied" {
                    return Err("invalid completed trace custody".into());
                }
            }
            if let Some(response) = &saved.response {
                validate("hub-step-result", response)?;
                if !is_step_method(&saved.scope.method)
                    || response["receipt"] != saved.receipt
                    || saved.receipt["state"] == "queued"
                {
                    return Err("invalid recovered step response".into());
                }
            } else if is_step_method(&saved.scope.method) && saved.receipt["state"] != "queued" {
                return Err("missing recovered step response".into());
            }
            if saved.request["correlation_id"] != *id
                || saved.receipt["operation_id"] != *id
                || saved.intent != receiver_intent(&saved.request)?
                || saved.scope != receiver_scope(&saved.request)
                || (saved.receipt["state"] == "queued") != queued.contains(id)
            {
                return Err("invalid recovered receiver receipt binding".into());
            }
        }
        if let Some(id) = &self.active_step
            && (self.pending.first() != Some(id)
                || !self
                    .operations
                    .get(id)
                    .is_some_and(|op| is_step_method(&op.scope.method)))
        {
            return Err("invalid recovered active step".into());
        }
        for event in &self.retired_wakes {
            validate("event", event)?;
            let id = event["correlation_id"]
                .as_str()
                .ok_or("invalid retired wake")?;
            if !matches!(
                event["kind"].as_str(),
                Some("runtime.manage_step" | "runtime.debug_step")
            ) || event["payload"] != json!({})
                || !self.operations.get(id).is_some_and(|op| {
                    step_event(&op.scope.method) == event["kind"].as_str()
                        && matches!(op.receipt["state"].as_str(), Some("failed" | "cancelled"))
                })
            {
                return Err("invalid recovered retired wake".into());
            }
        }
        Ok(())
    }
}

pub(crate) fn receiver_scope(request: &Value) -> ReceiptScope {
    let context = if matches!(
        request["method"].as_str(),
        Some("manage.write" | "debug.write" | "hub.inbox")
    ) {
        &request["params"]
    } else {
        &request["context"]
    };
    ReceiptScope {
        actor: context["actor"].as_str().unwrap_or_default().into(),
        ticket: context["ticket"].as_str().map(str::to_owned),
        method: request["method"].as_str().unwrap_or_default().into(),
    }
}

// Retired names are accepted only when validating/reading original WAL custody.
// Admission below accepts canonical names only; old queued work never executes
// under newly inferred authority or a changed snapshot hash algorithm.
fn is_step_method(method: &str) -> bool {
    step_event(method).is_some()
}
fn step_event(method: &str) -> Option<&'static str> {
    match method {
        "manage.step" => Some("runtime.manage_step"),
        "debug.step" => Some("runtime.debug_step"),
        _ => None,
    }
}

fn receiver_intent(request: &Value) -> Result<String> {
    Ok(digest(&cbor(
        &json!({"method":request["method"],"target":request["target"],
        "params":request["params"],"context":request["context"]}),
    )?))
}

fn mutation_receipt(id: &str, state: &str, step: Option<u64>, error: Option<&str>) -> Value {
    json!({"operation_id":id,"state":state,"step":step,
        "error":error.map(|code| json!({"code":code,"message":code,"retryable":false}))})
}

impl RuntimeService {
    pub(crate) fn receiver_pending_len(&self) -> usize {
        self.state.receiver.pending.len()
    }

    pub(crate) fn receiver_contains(&self, id: &str) -> bool {
        self.state.receiver.operations.contains_key(id)
            || self.state.receiver.cancellations.contains_key(id)
            || self.state.receiver.rejected_actions.contains_key(id)
            || self.state.receiver.incoming_actions.contains_key(id)
            || self.state.receiver.incoming_action_aliases.contains_key(id)
    }

    /// A live action has no acceptance until the authenticated adapter replies.
    pub(crate) fn receiver_action_admit(
        &mut self,
        request: &Value,
        generations: (u64, u64),
    ) -> Result<Option<Value>> {
        self.expire_receiver_actions()?;
        let id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?;
        let action = &request["params"]["action"];
        let canonical = self
            .state
            .receiver
            .incoming_action_aliases
            .get(id)
            .map(String::as_str)
            .unwrap_or(id);
        if let Some(saved) = self.state.receiver.rejected_actions.get(canonical) {
            return if receiver_intent(&saved.request)? == receiver_intent(request)? {
                Ok(Some(saved.accept.clone()))
            } else {
                Err("conflict".into())
            };
        }
        if let Some(result) = self.receiver_action_replay(request)? {
            return Ok(result);
        }
        if self.receiver_contains(id)
            || self.managed_contains_lifecycle_operation(id)
            || self.receiver_snapshot().ledger["actions"]
                .contains(action["id"].as_str().ok_or("invalid_argument")?)
        {
            return Err("conflict".into());
        }
        for (canonical, saved) in &self.state.receiver.rejected_actions {
            if saved.request["params"]["action"]["id"] == action["id"] {
                if receiver_intent(&saved.request)? != receiver_intent(request)? {
                    return Err("conflict".into());
                }
                if self.state.receiver.ledger_len() >= LEDGER_LIMIT {
                    return Err("resource_exhausted".into());
                }
                let accept = saved.accept.clone();
                let mut next = self.state.clone();
                next.receiver
                    .incoming_action_aliases
                    .insert(id.into(), canonical.clone());
                Self::incoming_capacity(&next)?;
                self.commit_receiver(next)?;
                return Ok(Some(accept));
            }
        }
        if self.state.receiver.ledger_len() >= LEDGER_LIMIT {
            return Err("resource_exhausted".into());
        }
        let now = self.supervised_now()?;
        if action["deadline"].as_u64().ok_or("invalid_argument")? > now {
            return self
                .receiver_action_queue(request, generations)
                .map(|()| None);
        }
        let accept = json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":false,
            "error":{"code":"deadline_exceeded","message":"Runtime deadline expired before admission","retryable":false}});
        let mut next = self.state.clone();
        next.receiver.rejected_actions.insert(
            id.into(),
            ReceiverRejectedAction {
                request: request.clone(),
                accept: accept.clone(),
            },
        );
        Self::incoming_capacity(&next)?;
        self.commit_receiver(next)?;
        Ok(Some(accept))
    }

    pub(crate) fn receiver_receipt_for(
        &self,
        id: &str,
        actor: &str,
        ticket: Option<&str>,
    ) -> Option<(String, Value)> {
        if let Some(found) = self.receiver_action_receipt(id, actor, ticket) {
            return Some(found);
        }
        if let Some(saved) = self.state.receiver.cancellations.get(id) {
            let scope = receiver_scope(&saved.request);
            return (scope.actor == actor && scope.ticket.as_deref() == ticket)
                .then(|| (scope.method, saved.receipt.clone()));
        }
        let saved = self.state.receiver.operations.get(id)?;
        if saved.scope.actor != actor || saved.scope.ticket.as_deref() != ticket {
            return None;
        }
        Some((saved.scope.method.clone(), saved.receipt.clone()))
    }

    /// One committed materialized snapshot: staged changes already live in the
    /// WAL, while the base remains journal-derived for exact next-step replay.
    pub(crate) fn receiver_snapshot(&self) -> &Runtime {
        self.state
            .staged_boundary
            .as_ref()
            .map(|s| &s.runtime)
            .unwrap_or(&self.state.runtime)
    }

    fn receiver_record_bytes(&self, step: u64) -> Result<std::sync::Arc<Vec<u8>>> {
        // DurableStore only appends records; a reopened service starts with an
        // empty cache. Bind to the journal index (steps can repeat after cuts).
        let (index, record) = self
            .store
            .record_heads()
            .iter()
            .enumerate()
            .find(|(_, r)| r["step"].as_u64() == Some(step))
            .ok_or("not_found")?;
        if record["version"] == guest_read::VERSION {
            return Err("permission_denied".into());
        }
        let mut cache = self
            .receiver_record_cache
            .lock()
            .map_err(|_| "unavailable")?;
        if let Some(cached) = cache.as_ref().filter(|c| c.index == index) {
            return Ok(cached.bytes.clone());
        }
        *cache = None;
        let record = self.store.record(index).ok_or("not_found")?;
        let bytes = std::sync::Arc::new(serde_json::to_vec(&record).map_err(|e| e.to_string())?);
        if bytes.capacity() <= RECORD_READ_CACHE_BYTES {
            *cache = Some(RecordReadCache {
                index,
                bytes: bytes.clone(),
            });
        }
        Ok(bytes)
    }

    pub(crate) fn receiver_read(&self, path: &str, offset: u64, limit: u64) -> Result<Value> {
        let runtime = self.receiver_snapshot();
        // Path grants do not authorize private archive or inbox disclosure.
        if guest_read::selected(&runtime.manifest)
            && (path.starts_with("@step/") || path == "/data/inbox.jsonl")
        {
            return Err("permission_denied".into());
        }
        if limit == 0 || limit > 65536 {
            return Err("invalid_argument".into());
        }
        let raw = if let Some(step) = path.strip_prefix("@step/") {
            if step.is_empty()
                || !step.bytes().all(|c| c.is_ascii_digit())
                || (step.len() > 1 && step.starts_with('0'))
            {
                return Err("permission_denied".into());
            }
            let step: u64 = step.parse().map_err(|_| "invalid_argument")?;
            self.receiver_record_bytes(step)?
        } else {
            if !crate::valid_path(path)
                || !(path.starts_with("/data/") || path.starts_with("/logs/"))
            {
                return Err("permission_denied".into());
            }
            std::sync::Arc::new(
                hex::decode(runtime.files.files().get(path).ok_or("not_found")?)
                    .map_err(|e| e.to_string())?,
            )
        };
        let text = std::str::from_utf8(&raw).map_err(|_| "invalid_argument")?;
        let start = usize::try_from(offset).map_err(|_| "invalid_argument")?;
        if start > raw.len() || !text.is_char_boundary(start) {
            return Err("invalid_argument".into());
        }
        let mut end = start.saturating_add(limit as usize).min(raw.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        if end == start && start < raw.len() {
            return Err("invalid_argument".into());
        }
        Ok(
            json!({"step":Self::last_step(&self.state),"snapshot_hash":runtime.files.tree_hash()?,
            "text":&text[start..end],"next_offset":end,"eof":end==raw.len()}),
        )
    }

    /// Must be called under fresh exact router/actor/ticket authority. Admission
    /// and queued receipt are one frame, and a failed commit publishes neither.
    pub(crate) fn receiver_admit(&mut self, request: &Value) -> Result<Value> {
        validate("hub-request", request).map_err(|_| "invalid_argument")?;
        let method = request["method"].as_str().ok_or("invalid_argument")?;
        if !matches!(
            method,
            "manage.write" | "hub.inbox" | "manage.pause" | "manage.step"
        ) {
            return Err("invalid_argument".into());
        }
        if request["target"] != self.state.runtime.manifest["id"] {
            return Err("permission_denied".into());
        }
        let id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?;
        let intent = receiver_intent(request)?;
        if let Some(saved) = self.state.receiver.operations.get(id) {
            return if saved.intent == intent {
                Ok(saved.receipt.clone())
            } else {
                Err("conflict".into())
            };
        }
        if self.managed_contains_lifecycle_operation(id) || self.receiver_contains(id) {
            return Err("conflict".into());
        }
        if self.state.receiver.ledger_len() >= LEDGER_LIMIT
            || self.state.receiver.pending.len() >= PENDING_LIMIT
        {
            return Err("resource_exhausted".into());
        }
        let used = self
            .state
            .receiver
            .pending
            .iter()
            .try_fold(0usize, |n, id| {
                Ok::<_, String>(n + cbor(&self.state.receiver.operations[id].request)?.len())
            })?;
        if used.saturating_add(cbor(request)?.len()) > PENDING_BYTES {
            return Err("resource_exhausted".into());
        }
        match method {
            "manage.pause" => (),
            "manage.step" => {
                if !self.managed_paused() {
                    return Err("conflict".into());
                }
            }
            "manage.write" => {
                let path = request["params"]["path"]
                    .as_str()
                    .ok_or("invalid_argument")?;
                if !crate::valid_path(path)
                    || !path.starts_with("/data/")
                    || crate::filesystem::reserved_collision(path)
                    || path.starts_with("/data/runtime/")
                {
                    return Err("permission_denied".into());
                }
                if request["params"]["text"]
                    .as_str()
                    .ok_or("invalid_argument")?
                    .len()
                    > 65536
                {
                    return Err("resource_exhausted".into());
                }
                if request["params"]["expected_hash"]
                    != self.receiver_snapshot().files.tree_hash()?
                {
                    return Err("conflict".into());
                }
            }
            "hub.inbox" => {
                let message = &request["params"]["message"];
                Self::refuse_work_llm_inbox(&self.state, &message["event"])?;
                if message["sender"] != message["event"]["source"]
                    || message["event"]["kind"].as_str().is_none_or(|k| {
                        k.starts_with("runtime.")
                            || k == "action.outcome"
                            || crate::catalog::private_store_kind(k)
                    })
                {
                    return Err("permission_denied".into());
                }
                if serde_json::to_vec(message)
                    .map_err(|e| e.to_string())?
                    .len()
                    > 65536
                {
                    return Err("resource_exhausted".into());
                }
                let message_id = message["id"].as_str().ok_or("invalid_argument")?;
                let hash = digest(&cbor(message)?);
                if self
                    .state
                    .receiver
                    .messages
                    .get(message_id)
                    .is_some_and(|old| old != &hash)
                {
                    return Err("conflict".into());
                }
            }
            _ => unreachable!(),
        }
        let mut next = self.state.clone();
        let receipt = mutation_receipt(id, "queued", None, None);
        if method == "hub.inbox" {
            let message = &request["params"]["message"];
            next.receiver.messages.insert(
                message["id"].as_str().unwrap().into(),
                digest(&cbor(message)?),
            );
        }
        next.receiver.operations.insert(
            id.into(),
            ReceiverOperation {
                response: None,
                completed_trace: None,
                private_completion: None,
                intent,
                request: request.clone(),
                scope: receiver_scope(request),
                receipt: receipt.clone(),
            },
        );
        next.receiver.pending.push(id.into());
        let scope = receiver_scope(request);
        let hash = self.receiver_snapshot().files.tree_hash()?;
        next.receiver.audit.push(json!({"operation_id":id,"actor":scope.actor,"ticket":scope.ticket,
            "method":method,"target":request["target"],"step":Self::last_step(&next),"before_hash":hash,"after_hash":hash,"outcome":"queued"}));
        self.commit_receiver(next)?;
        Ok(receipt)
    }

    pub(crate) fn receiver_pending(&self) -> Option<Value> {
        #[cfg(feature = "native-engine")]
        if self.detached_execution {
            return None;
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return None;
        }
        self.state
            .receiver
            .pending
            .first()
            .map(|id| self.state.receiver.operations[id].request.clone())
    }

    /// Call under the ORIGINAL operation's fresh authority. The callback is
    /// sampled immediately before publication (including after candidate work).
    pub(crate) fn receiver_apply(
        &mut self,
        id: &str,
        authorized: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        #[cfg(feature = "native-engine")]
        if self.detached_execution {
            return Err("unavailable".into());
        }
        if self.state.receiver.pending.first().map(String::as_str) != Some(id) {
            return Err("conflict".into());
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("unavailable".into());
        }
        let request = self.state.receiver.operations[id].request.clone();
        let before = self.receiver_snapshot().files.tree_hash()?;
        let mut next = self.state.clone();
        let outcome = authorized()
            .and_then(|()| {
                if request["method"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("debug."))
                {
                    Err("permission_denied".into())
                } else {
                    Self::receiver_stage(&mut next, &request)
                }
            })
            .and_then(|()| authorized());
        let error = outcome.as_ref().err().map(|e| match e.as_str() {
            "permission_denied" => "permission_denied",
            "conflict" => "conflict",
            "resource_exhausted" => "resource_exhausted",
            _ => "unavailable",
        });
        if error.is_some() {
            next = self.state.clone();
        }
        let after = next
            .staged_boundary
            .as_ref()
            .map(|s| &s.runtime)
            .unwrap_or(&next.runtime)
            .files
            .tree_hash()?;
        next.receiver.pending.remove(0);
        let step = Self::last_step(&next);
        let saved = next.receiver.operations.get_mut(id).unwrap();
        saved.receipt = mutation_receipt(
            id,
            if error.is_some() { "failed" } else { "applied" },
            error.is_none().then_some(step),
            error,
        );
        if is_step_method(&saved.scope.method) {
            saved.response = Some(json!({"step":step,"receipt":saved.receipt}));
        }
        next.receiver.audit.push(json!({"operation_id":id,"actor":saved.scope.actor,"ticket":saved.scope.ticket,
            "method":saved.scope.method,"target":request["target"],"step":step,"before_hash":before,"after_hash":after,"outcome":saved.receipt["state"]}));
        Self::receiver_retire_step(&mut next, id)?;
        self.commit_receiver(next)
    }

    pub(crate) fn receiver_cancel_request(&mut self, request: &Value) -> Result<Value> {
        validate("hub-request", request).map_err(|_| "invalid_argument")?;
        if request["method"] != "hub.cancel"
            || request["target"] != self.state.runtime.manifest["id"]
        {
            return Err("invalid_argument".into());
        }
        let id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?;
        if let Some(saved) = self.state.receiver.cancellations.get(id) {
            return if receiver_intent(&saved.request)? == receiver_intent(request)? {
                Ok(saved.receipt.clone())
            } else {
                Err("conflict".into())
            };
        }
        if self.receiver_contains(id) || self.managed_contains_lifecycle_operation(id) {
            return Err("conflict".into());
        }
        if self.state.receiver.ledger_len() >= LEDGER_LIMIT {
            return Err("resource_exhausted".into());
        }
        let scope = receiver_scope(request);
        let (mut next, receipt) = self.stage_receiver_cancel(
            request["params"]["operation_id"]
                .as_str()
                .ok_or("invalid_argument")?,
            &scope.actor,
            scope.ticket.as_deref(),
        )?;
        next.receiver.cancellations.insert(
            id.into(),
            ReceiverCancellation {
                request: request.clone(),
                receipt: receipt.clone(),
            },
        );
        self.commit_receiver(next)?;
        Ok(receipt)
    }

    #[cfg(test)]
    pub(crate) fn receiver_cancel(
        &mut self,
        id: &str,
        actor: &str,
        ticket: Option<&str>,
    ) -> Result<Value> {
        let (next, receipt) = self.stage_receiver_cancel(id, actor, ticket)?;
        self.commit_receiver(next)?;
        Ok(receipt)
    }

    fn stage_receiver_cancel(
        &mut self,
        id: &str,
        actor: &str,
        ticket: Option<&str>,
    ) -> Result<(ServiceState, Value)> {
        if let Some(result) = self.stage_incoming_action_cancel(id, actor, ticket)? {
            return Ok(result);
        }
        let saved = self
            .state
            .receiver
            .operations
            .get(id)
            .filter(|s| s.scope.actor == actor && s.scope.ticket.as_deref() == ticket)
            .ok_or("not_found")?;
        if saved.receipt["state"] != "queued"
            || (self.state.receiver.active_step.as_deref() == Some(id)
                && self.state.runtime.unresolved_attempt.is_some())
        {
            return Err("conflict".into());
        }
        let mut next = self.state.clone();
        let receipt = mutation_receipt(id, "cancelled", None, None);
        next.receiver.operations.get_mut(id).unwrap().receipt = receipt.clone();
        if is_step_method(&saved.scope.method) {
            next.receiver.operations.get_mut(id).unwrap().response =
                Some(json!({"step":Self::last_step(&next),"receipt":receipt}));
        }
        next.receiver.pending.retain(|pending| pending != id);
        let hash = self.receiver_snapshot().files.tree_hash()?;
        next.receiver.audit.push(json!({"operation_id":id,"actor":actor,"ticket":ticket,"method":saved.scope.method,
            "target":saved.request["target"],"step":Self::last_step(&next),"before_hash":hash,"after_hash":hash,"outcome":"cancelled"}));
        Self::receiver_retire_step(&mut next, id)?;
        Ok((next, receipt))
    }

    pub(super) fn receiver_stage(next: &mut ServiceState, request: &Value) -> Result<()> {
        if request["method"] == "hub.inbox" {
            Self::refuse_work_llm_inbox(next, &request["params"]["message"]["event"])?;
            Self::check_work_event(next, &request["params"]["message"]["event"])?;
            Self::check_work_assignment_ingress(next, &request["params"]["message"]["event"])?;
        }
        if request["method"] == "manage.pause" {
            next.managed.as_mut().ok_or("permission_denied")?.paused = true;
            return Ok(());
        }
        if request["method"] == "manage.step" {
            return Err("unavailable".into());
        }
        if next.runtime.sealed {
            return Err("unavailable".into());
        }
        let original = next;
        let mut candidate = original.clone();
        let next = &mut candidate;
        let mut staged = next
            .staged_boundary
            .take()
            .unwrap_or_else(|| StagedBoundary {
                changes: Vec::new(),
                runtime: next.runtime.clone(),
            });
        let runtime = &mut staged.runtime;
        let scope = receiver_scope(request);
        let method = scope.method.as_str();
        let (path, after, wake) = if method == "manage.write" {
            if request["params"]["expected_hash"] != runtime.files.tree_hash()? {
                return Err("conflict".into());
            }
            (
                request["params"]["path"].as_str().unwrap(),
                hex::encode(request["params"]["text"].as_str().unwrap().as_bytes()),
                None,
            )
        } else {
            let message = &request["params"]["message"];
            let messages = crate::boundary::inbox_shared(&runtime.files, runtime.contract_profile)?;
            if let Some(existing) = messages.iter().find(|m| m["id"] == message["id"]) {
                let mut delivery = existing.clone();
                delivery
                    .as_object_mut()
                    .ok_or("invalid inbox")?
                    .remove("index");
                if delivery != *message {
                    return Err("conflict".into());
                }
                next.staged_boundary = Some(staged);
                return Ok(());
            }
            let index = u64::try_from(messages.len()).map_err(|_| "resource_exhausted")?;
            let mut line = message.clone();
            line["index"] = json!(index);
            let mut raw = hex::decode(
                runtime
                    .files
                    .files()
                    .get("/data/inbox.jsonl")
                    .map(String::as_str)
                    .unwrap_or(""),
            )
            .map_err(|e| e.to_string())?;
            raw.extend(serde_json::to_vec(&line).map_err(|e| e.to_string())?);
            raw.push(b'\n');
            (
                "/data/inbox.jsonl",
                hex::encode(raw),
                Some((
                    index,
                    message["id"].clone(),
                    message["event"]["correlation_id"].clone(),
                )),
            )
        };
        let change = json!({"actor":scope.actor,"ticket":scope.ticket,"target":request["target"],"audit_id":request["correlation_id"],
            "method":method,"path":path,"before":runtime.files.files().get(path),"after":after});
        runtime.apply_boundary_changes(std::slice::from_ref(&change))?;
        if let Some((index, id, correlation)) = wake {
            let seq = runtime.next_source_seq;
            runtime.next_source_seq = seq.checked_add(1).ok_or("resource_exhausted")?;
            next.router.enqueue(json!({"source":runtime.manifest["id"],"kind":"runtime.inbox","seq":seq,"logical_time":runtime.time,
                "payload":{"index":index,"id":id},"correlation_id":correlation})).map_err(|_| "resource_exhausted")?;
            next.runtime.next_source_seq = runtime.next_source_seq;
        }
        staged.changes.push(change);
        next.staged_boundary = Some(staged);
        if method == "hub.inbox" {
            inbox_admission::check(next, method).map_err(|_| "resource_exhausted")?;
        }
        *original = candidate;
        Ok(())
    }

    fn commit_receiver(&mut self, next: ServiceState) -> Result<()> {
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(())
    }
}
