//! Supervisor-owned configuration and tool pins. Both must be `0600` files of
//! this user: whoever can write them decides what runs.
use crate::http;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const MAX_FILE: u64 = 1_048_576;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub servers: Vec<Server>,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub server: String,
    pub transport: Transport,
    /// Path of this server's pin manifest.
    pub pins: PathBuf,
    #[serde(default)]
    pub accounts: Vec<Account>,
}

#[derive(Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Transport {
    RemoteHttp { url: String },
}

#[derive(Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub id: String,
    #[serde(default)]
    pub label: String,
    /// `0600` bearer token file.
    #[serde(default)]
    pub bearer_file: Option<PathBuf>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Read,
    Write,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Approval {
    None,
    Person,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub server: String,
    pub tool: String,
    pub schema_sha256: String,
    pub effect: Effect,
    pub approval: Approval,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    pins: Vec<Pin>,
}

/// Read a `0600` regular file owned by this user, never through a symlink.
pub fn read_private(path: &Path) -> Result<Vec<u8>, String> {
    let fail = |why: &str| format!("{}: {why}", path.display());
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| fail(&e.to_string()))?;
    let meta = file.metadata().map_err(|e| fail(&e.to_string()))?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if !meta.is_file() || meta.uid() != uid || meta.mode() & 0o7777 != 0o600 {
        return Err(fail("must be a 0600 regular file owned by this user"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| fail(&e.to_string()))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(fail("too large"));
    }
    Ok(bytes)
}

pub fn read_secret(path: &Path) -> Result<String, String> {
    let text = String::from_utf8(read_private(path)?).map_err(|_| "secret is not UTF-8")?;
    let text = text.trim().to_owned();
    if text.is_empty() {
        return Err(format!("{}: empty secret", path.display()));
    }
    Ok(text)
}

fn name(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let config: Self =
            serde_json::from_slice(&read_private(path)?).map_err(|e| format!("config: {e}"))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.servers.is_empty() || self.servers.len() > 64 {
            return Err("config: 1 to 64 servers".into());
        }
        let mut servers = BTreeSet::new();
        for s in &self.servers {
            if !name(&s.server, 64) || !servers.insert(&s.server) {
                return Err("config: invalid or duplicate server name".into());
            }
            let mut ids = BTreeSet::new();
            if s.accounts.len() > 16
                || s.accounts
                    .iter()
                    .any(|a| !name(&a.id, 128) || a.label.len() > 128 || !ids.insert(&a.id))
            {
                return Err("config: invalid accounts".into());
            }
            let Transport::RemoteHttp { url } = &s.transport;
            if !http::allowed(url) {
                return Err(format!("config: server {:?}: url must be https", s.server));
            }
        }
        Ok(())
    }
}

/// One server's pins by tool name. An effect and approval that disagree are an error.
pub fn load_pins(path: &Path, server: &str) -> Result<BTreeMap<String, Pin>, String> {
    let manifest: Manifest =
        serde_json::from_slice(&read_private(path)?).map_err(|e| format!("pins: {e}"))?;
    let mut pins = BTreeMap::new();
    for pin in manifest.pins {
        let digest = pin.schema_sha256.len() == 64
            && pin
                .schema_sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let tiered = matches!(
            (pin.effect, pin.approval),
            (Effect::Read, Approval::None) | (Effect::Write, Approval::Person)
        );
        if pin.server != server || !name(&pin.tool, 128) || !digest || !tiered {
            return Err(format!("pins: invalid entry for tool {:?}", pin.tool));
        }
        if pins.insert(pin.tool.clone(), pin).is_some() {
            return Err("pins: duplicate tool".into());
        }
    }
    Ok(pins)
}
