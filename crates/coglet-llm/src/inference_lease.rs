//! Memory-only inference custody for blocking host outbox workers.
//!
//! A deployment supplies its spend-cap controller and the existing [`SecretStore`]
//! (for example `TokenBrokerStore`). The controller returns a broker logical name,
//! not a key. Renewals extend the SAME lease; they cannot replace its credential.
//! There is no background timer: `ensure` is the one chain for expiry, explicit
//! renewal and declines. Share one manager across all workers for a lease.
//!
//! `HostProvider` is the dispatch boundary for primary AND auxiliary calls. Bind
//! attribution from authenticated host context, never from guest input. This module
//! does not change the frozen guest ABI, gateway ledger, or claim/retry semantics.
use crate::{Call, Completion, Provider, http::SecretStore};
use reqwest::header::HeaderValue;
use serde_json::{Value, json};
use std::{
    fmt,
    sync::Mutex,
    time::{Duration, Instant},
};

pub const DEFAULT_DECLINE_DEBOUNCE: Duration = Duration::from_secs(180);

/// Monotonic elapsed time, injectable without sleeping in acceptance tests.
pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
}
impl<K: Clock + ?Sized> Clock for std::sync::Arc<K> {
    fn now(&self) -> Duration {
        (**self).now()
    }
}
pub struct MonotonicClock(Instant);
impl Default for MonotonicClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}
impl Clock for MonotonicClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

/// Public controller result. `secret_name` is an existing host SecretStore binding.
/// Expiry is in the manager clock's domain, not a wall-clock timestamp.
pub struct LeaseAllocation {
    pub lease_id: String,
    pub secret_name: String,
    pub expires_at: Duration,
}
/// Trusted host adapter to the deployment's spend-cap API. Errors are deliberately
/// opaque: raw provider/controller bodies must never cross this boundary.
pub trait LeaseController: Send {
    fn acquire(&mut self) -> Result<LeaseAllocation, LeaseError>;
    fn renew(&mut self, lease_id: &str) -> Result<Duration, LeaseError>;
}

/// Controller for hosts whose only spend boundary is the broker-vended key (no
/// spend-cap API). The lease is the broker binding itself with a bounded lifetime;
/// it cannot be extended in place, so expiry or a debounced 401/402 re-acquires
/// (re-reads) the credential from the broker. This preserves broker rotation
/// without restart while still sharing one single-flight, memory-only custody.
pub struct SecretLeaseController<K> {
    secret_name: String,
    ttl: Duration,
    clock: K,
    generation: u64,
}
impl<K: Clock> SecretLeaseController<K> {
    pub fn new(secret_name: impl Into<String>, ttl: Duration, clock: K) -> Self {
        Self {
            secret_name: secret_name.into(),
            ttl,
            clock,
            generation: 0,
        }
    }
}
impl<K: Clock> LeaseController for SecretLeaseController<K> {
    fn acquire(&mut self) -> Result<LeaseAllocation, LeaseError> {
        if self.ttl.is_zero() {
            return Err(LeaseError::InvalidLease);
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(LeaseError::InvalidLease)?;
        let expires_at = self
            .clock
            .now()
            .checked_add(self.ttl)
            .ok_or(LeaseError::InvalidLease)?;
        let allocation = LeaseAllocation {
            lease_id: format!("broker-{generation}"),
            secret_name: self.secret_name.clone(),
            expires_at,
        };
        // Publish only after every fallible validation/allocation has succeeded.
        self.generation = generation;
        Ok(allocation)
    }
    fn renew(&mut self, _: &str) -> Result<Duration, LeaseError> {
        Err(LeaseError::InvalidLease)
    }
}

#[cfg(test)]
mod secret_lease_tests {
    use super::*;

    struct FixedClock(Duration);
    impl Clock for FixedClock {
        fn now(&self) -> Duration {
            self.0
        }
    }

    #[test]
    fn secret_lease_generation_overflow_is_typed_error() {
        let mut controller = SecretLeaseController::new(
            "fixture",
            Duration::from_secs(1),
            FixedClock(Duration::ZERO),
        );
        controller.generation = u64::MAX - 1;
        assert_eq!(
            controller.acquire().unwrap().lease_id,
            format!("broker-{}", u64::MAX)
        );
        for _ in 0..2 {
            assert!(matches!(
                controller.acquire(),
                Err(LeaseError::InvalidLease)
            ));
            assert_eq!(controller.generation, u64::MAX);
        }
    }

