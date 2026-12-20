//! Host-only, single-attempt WAV transcription over an OpenAI-compatible HTTP endpoint.
//! Invoke on a bounded blocking worker. The embedding host owns disclosure authority,
//! admission and spend limits; this transport does not install a browser-facing route.
use crate::{Result, http::SecretStore};
use reqwest::{
    Url,
    blocking::{Client, multipart},
    header::{AUTHORIZATION, HeaderValue},
};
use std::{io::Read, time::Duration};

/// Hard input ceiling; the host may choose a smaller bound.
pub const MAX_WAV_BYTES: usize = 25 * 1024 * 1024;
/// UTF-8 bytes, not characters. Overlong text is refused, never truncated.
pub const MAX_TRANSCRIPT_BYTES: usize = 4096;
pub const MAX_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_RESPONSE_BYTES: usize = 65_536;

/// Trusted server configuration, never deserialized from a browser request.
/// Credentials are resolved per call through the host's secret store.
pub struct WavTranscriberConfig {
    /// Full HTTPS transcription URL; HTTP is allowed only for literal loopback fixtures.
    /// Userinfo, query strings and fragments are forbidden.
    pub endpoint: String,
    pub model: String,
    pub secret_name: String,
    pub max_wav_bytes: usize,
    /// Total HTTP deadline, including upload and response body; at most 60 seconds.
    /// SecretStore is synchronous and must itself be bounded by its host.
    pub timeout: Duration,
}

/// Reusable client with immutable endpoint/credential binding. No retries, redirects,
/// ambient proxy, content logging or provider error bodies escape this transport.
pub struct WavTranscriber<S> {
    config: WavTranscriberConfig,
    endpoint: Url,
    client: Client,
    secrets: S,
}

impl<S: SecretStore> WavTranscriber<S> {
    pub fn new(config: WavTranscriberConfig, secrets: S) -> Result<Self> {
        let endpoint =
            Url::parse(&config.endpoint).map_err(|_| "invalid transcription endpoint")?;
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
            return Err("unsafe transcription endpoint".into());
        }
        if config.model.is_empty()
            || config.model.len() > 128
            || !config
                .model
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._/".contains(&byte))
            || config.secret_name.is_empty()
            || !(44..=MAX_WAV_BYTES).contains(&config.max_wav_bytes)
            || config.timeout.is_zero()
            || config.timeout > MAX_TIMEOUT
        {
            return Err("invalid transcription policy".into());
        }
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = Client::builder()
            .timeout(config.timeout)
            .connect_timeout(config.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .build()
            .map_err(|_| "transcription client setup failed")?;
        Ok(Self {
            config,
            endpoint,
            client,
            secrets,
        })
    }

    /// Send one validated PCM/IEEE-float RIFF WAV as multipart `file`, `model`,
    /// `response_format=json`. Return only a nonblank JSON `text` of at most 4096 bytes.
    /// A timeout may already have incurred spend: callers must not blindly retry.
    pub fn transcribe(&mut self, wav: &[u8]) -> Result<String> {
        validate_wav(wav, self.config.max_wav_bytes)?;
        let key = self
            .secrets
            .get(&self.config.secret_name)
            .map_err(|_| "transcription secret unavailable")?;
        if key.is_empty() || key.len() > 8192 || !key.bytes().all(|byte| (33..=126).contains(&byte))
        {
            return Err("invalid transcription secret".into());
        }
        let mut bearer = HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| "invalid transcription secret")?;
        bearer.set_sensitive(true);
        drop(key);
        let file = multipart::Part::bytes(wav.to_vec())
            .file_name("audio.wav")
            .mime_str("audio/wav")
            .map_err(|_| "transcription request setup failed")?;
        let form = multipart::Form::new()
            .text("model", self.config.model.clone())
            .text("response_format", "json")
            .part("file", file);
        let response = self
            .client
            .post(self.endpoint.clone())
            .timeout(self.config.timeout)
            .header(AUTHORIZATION, bearer)
            .multipart(form)
            .send()
            .map_err(|_| "transcription transport failed")?;
        if !response.status().is_success() {
            return Err(match response.status().as_u16() {
                401 | 403 => "transcription permission_denied",
                429 => "transcription resource_exhausted",
                _ => "transcription unavailable",
            }
            .into());
        }
        let mut raw = Vec::new();
        response
            .take(MAX_RESPONSE_BYTES as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|_| "transcription body failed")?;
        if raw.len() > MAX_RESPONSE_BYTES {
            return Err("oversized transcription response".into());
        }
        let body: serde_json::Value =
            serde_json::from_slice(&raw).map_err(|_| "invalid transcription response")?;
        let text = body
            .get("text")
            .and_then(|value| value.as_str())
            .filter(|text| !text.trim().is_empty() && text.len() <= MAX_TRANSCRIPT_BYTES)
            .ok_or("invalid transcription text")?;
        Ok(text.to_owned())
    }
}

fn validate_wav(wav: &[u8], limit: usize) -> Result<()> {
    let invalid = || "invalid WAV input".to_owned();
    if wav.len() < 44 || wav.len() > limit || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err(invalid());
    }
    let word = |offset| u32::from_le_bytes(wav[offset..offset + 4].try_into().unwrap()) as usize;
    if word(4) != wav.len() - 8 {
        return Err(invalid());
    }
    let mut offset = 12;
    let mut alignment = None;
    let mut data_seen = false;
    while offset < wav.len() {
        if wav.len() - offset < 8 {
            return Err(invalid());
        }
        let size = word(offset + 4);
        let start = offset + 8;
        let end = start
            .checked_add(size)
            .filter(|end| *end <= wav.len())
            .ok_or_else(invalid)?;
        match &wav[offset..offset + 4] {
            b"fmt " => {
                if alignment.is_some() || data_seen || size < 16 {
                    return Err(invalid());
                }
                let short =
                    |index| u16::from_le_bytes(wav[index..index + 2].try_into().unwrap()) as usize;
                let format = short(start);
                let channels = short(start + 2);
                let rate = word(start + 4);
                let block = short(start + 12);
                let bits = short(start + 14);
                if !matches!(format, 1 | 3)
                    || channels == 0
                    || rate == 0
                    || block == 0
                    || !matches!(bits, 8 | 16 | 24 | 32 | 64)
                    || format == 3 && !matches!(bits, 32 | 64)
                    || channels.checked_mul(bits / 8) != Some(block)
                    || rate.checked_mul(block) != Some(word(start + 8))
                {
                    return Err(invalid());
                }
                alignment = Some(block);
            }
            b"data" => {
                let block = alignment.ok_or_else(invalid)?;
                if data_seen || size == 0 || size % block != 0 {
                    return Err(invalid());
                }
                data_seen = true;
            }
            _ => {}
        }
        offset = end
            .checked_add(size % 2)
            .filter(|end| *end <= wav.len())
            .ok_or_else(invalid)?;
    }
    if !data_seen {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_wav_is_refused() {
        for input in [vec![], vec![0; 44], b"RIFF\x24\0\0\0WAVE".to_vec()] {
            assert!(validate_wav(&input, MAX_WAV_BYTES).is_err());
        }
    }
}
