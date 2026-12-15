//! Opt-in Aurora worker transport, not ticket admission or promotion authority.
//!
//! The embedding must admit the ticket, reserve bounded in-flight spending and
//! provision a source-only worker profile before calling submit. Aurora's cost
//! accounting and runtime cap are defense in depth, NOT a hard spending fence.
//! No worker lease is claimed here: Aurora's dispatcher owns execution and runs.
use crate::{AdapterError, SignedSourceJob};
use reqwest::{Method, blocking::Client};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read};

// Signed disclosure plus card/run completion projections, still finite.
const MAX_BYTES: usize = 1_048_576;
const MAX_PATCH: usize = 65_536;

/// Immutable, source-only projection from an already admitted ticket. Keep the
/// original value durably before I/O; recreating it with a new deadline is work
/// admission, not transport recovery. No raw context or private-store payloads.
#[derive(Clone, Debug)]
pub struct WorkerJob(Value);
impl WorkerJob {
    pub fn from_admitted(value: Value) -> Result<Self, AdapterError> {
        closed(
            &value,
            &[
                "ticket",
                "revision",
                "target",
                "base",
                "source",
                "goal",
                "acceptance",
                "edit_paths",
                "admitted_unix_ms",
                "deadline_unix_ms",
                "spend_microunits",
                "currency",
            ],
        )?;
        hex(text(&value, "ticket")?, 32)?;
        let target = text(&value, "target")?;
        hex(target.strip_prefix("coglet:").ok_or_else(invalid)?, 64)?;
        hex(text(&value, "base")?, 64)?;
        positive(&value, "revision")?;
        let start = value["admitted_unix_ms"].as_u64().ok_or_else(invalid)?;
        let end = positive(&value, "deadline_unix_ms")?;
        if end > i64::MAX as u64 || end.saturating_sub(start) < 1000 {
            return Err(invalid());
        }
        // USD only: never silently convert a ticket's currency.
        if value["currency"] != "USD" {
            return Err(invalid());
        }
        // Aurora persists USD as NUMERIC(12, 4). Refuse sub-quantum
        // budgets instead of rounding up the admitted spending ceiling, or
        // letting a small positive amount become zero and trip its breaker.
        let spend = positive(&value, "spend_microunits")?;
        if spend > 1_000_000_000 || !spend.is_multiple_of(100) {
            return Err(invalid());
        }
        closed(&value["source"], &["repo", "revision"])?;
        bounded_text(text(&value["source"], "repo")?, 256)?;
        hex(text(&value["source"], "revision")?, 64)?;
        bounded_text(text(&value, "goal")?, 1024)?;
        strings(&value["acceptance"], 1, 16, |s| bounded_text(s, 1024))?;
        strings(&value["edit_paths"], 1, 32, path)?;
        if serde_json::to_vec(&value).map_err(|_| invalid())?.len() > 16_384 {
            return Err(invalid());
        }
        Ok(Self(value))
    }
    pub fn value(&self) -> &Value {
        &self.0
    }
    pub fn digest(&self) -> String {
        // Hash explicitly ordered fields, independent of serde_json feature
        // unification (preserve_order versus the ordinary sorted map).
        let keys = [
            "ticket",
            "revision",
            "target",
            "base",
            "goal",
            "acceptance",
            "edit_paths",
            "admitted_unix_ms",
            "deadline_unix_ms",
            "spend_microunits",
            "currency",
        ];
        let mut values: Vec<&Value> = keys.iter().map(|k| &self.0[k]).collect();
        values.extend([&self.0["source"]["repo"], &self.0["source"]["revision"]]);
        digest(&serde_json::to_vec(&values).expect("JSON values"))
    }
    pub fn card_id(&self) -> String {
        format!("t_{}", &self.digest()[..16])
    }
    pub fn idempotency_key(&self) -> String {
        format!("factory-worker:{}", self.digest())
    }
    fn remaining(&self, now: u64) -> Result<u64, AdapterError> {
        let remaining = self.0["deadline_unix_ms"]
            .as_u64()
            .unwrap()
            .saturating_sub(now);
        if remaining < 1000 {
            return Err(AdapterError::Conflict("worker deadline exhausted".into()));
        }
        Ok((remaining / 1000).min(2700))
    }
    fn body(&self) -> String {
        format!(
            "Source-only Factory work. Do not promote, sign, deploy, land code, create cards, or read /data or private stores. Use only the authorized immutable source below; context references confer no access. Stop at the original deadline; never renew it. Return a source patch, not gate claims or a success summary. Complete with metadata.factory_candidate containing exactly request_sha256, ticket, revision, target, base, run_id (your actual Aurora run UUID), and files (map of /code/<relative path> to lowercase hex bytes or null for deletion). All paths must lie under edit_paths. Limit 32 files and 65536 decoded bytes. A candidate is untrusted until independently built and gated.\nrequest_sha256={}\n{}",
            self.digest(),
            self.0
        )
    }
}

