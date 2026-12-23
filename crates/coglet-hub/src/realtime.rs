//! Router 2.2 `hub.realtime_token` host service (ADR-0050).
//!
//! The router resolves the provider API key on the host, exchanges it for a
//! short-lived single-session token and returns only that token to the
//! authenticated, granted device. Authorization (exact grant, expiry, generation)
//! always precedes any secret read. Nothing here writes a token or key to the
//! audit store, receipts or errors.
use coglet_llm::{
    http::SecretStore,
    realtime_token::{RealtimeProvider, RealtimeTokenConfig, RealtimeTokenMinter},
};
use serde::Deserialize;
pub mod broker;
use broker::{BrokerSecretStore, BrokerSettings};
#[cfg(test)]
mod secret_access_tests;
use serde_json::Value;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Mint failures carry only a class, never provider or secret text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MintError {
    PermissionDenied,
    ResourceExhausted,
    Unavailable,
}

/// Original-request custody for a synchronous bounded secret read. Implementations
/// must check fresh authority and deadline before/after `access`, holding the
/// existing revocation serialization throughout, and return fresh Unix time.
pub trait SecretAccess {
    fn with_secret(
        &self,
        access: &mut dyn FnMut(u64) -> Result<(), MintError>,
    ) -> Result<u64, MintError>;
}

/// Host-side minting seam. Called on a bounded blocking thread, never the reactor.
pub trait RealtimeMinter: Send + Sync + 'static {
    /// Whether `route` has trusted host policy.
    fn has_route(&self, route: &str) -> bool;
    /// Mint one token for a route that is already authorized. Returns the
    /// `hub-realtime-token-result` object.
    fn mint(&self, route: &str, now_unix: u64) -> Result<Value, MintError>;
    /// Compatibility minters run entirely under custody. Production must narrow
    /// this to secret acquisition and release custody before provider network I/O.
    fn mint_guarded(&self, route: &str, guard: &dyn SecretAccess) -> Result<Value, MintError> {
        let mut result = None;
        guard.with_secret(&mut |now| {
            result = Some(self.mint(route, now)?);
            Ok(())
        })?;
        result.ok_or(MintError::Unavailable)
    }
}

/// Production minter over `coglet_llm::RealtimeTokenMinter`; one per route.
pub struct LlmRealtimeMinter<S: SecretStore + Send + 'static> {
    routes: BTreeMap<&'static str, Mutex<RealtimeTokenMinter<S>>>,
}
impl<S: SecretStore + Send + 'static> LlmRealtimeMinter<S> {
    /// `make_store` builds one host secret store per route.
    pub fn new(
        routes: Vec<RealtimeTokenConfig>,
        make_store: impl FnMut() -> Result<S, String>,
    ) -> Result<Self, String> {
        Self::new_with_intents(
            routes
                .into_iter()
                .map(|c| (c, RouteIntent::Realtime, None))
                .collect(),
            make_store,
        )
    }
    pub fn new_with_intents(
        routes: Vec<(RealtimeTokenConfig, RouteIntent, Option<String>)>,
        mut make_store: impl FnMut() -> Result<S, String>,
    ) -> Result<Self, String> {
        let mut map = BTreeMap::new();
        for (config, intent, language) in routes {
            if language.is_some() && intent != RouteIntent::Transcription {
                return Err("realtime language needs a transcription route".into());
            }
            let route = config.provider.route();
            let minter = match intent {
                RouteIntent::Realtime => RealtimeTokenMinter::new(config, make_store()?),
                RouteIntent::Transcription => RealtimeTokenMinter::new_transcription(
                    config,
                    make_store()?,
                    &coglet_llm::transcript_cleaner::VoiceContext::default(),
                    language.as_deref(),
                    true,
                ),
            }
            .map_err(|_| "invalid realtime token policy".to_owned())?;
            if map.insert(route, Mutex::new(minter)).is_some() {
                return Err("duplicate realtime route".into());
            }
        }
        if map.is_empty() {
            return Err("no realtime routes".into());
        }
        Ok(Self { routes: map })
    }
}
impl<S: SecretStore + Send + 'static> Drop for LlmRealtimeMinter<S> {
    /// reqwest's blocking client owns a runtime and panics if dropped inside an
    /// async context (the hub's shutdown path). Drop it on a plain thread.
    fn drop(&mut self) {
        let routes = std::mem::take(&mut self.routes);
        let _ = std::thread::spawn(move || drop(routes)).join();
    }
}
impl<S: SecretStore + Send + 'static> RealtimeMinter for LlmRealtimeMinter<S> {
    fn has_route(&self, route: &str) -> bool {
        self.routes.contains_key(route)
    }
    fn mint(&self, route: &str, now_unix: u64) -> Result<Value, MintError> {
        let minter = self.routes.get(route).ok_or(MintError::Unavailable)?;
        let token = minter
            .lock()
            .map_err(|_| MintError::Unavailable)?
            .mint(now_unix)
            .map_err(|e| {
                // Classify on the fixed strings coglet-llm emits; drop all text.
                let text = e.to_string();
                if text.contains("permission_denied") {
                    MintError::PermissionDenied
                } else if text.contains("resource_exhausted") {
                    MintError::ResourceExhausted
                } else {
                    MintError::Unavailable
                }
            })?;
        Ok(token.to_json())
    }
    fn mint_guarded(&self, route: &str, guard: &dyn SecretAccess) -> Result<Value, MintError> {
        // Route serialization must precede the fresh authorization/secret boundary.
        let mut minter = self
            .routes
            .get(route)
            .ok_or(MintError::Unavailable)?
            .lock()
            .map_err(|_| MintError::Unavailable)?;
        let mut denied = None;
        let token = minter
            .mint_with_secret(|secrets, name| {
                let mut key = None;
                let now = guard
                    .with_secret(&mut |_| {
                        key = Some(secrets.get(name).map_err(|_| MintError::Unavailable)?);
                        Ok(())
                    })
                    .map_err(|e| {
                        denied = Some(e);
                        "realtime secret access refused"
                    })?;
                Ok((key.ok_or("realtime secret unavailable")?, now))
            })
            .map_err(|e| {
                denied.unwrap_or_else(|| {
                    let text = e.to_string();
                    if text.contains("permission_denied") {
                        MintError::PermissionDenied
                    } else if text.contains("resource_exhausted") {
                        MintError::ResourceExhausted
                    } else {
                        MintError::Unavailable
                    }
                })
            })?;
        Ok(token.to_json())
    }
}