    #[test]
    fn secret_lease_accepts_exact_duration_boundary() {
        let mut controller = SecretLeaseController::new(
            "fixture",
            Duration::from_nanos(1),
            FixedClock(Duration::MAX - Duration::from_nanos(1)),
        );
        assert_eq!(controller.acquire().unwrap().expires_at, Duration::MAX);
    }

    #[test]
    fn zero_ttl_preserves_generation() {
        let mut controller =
            SecretLeaseController::new("fixture", Duration::ZERO, FixedClock(Duration::ZERO));
        assert!(matches!(
            controller.acquire(),
            Err(LeaseError::InvalidLease)
        ));
        assert_eq!(controller.generation, 0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decline {
    Authentication,
    Billing,
}
impl Decline {
    pub fn from_status(status: u16) -> Option<Self> {
        match status {
            401 => Some(Self::Authentication),
            402 => Some(Self::Billing),
            _ => None,
        }
    }
}
/// No raw provider text, URLs or credentials are retained in surfaced errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseError {
    Unavailable,
    InvalidLease,
    Declined(Decline),
    Poisoned,
}
impl fmt::Display for LeaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "inference lease unavailable",
            Self::InvalidLease => "invalid inference lease",
            Self::Declined(Decline::Authentication) => "inference authentication declined",
            Self::Declined(Decline::Billing) => "inference billing declined",
            Self::Poisoned => "inference lease state unavailable",
        })
    }
}
impl std::error::Error for LeaseError {}

