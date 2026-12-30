//! Host-only broker policy and inherited, single-read offline secret input.
use crate::face_presence::SecretResolver;
use coglet_llm::{
    broker_secrets::{BrokerSecret, TokenBrokerStore},
    http::SecretStore,
};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::Read,
    os::fd::{FromRawFd, OwnedFd},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Ownership of the explicitly inherited descriptor transfers to this function.
/// Read on a blocking worker: a ten-second poll deadline also bounds a pipe
/// whose producer forgets to close it. The descriptor is closed on every path.
pub fn read_fd(fd: i32) -> coglet_llm::Result<String> {
    if fd < 3 {
        return Err("invalid secret descriptor".into());
    }
    // SAFETY: CLI contract transfers an inherited descriptor, never a Rust-owned fd.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut bytes = Vec::new();
    let mut file = std::fs::File::from(owned);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err("secret descriptor timed out".into());
        }
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: pfd is a valid one-element poll buffer for this call.
        let n = unsafe {
            libc::poll(
                &mut pfd,
                1,
                remaining.as_millis().min(i32::MAX as u128) as i32,
            )
        };
        if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        if n <= 0 {
            return Err("secret descriptor unavailable".into());
        }
        let mut buf = [0; 1024];
        let count = file
            .read(&mut buf)
            .map_err(|_| "secret descriptor unavailable")?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..count]);
        if bytes.len() > 16_384 {
            return Err("secret descriptor too large".into());
        }
    }
    let key = String::from_utf8(bytes).map_err(|_| "invalid secret input")?;
    let key = key.trim();
    if key.is_empty()
        || key
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err("invalid secret input".into());
    }
    Ok(key.into())
}

pub fn resolver(scope: &str, fallback: Option<String>) -> coglet_llm::Result<SecretResolver> {
    resolver_with_executable(scope, fallback, "token-broker".into())
}

fn resolver_with_executable(
    scope: &str,
    fallback: Option<String>,
    executable: OsString,
) -> coglet_llm::Result<SecretResolver> {
    if !matches!(scope, "openai.inference" | "user/openai-bb-phone") {
        return Err("invalid OpenAI scope".into());
    }
    let store = TokenBrokerStore::with_executable(
        BTreeMap::from([("openai".into(), BrokerSecret::new(scope, "OPENAI_API_KEY"))]),
        Duration::from_secs(10),
        executable,
        Vec::new(),
    )?
    .with_reader(READER.map(Into::into).to_vec(), "Softmax Cogent Hub")?;
    let store = Arc::new(Mutex::new(store));
    let cache = SecretCache::new(CREDENTIAL_TTL);
    // The fd is consumed only once; the resulting private credential can serve
    // both planner and TTS. Neither fallback nor broker value is ever journaled.
    // A bounded in-memory cache avoids forking `token-broker` per TTS chunk/turn.
    Ok(Arc::new(move |name| {
        if name != "openai" {
            return Err("unknown secret name".into());
        }
        cache
            .get_or_fetch(Instant::now, || {
                store
                    .lock()
                    .map_err(|_| "secret resolver unavailable")?
                    .get(name)
            })
            .or_else(|_| {
                fallback
                    .clone()
                    .ok_or_else(|| "OpenAI credential unavailable".into())
            })
    }))
}

/// Gemini image credentials stay in this host-only resolver and its bounded cache.
pub(super) fn gemini() -> coglet_llm::Result<SecretResolver> {
    account(
        "gemini",
        coglet_llm::broker_secrets::GEMINI_SCOPE,
        "GEMINI_API_KEY",
    )
}

/// The key of the person's Composio project, which holds their sign-ins to other services.
pub(super) fn composio() -> coglet_llm::Result<SecretResolver> {
    account(
        "composio",
        "user/composio-softmax-acceptance",
        "COMPOSIO_API_KEY",
    )
}

/// The client ID of the person's own Spotify app. It is no secret, but it must not be in a
/// public repository or download, so each Mac gets it from the broker.
pub(super) fn spotify_client_id() -> coglet_llm::Result<SecretResolver> {
    account("spotify", "user/spotify-client-id", "SPOTIFY_CLIENT_ID")
}