/// Operator-only startup configuration (trusted host file, never a wire field).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RealtimeSettings {
    /// Request-time `token-broker` backend (logical secret name -> provider).
    pub broker: BrokerSettings,
    pub routes: Vec<RouteSettings>,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RouteIntent {
    #[default]
    Realtime,
    Transcription,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteSettings {
    #[serde(default)]
    pub intent: RouteIntent,
    /// `openai_realtime` or `gemini_live`.
    pub route: String,
    pub endpoint: String,
    pub model: String,
    /// Expected speech language for a transcription route, such as `en-US`.
    /// Absent means the provider detects it.
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub voice: Option<String>,
    pub secret_name: String,
    /// At most 600 (enforced again by the minter).
    pub ttl_secs: u64,
    #[serde(default = "default_mint_timeout")]
    pub timeout_secs: u64,
}
fn default_mint_timeout() -> u64 {
    10
}
impl RealtimeSettings {
    /// Build the production host-backed minter. reqwest's blocking client panics
    /// when built inside an async context, so construct it on a plain thread.
    pub fn build(self) -> Result<LlmRealtimeMinter<BrokerSecretStore>, String> {
        std::thread::spawn(move || self.build_on_thread())
            .join()
            .map_err(|_| "realtime setup failed".to_owned())?
    }
    fn build_on_thread(self) -> Result<LlmRealtimeMinter<BrokerSecretStore>, String> {
        let mut configs = Vec::new();
        for r in self.routes {
            let known = self
                .broker
                .secrets
                .get(&r.secret_name)
                .is_some_and(|p| p.route() == r.route);
            if !known {
                return Err("realtime route names an unknown secret".into());
            }
            configs.push((
                RealtimeTokenConfig {
                    provider: RealtimeProvider::from_route(&r.route)
                        .ok_or("unknown realtime route")?,
                    endpoint: r.endpoint,
                    model: r.model,
                    voice: r.voice,
                    secret_name: r.secret_name,
                    ttl: Duration::from_secs(r.ttl_secs),
                    timeout: Duration::from_secs(r.timeout_secs),
                },
                r.intent,
                r.language,
            ));
        }
        LlmRealtimeMinter::new_with_intents(configs, || {
            BrokerSecretStore::new(self.broker.clone())
                .map_err(|_| "invalid broker secret policy".to_owned())
        })
    }
}

pub(crate) const MAX_PER_MINUTE: usize = 6;

/// Per-peer admission: one mint in flight and a sliding one-minute budget.
#[derive(Default)]
pub(crate) struct Gate(Mutex<BTreeMap<String, Peer>>);
#[derive(Default)]
struct Peer {
    in_flight: bool,
    starts: VecDeque<Instant>,
}
/// Releases the peer's in-flight slot when the blocking mint finishes.
pub(crate) struct Slot {
    gate: Arc<Gate>,
    peer: String,
}
impl Drop for Slot {
    fn drop(&mut self) {
        if let Ok(mut peers) = self.gate.0.lock()
            && let Some(p) = peers.get_mut(&self.peer)
        {
            p.in_flight = false;
        }
    }
}
impl Gate {
    pub(crate) fn admit(self: &Arc<Self>, peer: &str) -> Option<Slot> {
        let mut peers = self.0.lock().ok()?;
        let now = Instant::now();
        // Idle peers are forgotten so the map cannot grow without bound.
        peers.retain(|_, p| {
            p.in_flight
                || p.starts
                    .back()
                    .is_some_and(|t| now.duration_since(*t) < Duration::from_secs(60))
        });
        let p = peers.entry(peer.to_owned()).or_default();
        while p
            .starts
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
        {
            p.starts.pop_front();
        }
        if p.in_flight || p.starts.len() >= MAX_PER_MINUTE {
            return None;
        }
        p.in_flight = true;
        p.starts.push_back(now);
        Some(Slot {
            gate: self.clone(),
            peer: peer.to_owned(),
        })
    }
}
