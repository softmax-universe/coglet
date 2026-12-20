//! Host-only broker policy and inherited, single-read offline secret input.
use crate::face_presence::SecretResolver;
use coglet_llm::{
    broker_secrets::{BrokerSecret, TokenBrokerStore},
    http::SecretStore,
};
use std::{
    collections::BTreeMap,
    io::Read,
    os::fd::{FromRawFd, OwnedFd},
    sync::{Arc, Mutex},
    time::Duration,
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
    if !matches!(scope, "openai.inference" | "user/openai-bb-phone") {
        return Err("invalid OpenAI scope".into());
    }
    let store = TokenBrokerStore::new(
        BTreeMap::from([("openai".into(), BrokerSecret::new(scope, "OPENAI_API_KEY"))]),
        Duration::from_secs(10),
    )?
    .with_reader(
        vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf %s \"$(printenv \"$1\")\"".into(),
            "sh".into(),
        ],
        "Softmax Cogent Hub",
    )?;
    let store = Arc::new(Mutex::new(store));
    // The fd is consumed only once; the resulting private credential can serve
    // both planner and TTS. Neither fallback nor broker value is ever journaled.
    Ok(Arc::new(move |name| {
        if name != "openai" {
            return Err("unknown secret name".into());
        }
        store
            .lock()
            .map_err(|_| "secret resolver unavailable")?
            .get(name)
            .or_else(|_| {
                fallback
                    .clone()
                    .ok_or_else(|| "OpenAI credential unavailable".into())
            })
    }))
}
