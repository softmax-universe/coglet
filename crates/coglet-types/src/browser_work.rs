//! Frozen browser-work/v1 syntax only. These values are not credentials.
//! Hosts must authenticate registration/artifact, origin policy and every grant.
use serde::{Deserialize, Serialize};

pub const ROLE: &str = "browser-work/v1";
pub const INTENT_PIN: &str = "c0ee1bb0d9c26c3ba75628ca62214f830ae68110dac4a1dd21869575eea16ea7";
<<<<<<< 3d4e399ec159f506c96ce91fd497dfc4941850c2
pub const BROWSER_PIN: &str = "1a8cbf543e8d709df720b6aa2d1ffd80f6b4038405bb44c4f688d7b2dfd865a6";
=======
pub const BROWSER_PIN: &str = "a27c73a422a9190e146a25a201349b3e428531bcfc6cb412c0306f6629064f95";
>>>>>>> 9316f1df03253d80cacc9c63ebfc1e385761c262
pub const SUMMARY: &str = "Opened the requested page.";
pub const TASK_LABEL: &str = "Face browser";
pub const KEEP_REASON: &str = "result";

pub fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub fn principal(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix).is_some_and(|s| hex(s, 64))
}
/// Mandatory, closed trusted deployment record. Syntax validation does NOT prove
/// that its principal is registered under a signing key or runs the pinned Wasm.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BrowserBinding {
    pub role: String,
    pub browser_executor: String,
    pub wasm_sha256: String,
    pub browser_adapter: String,
    pub intent_catalog_sha256: String,
    pub browser_catalog_sha256: String,
    pub generation: u64,
}
// Struct derive accepts positional arrays. The frozen record must be a map on
// every codec, including trusted JSON configuration and retained CBOR metadata.
#[derive(Deserialize)]
#[serde(remote = "BrowserBinding", deny_unknown_fields)]
struct BindingFields {
    role: String,
    browser_executor: String,
    wasm_sha256: String,
    browser_adapter: String,
    intent_catalog_sha256: String,
    browser_catalog_sha256: String,
    generation: u64,
}
impl<'de> Deserialize<'de> for BrowserBinding {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> serde::de::Visitor<'de> for Object {
            type Value = BrowserBinding;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a closed browser binding map")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                BindingFields::deserialize(serde::de::value::MapAccessDeserializer::new(map))
            }
        }
        d.deserialize_map(Object)
    }
}
impl BrowserBinding {
    pub fn valid(&self) -> bool {
        self.role == ROLE
            && principal(&self.browser_executor, "coglet:")
            && hex(&self.wasm_sha256, 64)
            && principal(&self.browser_adapter, "surface:")
            && self.intent_catalog_sha256 == INTENT_PIN
            && self.browser_catalog_sha256 == BROWSER_PIN
            && self.generation > 0
    }
}
fn alnum(b: u8) -> bool {
    b.is_ascii_digit() || b.is_ascii_lowercase()
}
/// Exactly the frozen ASCII language, without URL normalization or interpretation.
/// Host strict URL parsing and exact-origin allowlisting are additional gates.
pub fn command_url(text: &str) -> Option<&str> {
    let url = text.strip_prefix("open ")?;
    if !url.is_ascii() || url.len() > 2048 {
        return None;
    }
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    if host.len() > 253 || !host.contains('.') || host.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    // Also refuse dotted decimal forms which strict URL parsers may normalize
    // as IPv4 (including shortened/zero-padded forms). Never normalize a token.
    if host.split('.').all(|label| {
        !label.is_empty()
            && (label.bytes().all(|b| b.is_ascii_digit())
                || label.strip_prefix("0x").is_some_and(|digits| {
                    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit())
                }))
    }) {
        return None;
    }
    if !host.split('.').all(|s| {
        !s.is_empty()
            && s.len() <= 63
            && alnum(s.as_bytes()[0])
            && alnum(s.as_bytes()[s.len() - 1])
            && s.bytes().all(|b| alnum(b) || b == b'-')
    }) {
        return None;
    }
    if !path
        .bytes()
        .all(|b| alnum(b) || b.is_ascii_uppercase() || b"-._~/".contains(&b))
        || path.split('/').any(|s| s == "." || s == "..")
    {
        return None;
    }
    Some(url)
}
/// The only browser grants requested by this consumer. No sensitive authority.
pub const REQUIRED_OPERATIONS: &[(&str, &str)] = &[
    ("intent.assign", "event"),
    ("intent.complete", "action"),
    ("browser.open", "action"),
    ("browser.keep", "action"),
    ("browser.stopped", "event"),
];

