//! Host-only, single-attempt streaming neural text-to-speech returning 24 kHz mono
//! `s16le` PCM from an OpenAI-compatible `/v1/audio/speech` endpoint.
//!
//! The credential is resolved synchronously (the `SecretStore` may block on broker IPC)
//! before the returned future exists, so no Tokio worker is ever blocked by it. Callers
//! with a blocking store should call [`PcmSynthesizer::request`] inside `spawn_blocking`.
//! No retries, redirects, ambient proxy, content logging or provider error bodies.
use crate::{Result, http::SecretStore};
use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderValue},
};
use std::{future::Future, time::Duration};

pub const PCM_CONTENT_TYPE: &str = "audio/pcm;rate=24000;channels=1;format=s16le";
pub const MAX_TTS_TEXT_BYTES: usize = 4096;
/// About 41.6 s of 24 kHz s16le mono audio.
pub const MAX_PCM_STREAM_BYTES: usize = 2_000_000;
const MAX_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_FIRST_SAMPLE: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct PcmSynthesizerConfig {
    /// HTTPS, or HTTP strictly on 127.0.0.1 / [::1]; no userinfo, query or fragment.
    pub endpoint: String,
    pub model: String,
    pub voice: String,
    /// Integer speed in thousandths, 500..=2000.
    pub speed_milli: u32,
    pub secret_name: String,
    pub connect_timeout: Duration,
    /// Clamped to `min(timeout, 10 s)`.
    pub first_sample_timeout: Duration,
    /// Whole-stream deadline, clamped to 60 s.
    pub timeout: Duration,
}

impl PcmSynthesizerConfig {
    pub fn new(endpoint: impl Into<String>, secret_name: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            model: "gpt-4o-mini-tts".into(),
            voice: "coral".into(),
            speed_milli: 1150,
            secret_name: secret_name.into(),
            connect_timeout: Duration::from_secs(5),
            first_sample_timeout: Duration::from_secs(10),
            timeout: MAX_TIMEOUT,
        }
    }
}

/// Pending request; resolves once at least one complete sample arrived.
pub type PcmRequest = std::pin::Pin<Box<dyn Future<Output = Result<PcmAudioStream>> + Send + 'static>>;

pub struct PcmSynthesizer {
    config: PcmSynthesizerConfig,
    endpoint: Url,
    client: reqwest::Client,
}