fn account(name: &str, scope: &str, variable: &str) -> coglet_llm::Result<SecretResolver> {
    let store = TokenBrokerStore::new(
        BTreeMap::from([(name.into(), BrokerSecret::new(scope, variable))]),
        Duration::from_secs(10),
    )?
    .with_reader(
        READER.map(Into::into).to_vec(),
        "Softmax connected accounts",
    )?;
    let store = Mutex::new(store);
    let cache = SecretCache::new(CREDENTIAL_TTL);
    Ok(Arc::new(move |name| {
        cache.get_or_fetch(Instant::now, || {
            store
                .lock()
                .map_err(|_| "secret resolver unavailable")?
                .get(name)
        })
    }))
}

/// Prints the variable that the broker sets.
const READER: [&str; 4] = ["/bin/sh", "-c", "printf %s \"$(printenv \"$1\")\"", "sh"];

/// Bounded lifetime of the in-memory broker credential shared by TTS and planner.
const CREDENTIAL_TTL: Duration = Duration::from_secs(15 * 60);

/// Single-slot credential cache with a refresh gate so concurrent callers share
/// one broker fetch. Failures are never cached; the value is never logged.
struct SecretCache {
    ttl: Duration,
    refresh_gate: Mutex<()>,
    cached: Mutex<Option<(Instant, String)>>,
}
impl SecretCache {
    fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            refresh_gate: Mutex::new(()),
            cached: Mutex::new(None),
        }
    }
    fn get_or_fetch(
        &self,
        now: impl Fn() -> Instant,
        fetch: impl FnOnce() -> coglet_llm::Result<String>,
    ) -> coglet_llm::Result<String> {
        let fresh = || {
            self.cached
                .lock()
                .ok()?
                .as_ref()
                .filter(|(ts, _)| now().saturating_duration_since(*ts) < self.ttl)
                .map(|(_, key)| key.clone())
        };
        if let Some(key) = fresh() {
            return Ok(key);
        }
        let _refresh = self
            .refresh_gate
            .lock()
            .map_err(|_| "secret resolver unavailable")?;
        if let Some(key) = fresh() {
            return Ok(key);
        }
        // Drop any expired credential before the refresh; a failed refresh must
        // not keep serving a stale value.
        let stale = self.cached.lock().ok().and_then(|mut c| c.take());
        drop(stale);
        let key = fetch()?;
        if let Ok(mut cached) = self.cached.lock() {
            *cached = Some((now(), key.clone()));
        }
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn repeated_lookups_within_ttl_fetch_once_then_refetch_after_expiry() {
        let cache = SecretCache::new(Duration::from_secs(60));
        let start = Instant::now();
        let calls = Cell::new(0);
        let fetch = || {
            calls.set(calls.get() + 1);
            Ok(format!("key-{}", calls.get()))
        };
        assert_eq!(cache.get_or_fetch(|| start, fetch).unwrap(), "key-1");
        let at = |s| move || start + Duration::from_secs(s);
        assert_eq!(cache.get_or_fetch(at(30), fetch).unwrap(), "key-1");
        assert_eq!(cache.get_or_fetch(at(59), fetch).unwrap(), "key-1");
        assert_eq!(calls.get(), 1);
        assert_eq!(cache.get_or_fetch(at(60), fetch).unwrap(), "key-2");
        assert_eq!(cache.get_or_fetch(at(61), fetch).unwrap(), "key-2");
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn failures_are_not_cached_and_stale_values_are_not_served() {
        let cache = SecretCache::new(Duration::from_secs(60));
        let start = Instant::now();
        assert_eq!(
            cache.get_or_fetch(|| start, || Ok("key".into())).unwrap(),
            "key"
        );
        let later = || start + Duration::from_secs(120);
        assert!(cache.get_or_fetch(later, || Err("down".into())).is_err());
        assert_eq!(
            cache.get_or_fetch(later, || Ok("new".into())).unwrap(),
            "new"
        );
    }

    #[test]
    fn resolver_falls_back_on_broker_failure_and_rejects_unknown_names() {
        let missing: OsString = "/nonexistent/token-broker".into();
        let with_fallback = resolver_with_executable(
            "user/openai-bb-phone",
            Some("fallback-key".into()),
            missing.clone(),
        )
        .unwrap();
        assert_eq!(with_fallback("openai").unwrap(), "fallback-key");
        assert_eq!(with_fallback("openai").unwrap(), "fallback-key");
        assert!(with_fallback("other").is_err());
        let without = resolver_with_executable("openai.inference", None, missing).unwrap();
        assert!(without("openai").is_err());
        assert!(resolver("bogus", None).is_err());
    }
}