/// Worker-produced source bytes, NEVER build/gate/signing authority. Feed these
/// through the embedding's source custody, trusted builder and promotion gates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerCandidate {
    pub run_id: String,
    pub files: BTreeMap<String, Option<Vec<u8>>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerStatus {
    Pending,
    Candidate(WorkerCandidate),
    Failed,
    /// No more candidate publication. This does NOT certify worker quiescence
    /// or release an in-flight reservation; cancellation is not implemented.
    Expired,
}

type ExchangeGuard = std::sync::Arc<dyn Fn() -> Result<Box<dyn Send>, AdapterError> + Send + Sync>;

/// Explicit native configuration. Credentials and deployment routing never
/// enter the guest's ticket or returned patch. No model/provider/board pins.
#[derive(Clone)]
pub struct AuroraWorker {
    base: String,
    bearer: String,
    lane: String,
    assignee: String,
    client: Client,
    admission: Option<std::sync::Arc<dyn Fn() -> Result<(), AdapterError> + Send + Sync>>,
    exchange: Option<ExchangeGuard>,
}
impl AuroraWorker {
    /// Stable global card namespace/routing; credentials may rotate.
    pub fn destination_identity(&self) -> String {
        digest(&serde_json::to_vec(&[&self.base, &self.lane, &self.assignee]).expect("strings"))
    }
    pub fn authenticated(
        base: &str,
        bearer: &str,
        lane: &str,
        assignee: &str,
    ) -> Result<Self, AdapterError> {
        let url = reqwest::Url::parse(base).map_err(|_| invalid())?;
        if (url.scheme() != "https"
            && !(url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !matches!(url.path(), "" | "/")
        {
            return Err(invalid());
        }
        for s in [lane, assignee] {
            if s.is_empty()
                || s.len() > 128
                || !s
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            {
                return Err(invalid());
            }
        }
        if bearer.is_empty() || bearer.contains(['\r', '\n']) {
            return Err(invalid());
        }
        Ok(Self {
            base: base.trim_end_matches('/').into(),
            bearer: bearer.into(),
            lane: lane.into(),
            assignee: assignee.into(),
            client: coglet_common::http::http_client()
                .map_err(|note| AdapterError::Failed(note.into()))?,
            admission: None,
            exchange: None,
        })
    }
    /// Embedding-owned final-I/O fence. Additional guards compose, never replace
    /// a previous authority check. A callback is not itself ticket admission.
    pub fn with_admission_guard(
        &self,
        guard: std::sync::Arc<dyn Fn() -> Result<(), AdapterError> + Send + Sync>,
    ) -> Self {
        let mut worker = self.clone();
        let previous = worker.admission.take();
        worker.admission = Some(std::sync::Arc::new(move || {
            let previous_result = previous.as_ref().map_or(Ok(()), |previous| previous());
            // Every guard must observe the exchange, even after an earlier
            // rejection (for example, to persist expiry/revocation). Retain the
            // first rejection without short-circuiting those observations.
            let guard_result = guard();
            previous_result.and(guard_result)
        }));
        worker
    }
    /// Hold embedding-owned serialization through the bounded exchange; release
    /// before post-exchange observations. Revalidate authority inside this fence.
    pub fn with_exchange_fence(
        &self,
        fence: std::sync::Arc<dyn Fn() -> Result<Box<dyn Send>, AdapterError> + Send + Sync>,
    ) -> Self {
        let mut worker = self.clone();
        let previous = worker.exchange.take();
        worker.exchange = Some(std::sync::Arc::new(move || {
            let retained = previous.as_ref().map(|f| f()).transpose()?;
            Ok(Box::new((retained, fence()?)))
        }));
        worker
    }
    fn call(
        &self,
        method: Method,
        suffix: &str,
        body: Option<&Value>,
    ) -> Result<Option<Value>, AdapterError> {
        if let Some(admission) = &self.admission {
            admission()?;
        }
        let is_read = method == Method::GET;
        let mut request = self
            .client
            .request(method, format!("{}{suffix}", self.base))
            .bearer_auth(&self.bearer);
        if let Some(body) = body {
            request = request.json(body);
        }
        let result = (|| {
            let _exchange = self.exchange.as_ref().map(|f| f()).transpose()?;
            let response = request.send().map_err(|_| AdapterError::Uncertain)?;
            if response.status() == reqwest::StatusCode::NOT_FOUND && is_read {
                return Ok(None);
            }
            if !response.status().is_success() {
                return Err(AdapterError::Uncertain);
            }
            let mut bytes = Vec::new();
            response
                .take((MAX_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|_| AdapterError::Uncertain)?;
            if bytes.len() > MAX_BYTES {
                return Err(AdapterError::Uncertain);
            }
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| AdapterError::Uncertain)
        })();
        if let Some(admission) = &self.admission {
            admission()?;
        }
        result
    }
    fn create_payload(&self, job: &WorkerJob) -> Value {
        let duration = job.0["deadline_unix_ms"].as_u64().unwrap()
            - job.0["admitted_unix_ms"].as_u64().unwrap();
        json!({"id":job.card_id(),"title":format!("Factory source candidate {}", job.0["ticket"].as_str().unwrap()),
            "body":job.body(),"lane":self.lane,"assignee":self.assignee,"created_by":"factory-worker-control",
            "status":"ready","workspace_kind":"scratch","max_runs":1,"max_retries":0,
            "max_runtime_seconds":(duration / 1000).min(2700),"max_budget_usd":job.0["spend_microunits"].as_u64().unwrap() as f64 / 1_000_000.0,
            "idempotency_key":job.idempotency_key(),"model_override":null,"provider_override":null,"model_tier":null,
            "metadata":{"factory_worker_request_sha256":job.digest()}})
    }
    fn check_card(
        &self,
        job: &WorkerJob,
        value: &Value,
        grant: Option<&Value>,
    ) -> Result<(), AdapterError> {
        let c = &value["card"];
        let expected = self.create_payload(job);
        for key in [
            "id",
            "title",
            "body",
            "lane",
            "assignee",
            "created_by",
            "workspace_kind",
            "max_runs",
            "max_retries",
            "idempotency_key",
            "model_override",
            "provider_override",
            "model_tier",
            "max_budget_usd",
            "max_runtime_seconds",
        ] {
            if c.get(key) != expected.get(key) {
                return Err(AdapterError::Conflict(
                    "worker request binding mismatch".into(),
                ));
            }
        }
        if c["metadata"]["factory_worker_request_sha256"] != job.digest() {
            return Err(AdapterError::Conflict(
                "worker request binding mismatch".into(),
            ));
        }
        // Pin ORIGINAL disclosure on reopen, not just the public job digest.
        // Absence is pinned too: unsigned calls cannot reuse signed work.
        if c["metadata"].get("factory_source_grant") != grant {
            return Err(AdapterError::Conflict("worker source grant changed".into()));
        }
        Ok(())
    }
    /// Reconcile the deterministic card BEFORE creating. Unknown/auth/network
    /// failures never mean absence. A lost create reply recovers this same card,
    /// never a new deadline, task or factory-owned worker lease.
    pub fn submit(&self, job: &WorkerJob, clock: impl Fn() -> u64) -> Result<(), AdapterError> {
        self.submit_inner(job, None, clock)
    }
    /// Dispatch an embedding-authorized source packet to the protected native
    /// executor. Does not provision its matching operator profile or admit work.
    pub fn submit_source(
        &self,
        source: &SignedSourceJob,
        clock: impl Fn() -> u64,
    ) -> Result<(), AdapterError> {
        if self.assignee != "bb-cogent" {
            return Err(invalid());
        }
        self.submit_inner(source.job(), Some(source.envelope()), clock)
    }
    fn submit_inner(
        &self,
        job: &WorkerJob,
        grant: Option<&Value>,
        clock: impl Fn() -> u64,
    ) -> Result<(), AdapterError> {
        let now = clock();
        job.remaining(now)?;
        let suffix = format!("/v1/cards/{}", job.card_id());
        if let Some(value) = self.call(Method::GET, &suffix, None)? {
            self.check_card(job, &value, grant)?;
            job.remaining(clock())?;
            return Ok(());
        }
        job.remaining(clock())?;
        let mut payload = self.create_payload(job);
        if let Some(grant) = grant {
            payload["metadata"]["factory_source_grant"] = grant.clone();
        }
        // Ignore the create reply as proof. Exact authoritative readback follows.
        self.call(Method::POST, "/v1/cards", Some(&payload))?
            .ok_or(AdapterError::Uncertain)?;
        let value = self
            .call(Method::GET, &suffix, None)?
            .ok_or(AdapterError::Uncertain)?;
        self.check_card(job, &value, grant)?;
        job.remaining(clock())?;
        Ok(())
    }
    pub fn poll(
        &self,
        job: &WorkerJob,
        clock: impl Fn() -> u64,
    ) -> Result<WorkerStatus, AdapterError> {
        self.poll_inner(job, None, clock)
    }
    /// Reconcile the original run with exact signed-disclosure readback.
    pub fn poll_source(
        &self,
        source: &SignedSourceJob,
        clock: impl Fn() -> u64,
    ) -> Result<WorkerStatus, AdapterError> {
        if self.assignee != "bb-cogent" {
            return Err(invalid());
        }
        self.poll_inner(source.job(), Some(source.envelope()), clock)
    }
    fn poll_inner(
        &self,
        job: &WorkerJob,
        grant: Option<&Value>,
        clock: impl Fn() -> u64,
    ) -> Result<WorkerStatus, AdapterError> {
        let value = self
            .call(Method::GET, &format!("/v1/cards/{}", job.card_id()), None)?
            .ok_or(AdapterError::Uncertain)?;
        self.check_card(job, &value, grant)?;
        if value["runs_complete"] != true {
            return Err(AdapterError::Uncertain);
        }
        let runs = value["runs"].as_array().ok_or(AdapterError::Uncertain)?;
        // A second run, including a released/retried run, is not this attempt.
        // Never select the newest successful sibling from an incomplete history.
        if runs.len() > 1 {
            return Err(AdapterError::Conflict("worker attempt changed".into()));
        }
        if clock() >= job.0["deadline_unix_ms"].as_u64().unwrap() {
            return Ok(WorkerStatus::Expired);
        }
        let Some(run) = runs.first() else {
            return Ok(WorkerStatus::Pending);
        };
        let run_id = text(run, "id")?;
        uuid(run_id)?;
        if run.get("ended_at").is_none_or(Value::is_null) {
            return Ok(WorkerStatus::Pending);
        }
        if run["status"] != "done"
            || run["outcome"] != "completed"
            || value["card"]["status"] != "done"
        {
            return Ok(WorkerStatus::Failed);
        }
        let completion = &run["completion"];
        if value["card"]["completion_outcome"] != "passed" {
            return Ok(WorkerStatus::Failed);
        }
        // Run completion is the submitted metadata itself; only the card's
        // metadata.completion projection has an additional metadata wrapper.
        let candidate = &completion["factory_candidate"];
        closed(
            candidate,
            &[
                "request_sha256",
                "ticket",
                "revision",
                "target",
                "base",
                "run_id",
                "files",
            ],
        )?;
        for key in ["ticket", "revision", "target", "base"] {
            if candidate[key] != job.0[key] {
                return Err(invalid());
            }
        }
        if candidate["run_id"] != run_id || candidate["request_sha256"] != job.digest() {
            return Err(invalid());
        }
        let files = candidate["files"].as_object().ok_or_else(invalid)?;
        if files.is_empty() || files.len() > 32 {
            return Err(invalid());
        }
        // A file and its descendant cannot both exist in a filesystem patch.
        for key in files.keys() {
            if files.keys().any(|other| {
                other
                    .strip_prefix(key)
                    .is_some_and(|tail| tail.starts_with('/'))
            }) {
                return Err(invalid());
            }
        }
        let mut result = BTreeMap::new();
        let mut total = 0;
        for (key, value) in files {
            let relative = key.strip_prefix("/code/").ok_or_else(invalid)?;
            path(relative)?;
            let allowed = job.0["edit_paths"].as_array().unwrap().iter().any(|root| {
                let root = root.as_str().unwrap();
                relative == root
                    || relative
                        .strip_prefix(root)
                        .is_some_and(|tail| tail.starts_with('/'))
            });
            if !allowed {
                return Err(invalid());
            }
            let bytes = if value.is_null() {
                None
            } else {
                let s = value.as_str().ok_or_else(invalid)?;
                if s.len() > MAX_PATCH * 2 || !s.len().is_multiple_of(2) {
                    return Err(invalid());
                }
                hex(s, s.len())?;
                let bytes: Vec<u8> = (0..s.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("validated hex"))
                    .collect();
                total += bytes.len();
                if total > MAX_PATCH {
                    return Err(invalid());
                }
                Some(bytes)
            };
            result.insert(key.clone(), bytes);
        }
        if clock() >= job.0["deadline_unix_ms"].as_u64().unwrap() {
            return Ok(WorkerStatus::Expired);
        }
        Ok(WorkerStatus::Candidate(WorkerCandidate {
            run_id: run_id.into(),
            files: result,
        }))
    }
}
fn invalid() -> AdapterError {
    AdapterError::Conflict("invalid source-only worker contract".into())
}
fn closed(v: &Value, keys: &[&str]) -> Result<(), AdapterError> {
    let o = v.as_object().ok_or_else(invalid)?;
    if o.len() != keys.len() || keys.iter().any(|k| !o.contains_key(*k)) {
        return Err(invalid());
    }
    Ok(())
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str, AdapterError> {
    v[k].as_str().ok_or_else(invalid)
}
fn positive(v: &Value, k: &str) -> Result<u64, AdapterError> {
    v[k].as_u64().filter(|v| *v > 0).ok_or_else(invalid)
}
fn bounded_text(s: &str, max: usize) -> Result<(), AdapterError> {
    if s.is_empty() || s.len() > max || s.chars().any(char::is_control) {
        return Err(invalid());
    }
    Ok(())
}
fn strings(
    v: &Value,
    min: usize,
    max: usize,
    check: impl Fn(&str) -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    let a = v.as_array().ok_or_else(invalid)?;
    if a.len() < min || a.len() > max {
        return Err(invalid());
    }
    let mut seen = std::collections::BTreeSet::new();
    for v in a {
        let s = v.as_str().ok_or_else(invalid)?;
        check(s)?;
        if !seen.insert(s) {
            return Err(invalid());
        }
    }
    Ok(())
}
pub(crate) fn path(s: &str) -> Result<(), AdapterError> {
    if s.is_empty()
        || s.len() > 256
        || s.split('/').any(|p| {
            p.is_empty()
                || p == "."
                || p == ".."
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
    {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) fn hex(s: &str, n: usize) -> Result<(), AdapterError> {
    if s.len() != n
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid());
    }
    Ok(())
}
fn uuid(s: &str) -> Result<(), AdapterError> {
    if s.len() != 36 || [8, 13, 18, 23].iter().any(|i| s.as_bytes()[*i] != b'-') {
        return Err(invalid());
    }
    hex(&s.replace('-', ""), 32)
}
fn digest(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