/// Intentionally neither Clone nor Serialize. Only the trusted host transport can
/// borrow a sensitive HTTP header; no credential enters a Call or a trace record.
pub struct LeaseKey(HeaderValue);
impl fmt::Debug for LeaseKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LeaseKey([REDACTED])")
    }
}
impl LeaseKey {
    pub fn authorization(&self) -> &HeaderValue {
        &self.0
    }
    fn new(raw: String) -> Result<Self, LeaseError> {
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(LeaseError::InvalidLease);
        }
        let mut header = HeaderValue::from_str(&format!("Bearer {raw}"))
            .map_err(|_| LeaseError::InvalidLease)?;
        header.set_sensitive(true);
        Ok(Self(header))
    }
}
struct Lease {
    id: String,
    key: LeaseKey,
    expires_at: Duration,
}
struct State<C, S> {
    controller: C,
    secrets: S,
    lease: Option<Lease>,
    last_decline: Option<Duration>,
}
/// One mutex protects the entire controller request, not just publication. It also
/// keeps the borrowed credential alive through dispatch. No task is spawned, so
/// cancellation or drop cannot leave an orphan renewal chain.
pub struct LeaseManager<C, S, K = MonotonicClock> {
    state: Mutex<State<C, S>>,
    clock: K,
    debounce: Duration,
}
impl<C, S, K> fmt::Debug for LeaseManager<C, S, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LeaseManager { state: [REDACTED] }")
    }
}
impl<C: LeaseController, S: SecretStore + Send> LeaseManager<C, S> {
    pub fn new(controller: C, secrets: S) -> Self {
        Self::with_clock(
            controller,
            secrets,
            MonotonicClock::default(),
            DEFAULT_DECLINE_DEBOUNCE,
        )
    }
}
impl<C: LeaseController, S: SecretStore + Send, K: Clock> LeaseManager<C, S, K> {
    pub fn with_clock(controller: C, secrets: S, clock: K, debounce: Duration) -> Self {
        Self {
            state: Mutex::new(State {
                controller,
                secrets,
                lease: None,
                last_decline: None,
            }),
            clock,
            debounce,
        }
    }
    fn acquire(&self, state: &mut State<C, S>) -> Result<(), LeaseError> {
        state.lease = None;
        let allocation = state.controller.acquire()?;
        if allocation.lease_id.is_empty()
            || allocation.secret_name.is_empty()
            || allocation.expires_at <= self.clock.now()
        {
            return Err(LeaseError::InvalidLease);
        }
        let raw = state
            .secrets
            .get(&allocation.secret_name)
            .map_err(|_| LeaseError::Unavailable)?;
        let key = LeaseKey::new(raw)?;
        if allocation.expires_at <= self.clock.now() {
            return Err(LeaseError::InvalidLease);
        }
        state.lease = Some(Lease {
            id: allocation.lease_id,
            key,
            expires_at: allocation.expires_at,
        });
        Ok(())
    }
    fn ensure(&self, state: &mut State<C, S>, force: bool) -> Result<(), LeaseError> {
        let now = self.clock.now();
        if let Some(lease) = &mut state.lease {
            if force || now >= lease.expires_at {
                if !force
                    && state
                        .last_decline
                        .is_some_and(|last| now.saturating_sub(last) < self.debounce)
                {
                    return Err(LeaseError::Unavailable);
                }
                match state.controller.renew(&lease.id) {
                    Ok(expires) if expires > self.clock.now() => lease.expires_at = expires,
                    Ok(_) => return Err(LeaseError::InvalidLease),
                    // The controller cannot extend this lease in place: take a
                    // fresh one on this same serialized chain.
                    Err(LeaseError::InvalidLease) => self.acquire(state)?,
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        } else {
            if !force
                && state
                    .last_decline
                    .is_some_and(|last| now.saturating_sub(last) < self.debounce)
            {
                return Err(LeaseError::Unavailable);
            }
            self.acquire(state)
        }
    }
    /// Explicit host renewal (e.g. a spend-cap timer). Serializes with dispatch and
    /// decline renewal and never swaps the credential or allocates a second lease.
    pub fn renew(&self) -> Result<(), LeaseError> {
        let mut state = self.state.lock().map_err(|_| LeaseError::Poisoned)?;
        self.ensure(&mut state, true)
    }
    /// Only 401/402 trigger renewal. The debounce watermark is written BEFORE I/O,
    /// including failed renewals. No automatic model-call resend is performed.
    pub fn decline(&self, status: u16) -> Result<bool, LeaseError> {
        if Decline::from_status(status).is_none() {
            return Ok(false);
        }
        let mut state = self.state.lock().map_err(|_| LeaseError::Poisoned)?;
        let now = self.clock.now();
        if state
            .last_decline
            .is_some_and(|last| now.saturating_sub(last) < self.debounce)
        {
            return Ok(false);
        }
        state.last_decline = Some(now);
        self.ensure(&mut state, true)?;
        Ok(true)
    }
    fn dispatch<T>(&self, send: impl FnOnce(&LeaseKey) -> T) -> Result<T, LeaseError> {
        let mut state = self.state.lock().map_err(|_| LeaseError::Poisoned)?;
        self.ensure(&mut state, false)?;
        Ok(send(
            &state.lease.as_ref().ok_or(LeaseError::Unavailable)?.key,
        ))
    }
}

/// All four labels are mandatory and immutable after host construction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribution {
    cogent_id: String,
    coglet_id: String,
    session_id: String,
    world_id: String,
}
impl Attribution {
    pub fn new(
        cogent_id: &str,
        coglet_id: &str,
        session_id: &str,
        world_id: &str,
    ) -> crate::Result<Self> {
        if [cogent_id, coglet_id, session_id, world_id]
            .iter()
            .any(|s| {
                s.is_empty() || s.len() > 256 || s.chars().any(char::is_control) || s.trim() != *s
            })
        {
            return Err("invalid inference attribution".into());
        }
        Ok(Self {
            cogent_id: cogent_id.into(),
            coglet_id: coglet_id.into(),
            session_id: session_id.into(),
            world_id: world_id.into(),
        })
    }
    /// Safe trace/HTTP metadata: never includes a key or a controller response.
    pub fn metadata(&self) -> Value {
        json!({"cogent_id": self.cogent_id, "coglet_id": self.coglet_id,
            "session_id": self.session_id, "world_id": self.world_id})
    }
}
/// Only constructible by HostProvider, so auxiliary calls cannot omit attribution.
pub struct AttributedCall<'a> {
    call: &'a Call,
    attribution: &'a Attribution,
}
impl AttributedCall<'_> {
    pub fn call(&self) -> &Call {
        self.call
    }
    pub fn attribution(&self) -> &Attribution {
        self.attribution
    }
}
/// Provider failure accepts no free-form text. Dropping the entire untrusted body
/// redacts billing/key-settings links AND credential echoes, regardless of spelling.
#[derive(Clone, Copy, Debug)]
pub struct ProviderFailure {
    pub status: Option<u16>,
}
impl fmt::Display for ProviderFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status.and_then(Decline::from_status) {
            Some(d) => LeaseError::Declined(d).fmt(f),
            None => f.write_str("inference provider unavailable"),
        }
    }
}
/// Trusted blocking host transport. Implementations must not persist credentials,
/// include them in responses, or trace header values. The typed envelope covers
/// primary, compaction, narrator and reflection calls without middleware shortcuts.
pub trait InferenceTransport {
    fn send(
        &mut self,
        call: AttributedCall<'_>,
        key: &LeaseKey,
    ) -> Result<Completion, ProviderFailure>;
    fn take_timings(&mut self) -> Option<crate::http::Timings> {
        None
    }
}
/// Concrete HTTP transport reusing the existing provider policy, request builder
/// and receipt/billing validation. Attribution is installed at the final send,
/// not in optional agent middleware. No redirects, proxies or transport retries.
pub struct HttpInferenceTransport {
    config: crate::http::HttpConfig,
    endpoint: reqwest::Url,
    ceiling: i64,
    client: reqwest::blocking::Client,
    media: Box<dyn crate::chat::MediaResolver>,
    timings: Option<crate::http::Timings>,
}
impl HttpInferenceTransport {
    pub fn new(config: crate::http::HttpConfig) -> crate::Result<Self> {
        Self::with_media_resolver(config, Box::new(crate::chat::NoMediaResolver))
    }
    pub fn with_media_resolver(
        config: crate::http::HttpConfig,
        media: Box<dyn crate::chat::MediaResolver>,
    ) -> crate::Result<Self> {
        let (endpoint, ceiling) = config.validated()?;
        let client = coglet_common::http::direct_client_builder()
            .timeout(config.timeout)
            .connect_timeout(config.timeout)
            .build()
            .map_err(|_| "inference client setup failed")?;
        Ok(Self {
            config,
            endpoint,
            ceiling,
            client,
            media,
            timings: None,
        })
    }
    pub fn required_ceiling(&self) -> i64 {
        self.ceiling
    }
}
impl InferenceTransport for HttpInferenceTransport {
    fn take_timings(&mut self) -> Option<crate::http::Timings> {
        self.timings.take()
    }
    fn send(
        &mut self,
        attributed: AttributedCall<'_>,
        key: &LeaseKey,
    ) -> Result<Completion, ProviderFailure> {
        use crate::http::Api;
        use std::io::Read;
        let unknown = ProviderFailure { status: None };
        self.timings = None;
        let started = std::time::Instant::now();
        let call = attributed.call();
        let id = call.request["id"].as_str().ok_or(unknown)?;
        let capability = match call.request.get("capability") {
            None => "llm.complete",
            Some(v) => v.as_str().unwrap_or(""),
        };
        let input = call.request["input"].as_object().ok_or(unknown)?;
        let body = crate::http::providers::build_request_body(
            &self.config,
            &call.coglet,
            capability,
            input,
            self.media.as_mut(),
        )
        .map_err(|_| unknown)?;
        if call.ceiling < self.ceiling {
            return Err(unknown);
        }
        let bearer = key.authorization().to_str().map_err(|_| unknown)?;
        let raw_key = bearer.strip_prefix("Bearer ").ok_or(unknown)?;
        let mut request = self
            .client
            .post(self.endpoint.clone())
            .header("x-openrouter-metadata", "enabled")
            .header(
                "x-coglet-attribution",
                attributed.attribution().metadata().to_string(),
            );
        match self.config.api {
            Api::OpenAi | Api::OpenRouter => {
                request =
                    request.header(reqwest::header::AUTHORIZATION, key.authorization().clone());
            }
            Api::Anthropic => {
                let mut header = HeaderValue::from_str(raw_key).map_err(|_| unknown)?;
                header.set_sensitive(true);
                request = request
                    .header("x-api-key", header)
                    .header("anthropic-version", "2023-06-01");
            }
            Api::Gemini => {
                let mut header = HeaderValue::from_str(raw_key).map_err(|_| unknown)?;
                header.set_sensitive(true);
                request = request.header("x-goog-api-key", header);
            }
        }
        let response = request.json(&body).send().map_err(|_| unknown)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(ProviderFailure {
                status: Some(status),
            });
        }
        let mut raw = Vec::new();
        response
            .take(1_048_577)
            .read_to_end(&mut raw)
            .map_err(|_| unknown)?;
        if raw.len() > 1_048_576 {
            return Err(unknown);
        }
        let completion =
            crate::http::decode_receipt_for(&self.config, capability, id, &raw, raw_key)
                .map_err(|_| unknown)?;
        let value: Value = serde_json::from_slice(&raw).map_err(|_| unknown)?;
        self.timings = Some(crate::http::Timings {
            preflight_ms: 0,
            total_ms: started.elapsed().as_millis() as u64,
            prompt_tokens: completion.reply["output"]["input_tokens"].as_u64(),
            cached_tokens: match self.config.api {
                Api::OpenAi | Api::OpenRouter => {
                    value["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64()
                }
                Api::Anthropic => value["usage"]["cache_read_input_tokens"].as_u64(),
                Api::Gemini => value["usageMetadata"]["cachedContentTokenCount"].as_u64(),
            },
        });
        Ok(completion)
    }
}

