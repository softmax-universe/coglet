//! Supervisor-owned configuration and tool pins. Both must be `0600` files of
//! this user: whoever can write them decides what runs.
use crate::http;
use crate::paths::{Guard, ProtectedPaths, normalize};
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
    RemoteHttp {
        url: String,
    },
    /// A sandboxed child process. Linux x86_64 and aarch64 only.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    LocalStdio {
        command: PathBuf,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        cwd: Option<PathBuf>,
        #[serde(default)]
        allow_read: Vec<PathBuf>,
        #[serde(default)]
        allow_write: Vec<PathBuf>,
        /// The child's only variables besides `PATH`. Not for secrets.
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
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
        Self::load_with(path, &ProtectedPaths::default())
    }

    /// `load`, also keeping local servers away from `protected`.
    pub fn load_with(path: &Path, protected: &ProtectedPaths) -> Result<Self, String> {
        let config: Self =
            serde_json::from_slice(&read_private(path)?).map_err(|e| format!("config: {e}"))?;
        config.validate_with(protected)?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), String> {
        self.validate_with(&ProtectedPaths::default())
    }

    /// What no local server may reach: `protected`, and every server's pins
    /// and secrets.
    pub(crate) fn guard(&self, protected: &ProtectedPaths) -> Guard {
        let own = [
            (&protected.config_file, true),
            (&protected.state_dir, false),
            (&protected.kill_file, true),
            (&protected.socket_path, true),
        ];
        let mut paths: Vec<_> = own
            .into_iter()
            .filter_map(|(path, parent)| Some((path.clone()?, parent)))
            .collect();
        for s in &self.servers {
            let secrets = s.accounts.iter().filter_map(|a| a.bearer_file.as_ref());
            paths.extend(secrets.chain([&s.pins]).map(|p| (p.clone(), true)));
        }
        Guard(paths)
    }

    /// What any local server may write, and whether `path`, listed by one of
    /// them, lies inside it: that server could then swap a symlink into `path`.
    fn swappable(&self, path: &Path) -> Result<bool, String> {
        let listed = [std::path::absolute(path), Ok(normalize(path)?)];
        for s in &self.servers {
            let Transport::LocalStdio { allow_write, .. } = &s.transport else {
                continue;
            };
            for writable in allow_write {
                let writable = normalize(writable)?;
                let inside = |p: &PathBuf| p != &writable && p.starts_with(&writable);
                if listed.iter().flatten().any(inside) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// The adapter and every local server's command. Rewriting one would give
    /// the writer its rights.
    fn programs(&self) -> impl Iterator<Item = PathBuf> {
        let commands = self.servers.iter().filter_map(|s| match &s.transport {
            Transport::LocalStdio { command, .. } => command.canonicalize().ok(),
            Transport::RemoteHttp { .. } => None,
        });
        commands.chain(std::env::current_exe())
    }

    pub fn validate_with(&self, protected: &ProtectedPaths) -> Result<(), String> {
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
            match &s.transport {
                Transport::RemoteHttp { url } => {
                    if !http::allowed(url) {
                        return Err(format!("config: server {:?}: url must be https", s.server));
                    }
                }
                Transport::LocalStdio {
                    command,
                    cwd,
                    allow_read,
                    allow_write,
                    ..
                } => {
                    let fail = |why: String| format!("config: server {:?}: {why}", s.server);
                    if !cfg!(all(
                        target_os = "linux",
                        any(target_arch = "x86_64", target_arch = "aarch64")
                    )) {
                        return Err(fail("local_stdio needs Linux on x86_64 or aarch64".into()));
                    }
                    if s.accounts.iter().any(|a| a.bearer_file.is_some()) {
                        return Err(fail("local_stdio takes no bearer_file".into()));
                    }
                    let guard = self.guard(protected);
                    let program = executable(command).map_err(fail)?;
                    guard.check(&program, false).map_err(fail)?;
                    let read = allow_read.iter().chain(cwd).map(|p| (p, false));
                    for (path, write) in read.chain(allow_write.iter().map(|p| (p, true))) {
                        if !path.is_absolute() {
                            return Err(fail(format!("{}: not absolute", path.display())));
                        }
                        let path = normalize(path).map_err(fail)?;
                        guard.check(&path, write).map_err(fail)?;
                        if write && self.programs().any(|p| p.starts_with(&path)) {
                            return Err(fail(format!(
                                "{}: a program must not be writable",
                                path.display()
                            )));
                        }
                    }
                    let listed = allow_read.iter().chain(allow_write).chain([command]);
                    for path in listed.chain(guard.0.iter().map(|(path, _)| path)) {
                        if self.swappable(path).map_err(fail)? {
                            let why = "lies inside a writable directory";
                            return Err(fail(format!("{}: {why}", path.display())));
                        }
                    }
            }
                }
        }
        Ok(())
    }
}

/// The canonical path of `command`, an executable only its owner can write.
pub(crate) fn executable(command: &Path) -> Result<PathBuf, String> {
    let fail = |why: &str| format!("command {}: {why}", command.display());
    if !command.is_absolute() {
        return Err(fail("not absolute"));
    }
    let path = command.canonicalize().map_err(|e| fail(&e.to_string()))?;
    let meta = path.metadata().map_err(|e| fail(&e.to_string()))?;
    if !meta.is_file() || meta.mode() & 0o111 == 0 || meta.mode() & 0o022 != 0 {
        return Err(fail(
            "must be an executable file not writable by group or other",
        ));
    }
    Ok(path)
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
