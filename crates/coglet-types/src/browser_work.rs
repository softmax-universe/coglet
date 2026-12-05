//! Frozen browser-work/v1 syntax only. These values are not credentials.
//! Hosts must authenticate registration/artifact, origin policy and every grant.
use serde::{Deserialize, Serialize};

pub const ROLE: &str = "browser-work/v1";
pub const INTENT_PIN: &str = "c0ee1bb0d9c26c3ba75628ca62214f830ae68110dac4a1dd21869575eea16ea7";
pub const BROWSER_PIN: &str = "2df861732ad08d678789647fa34249f291f66a497e72d442c469a39f802ab91e";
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