/// Provider adapter usable by the existing gateway/driver without changing their
/// durable admission and uncertain-delivery rules. One instance binds one host
/// session; all purposes use the same `Provider::complete` entry point.
pub struct HostProvider<'a, C, S, K, T> {
    leases: &'a LeaseManager<C, S, K>,
    attribution: Attribution,
    transport: T,
}
impl<'a, C, S, K, T> HostProvider<'a, C, S, K, T> {
    pub fn new(leases: &'a LeaseManager<C, S, K>, attribution: Attribution, transport: T) -> Self {
        Self {
            leases,
            attribution,
            transport,
        }
    }
}
impl<C, S, K, T: InferenceTransport> HostProvider<'_, C, S, K, T> {
    pub fn take_timings(&mut self) -> Option<crate::http::Timings> {
        self.transport.take_timings()
    }
}
impl<C: LeaseController, S: SecretStore + Send, K: Clock, T: InferenceTransport>
    HostProvider<'_, C, S, K, T>
{
    /// `guard` is the embedder's live authority fence. It runs after the lease
    /// (and any blocking broker lookup) is resolved and immediately before the
    /// send, so a denial is an uncertain post-claim error, never a receipt.
    pub fn complete_checked(
        &mut self,
        call: &Call,
        mut guard: impl FnMut() -> crate::Result<()>,
    ) -> crate::Result<Completion> {
        if call.coglet != self.attribution.coglet_id {
            return Err("inference attribution mismatch".into());
        }
        let result = self
            .leases
            .dispatch(|key| -> crate::Result<_> {
                guard().map_err(|_| "permission_denied".to_owned())?;
                Ok(self.transport.send(
                    AttributedCall {
                        call,
                        attribution: &self.attribution,
                    },
                    key,
                ))
            })
            .map_err(|e| e.to_string())??;
        match result {
            Ok(completion) => Ok(completion),
            Err(error) => {
                let Some(status) = error.status else {
                    return Err(error.to_string());
                };
                let _ = self.leases.decline(status);
                // Same definitive rejections as the direct HTTP provider; 402 and
                // any other status stay uncertain (reservation held, no resend).
                let code = match status {
                    400 | 413 | 422 => Some("invalid_argument"),
                    401 | 403 => Some("permission_denied"),
                    404 => Some("not_found"),
                    429 => Some("resource_exhausted"),
                    _ => None,
                };
                match (code, call.request["id"].as_str()) {
                    (Some(code), Some(id)) => {
                        Ok(crate::failure(id, code, "provider rejected request", 0))
                    }
                    _ => Err(error.to_string()),
                }
            }
        }
    }
}
impl<C: LeaseController, S: SecretStore + Send, K: Clock, T: InferenceTransport> Provider
    for HostProvider<'_, C, S, K, T>
{
    fn complete(&mut self, call: &Call) -> crate::Result<Completion> {
        self.complete_checked(call, || Ok(()))
    }
    fn complete_scoped(
        &mut self,
        call: &Call,
        check: &mut dyn FnMut() -> crate::Result<()>,
    ) -> crate::Result<Completion> {
        // Auxiliary calls use the same attributed boundary and final authority
        // fence as primary calls, including after a blocking lease lookup.
        self.complete_checked(call, check)
    }
}