impl PcmSynthesizer {
    pub fn new(mut config: PcmSynthesizerConfig) -> Result<Self> {
        let endpoint = Url::parse(&config.endpoint).map_err(|_| "invalid tts endpoint")?;
        let loopback = endpoint
            .host_str()
            .is_some_and(|host| matches!(host, "127.0.0.1" | "[::1]" | "::1"));
        if endpoint.host_str().is_none()
            || !(endpoint.scheme() == "https" || endpoint.scheme() == "http" && loopback)
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err("unsafe tts endpoint".into());
        }
        let token = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b))
        };
        if !token(&config.model)
            || !token(&config.voice)
            || config.secret_name.is_empty()
            || !(500..=2000).contains(&config.speed_milli)
            || config.timeout.is_zero()
            || config.connect_timeout.is_zero()
            || config.first_sample_timeout.is_zero()
        {
            return Err("invalid tts policy".into());
        }
        config.timeout = config.timeout.min(MAX_TIMEOUT);
        config.first_sample_timeout = config
            .first_sample_timeout
            .min(config.timeout)
            .min(MAX_FIRST_SAMPLE);
        // Uses the platform verifier through reqwest's rustls-no-provider backend.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .connect_timeout(config.connect_timeout)
            .timeout(config.timeout)
            .build()
            .map_err(|_| "tts client setup failed")?;
        Ok(Self {
            config,
            endpoint,
            client,
        })
    }

    pub fn config(&self) -> &PcmSynthesizerConfig {
        &self.config
    }

    /// Validate input and resolve the credential synchronously, then return the
    /// request future. The future resolves once at least one complete sample arrived.
    /// A timeout may already have incurred spend: callers must not blindly retry.
    pub fn request(
        &self,
        secrets: &mut impl SecretStore,
        text: &str,
    ) -> Result<PcmRequest> {
        if text.trim().is_empty() || text.len() > MAX_TTS_TEXT_BYTES {
            return Err("invalid tts text".into());
        }
        let key = secrets
            .get(&self.config.secret_name)
            .map_err(|_| "tts secret unavailable")?;
        if key.is_empty() || key.len() > 8192 || !key.bytes().all(|b| (33..=126).contains(&b)) {
            return Err("invalid tts secret".into());
        }
        let mut bearer =
            HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| "invalid tts secret")?;
        bearer.set_sensitive(true);
        drop(key);
        let body = serde_json::json!({
            "model": self.config.model,
            "input": text,
            "voice": self.config.voice,
            "response_format": "pcm",
            "speed": f64::from(self.config.speed_milli) / 1000.0,
        });
        let request = self
            .client
            .post(self.endpoint.clone())
            .header(AUTHORIZATION, bearer)
            .json(&body);
        let first = self.config.first_sample_timeout;
        Ok(Box::pin(async move {
            tokio::time::timeout(first, async move {
                let response = request.send().await.map_err(|_| "tts transport failed")?;
                if !response.status().is_success() {
                    return Err(match response.status().as_u16() {
                        401 | 403 => "tts permission_denied",
                        429 => "tts resource_exhausted",
                        _ => "tts unavailable",
                    }
                    .to_owned());
                }
                let mut stream = PcmAudioStream {
                    response: Some(response),
                    ready: Vec::new(),
                    carry: None,
                    total: 0,
                };
                while stream.ready.len() < 2 {
                    if !stream.fill().await? {
                        return Err("tts stream ended before first sample".to_owned());
                    }
                }
                Ok(stream)
            })
            .await
            .map_err(|_| "tts first sample timeout".to_owned())?
        }))
    }
}

/// Live upstream transfer. Dropping it drops the HTTP response and aborts the transfer.
pub struct PcmAudioStream {
    response: Option<reqwest::Response>,
    /// Complete 2-byte-aligned samples not yet handed out.
    ready: Vec<u8>,
    carry: Option<u8>,
    total: usize,
}

impl PcmAudioStream {
    /// Total PCM bytes received from upstream so far.
    pub fn total_bytes(&self) -> usize {
        self.total
    }

    /// Read one upstream HTTP chunk. `Ok(false)` is clean EOF.
    async fn fill(&mut self) -> Result<bool> {
        let Some(response) = self.response.as_mut() else {
            return Ok(false);
        };
        match response.chunk().await {
            Err(_) => {
                self.response = None;
                Err("tts stream failed".into())
            }
            Ok(None) => {
                self.response = None;
                if self.carry.is_some() {
                    return Err("tts stream ended mid-sample".into());
                }
                Ok(false)
            }
            Ok(Some(bytes)) => {
                self.total += bytes.len();
                if self.total > MAX_PCM_STREAM_BYTES {
                    self.response = None;
                    return Err("tts stream exceeds limit".into());
                }
                if let Some(first) = self.carry.take() {
                    self.ready.push(first);
                }
                self.ready.extend_from_slice(&bytes);
                if self.ready.len() % 2 == 1 {
                    self.carry = self.ready.pop();
                }
                Ok(true)
            }
        }
    }

    /// Next non-empty, even-length slice of at most `max_even_bytes` (>= 2), yielded
    /// as soon as complete samples exist. `Ok(None)` is clean EOF. Cancel-safe.
    pub async fn next_chunk(&mut self, max_even_bytes: usize) -> Result<Option<Vec<u8>>> {
        let max = max_even_bytes & !1;
        if max == 0 {
            return Err("invalid chunk size".into());
        }
        while self.ready.is_empty() {
            if !self.fill().await? {
                return Ok(None);
            }
        }
        let n = self.ready.len().min(max);
        Ok(Some(self.ready.drain(..n).collect()))
    }
}