/// Byte-free identity in an episode. This is metadata, not disclosure authority.
/// The private cache owner must verify the digest against its pixels separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BrowserFrameRef {
    frame_id: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameRefFields {
    frame_id: String,
    sha256: String,
}

/// These local types do not change the frozen browser/intent/speech wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserFrameError {
    InvalidIdentity,
    InvalidEpisode,
    Expired,
    Mismatched,
}

impl BrowserFrameRef {
    pub fn new(frame_id: &str, sha256: &str) -> Result<Self, BrowserFrameError> {
        if !hex(frame_id, 32) || !hex(sha256, 64) {
            return Err(BrowserFrameError::InvalidIdentity);
        }
        Ok(Self {
            frame_id: frame_id.into(),
            sha256: sha256.into(),
        })
    }
    pub fn frame_id(&self) -> &str {
        &self.frame_id
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

// Refuse positional arrays as well as unknown map keys on every serde codec.
fn closed_map<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Object<T> {
        type Value = T;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a closed browser episode metadata map")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Object(std::marker::PhantomData))
}

impl<'de> Deserialize<'de> for BrowserFrameRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let fields: FrameRefFields = closed_map(d)?;
        Self::new(&fields.frame_id, &fields.sha256)
            .map_err(|_| serde::de::Error::custom("invalid browser frame identity"))
    }
}

/// Local, immutable lease on private frame metadata, deliberately not serde.
/// No pixels are accepted, retained or returned. The owner supplies a trusted
/// monotonic clock in milliseconds and handles storage/retention independently.
/// Matching this lease never grants permission to disclose or retain pixels.
#[derive(Debug)]
pub struct BrowserFrameHandle {
    frame: BrowserFrameRef,
    expires_at_ms: u64,
}

impl BrowserFrameHandle {
    /// An absolute deadline in the owner's monotonic clock domain.
    pub fn new(frame: BrowserFrameRef, expires_at_ms: u64) -> Self {
        Self {
            frame,
            expires_at_ms,
        }
    }

    /// Consumes the handle even on refusal; the exact deadline is expired.
    /// Equality binds BOTH the cache id and its digest, never either alone.
    pub fn resolve(
        self,
        expected: &BrowserFrameRef,
        now_ms: u64,
    ) -> Result<BrowserFrameRef, BrowserFrameError> {
        if now_ms >= self.expires_at_ms {
            return Err(BrowserFrameError::Expired);
        }
        if self.frame != *expected {
            return Err(BrowserFrameError::Mismatched);
        }
        Ok(self.frame)
    }
}

/// Minimal local episode frame index. It cannot carry pixels or extend leases.
/// Rich task/request/outcome records remain with their existing owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BrowserEpisodeRecord {
    episode_id: String,
    frames: Vec<BrowserFrameRef>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EpisodeFields {
    episode_id: String,
    frames: Vec<BrowserFrameRef>,
}

impl BrowserEpisodeRecord {
    pub const MAX_FRAMES: usize = 256;
    pub fn new(episode_id: &str, frames: Vec<BrowserFrameRef>) -> Result<Self, BrowserFrameError> {
        if !hex(episode_id, 32) || frames.len() > Self::MAX_FRAMES {
            return Err(BrowserFrameError::InvalidEpisode);
        }
        Ok(Self {
            episode_id: episode_id.into(),
            frames,
        })
    }
    pub fn episode_id(&self) -> &str {
        &self.episode_id
    }
    pub fn frames(&self) -> &[BrowserFrameRef] {
        &self.frames
    }
}

impl<'de> Deserialize<'de> for BrowserEpisodeRecord {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let fields: EpisodeFields = closed_map(d)?;
        Self::new(&fields.episode_id, fields.frames)
            .map_err(|_| serde::de::Error::custom("invalid browser episode frame index"))
    }
}
