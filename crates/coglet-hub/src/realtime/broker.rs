//! Request-time host broker accessor. No startup vending or key cache.
use coglet_llm::{Result, aws_secrets::AwsSecretStore, http::SecretStore};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fmt,
    io::{ErrorKind, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const UNAVAILABLE: &str = "broker secret unavailable";
const MAX_SECRET: usize = 16_384;
// The broker injects into a single child. Its stdout is a private socket owned
// by this accessor, never the hub's stdout/journal. Neither key nor scope comes
// from the wire. Keep the scope/environment binding closed.
const READ_ENV: &str = "import os,sys; sys.stdout.write(os.environ[sys.argv[1]])";

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerProvider {
    OpenaiRealtime,
    GeminiLive,
}
impl BrokerProvider {
    fn binding(self) -> (&'static str, &'static str) {
        match self {
            Self::OpenaiRealtime => ("openai.inference", "OPENAI_API_KEY"),
            Self::GeminiLive => ("gemini.inference", "GEMINI_API_KEY"),
        }
    }
    pub(super) fn route(self) -> &'static str {
        match self {
            Self::OpenaiRealtime => "openai_realtime",
            Self::GeminiLive => "gemini_live",
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrokerSettings {
    /// Host-owned executable; service identity must already be enrolled. This
    /// adapter never enrolls a principal, changes sudo policy or exports keys.
    pub executable: String,
    pub python_executable: String,
    pub secrets: BTreeMap<String, BrokerProvider>,
    pub timeout_secs: u64,
}

pub struct BrokerSecretStore {
    settings: BrokerSettings,
}
impl fmt::Debug for BrokerSecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BrokerSecretStore { configuration: [REDACTED] }")
    }
}
impl BrokerSecretStore {
    pub fn new(settings: BrokerSettings) -> Result<Self> {
        if !Path::new(&settings.executable).is_absolute()
            || !Path::new(&settings.python_executable).is_absolute()
            || settings.executable.contains('\0')
            || settings.python_executable.contains('\0')
            || settings.secrets.is_empty()
            || settings.secrets.keys().any(|s| s.is_empty())
            || !(1..=10).contains(&settings.timeout_secs)
        {
            return Err("invalid broker secret policy".into());
        }
        Ok(Self { settings })
    }
    fn fetch(&self, provider: BrokerProvider) -> Result<String> {
        let deadline = Instant::now() + Duration::from_secs(self.settings.timeout_secs);
        let (mut reader, writer) = UnixStream::pair().map_err(|_| UNAVAILABLE)?;
        reader.set_nonblocking(true).map_err(|_| UNAVAILABLE)?;
        let (scope, env) = provider.binding();
        let mut command = Command::new(&self.settings.executable);
        command.args([
            "exec",
            "--scope",
            scope,
            "--reason",
            "coglet authorized realtime token mint",
            "--",
            &self.settings.python_executable,
            "-I",
            "-c",
            READ_ENV,
            env,
        ]);
        command
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)));
        // A distinct process group permits bounded cleanup of the broker's
        // subprocess tree (including approval polling), not only its parent.
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        let mut child = command.spawn().map_err(|_| UNAVAILABLE)?;
        drop(command);
        let mut raw = Vec::new();
        let mut eof = false;
        let result = loop {
            if Instant::now() >= deadline {
                break Err(UNAVAILABLE.into());
            }
            let mut buf = [0; 4096];
            match reader.read(&mut buf) {
                Ok(0) => eof = true,
                Ok(n) => {
                    if raw.len() + n > MAX_SECRET {
                        break Err(UNAVAILABLE.into());
                    }
                    raw.extend_from_slice(&buf[..n]);
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break Err(UNAVAILABLE.into()),
            }
            match child.try_wait() {
                Ok(Some(status)) if !status.success() => break Err(UNAVAILABLE.into()),
                Ok(Some(_)) if eof => break parse_key(&raw),
                Ok(_) => {}
                Err(_) => break Err(UNAVAILABLE.into()),
            }
            thread::sleep(
                Duration::from_millis(2).min(deadline.saturating_duration_since(Instant::now())),
            );
        };
        // No detached reader or broker subprocess can hold the secret custody
        // boundary open after this returns. Never include raw output in errors.
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(child.id() as i32),
            nix::sys::signal::Signal::SIGKILL,
        );
        let _ = child.kill();
        let _ = child.wait();
        result
    }
}
fn parse_key(raw: &[u8]) -> Result<String> {
    let key = std::str::from_utf8(raw).map_err(|_| UNAVAILABLE)?;
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(UNAVAILABLE.into());
    }
    Ok(key.to_owned())
}
impl SecretStore for BrokerSecretStore {
    fn get(&mut self, name: &str) -> Result<String> {
        let provider = *self.settings.secrets.get(name).ok_or(UNAVAILABLE)?;
        self.fetch(provider)
    }
}

pub enum HostSecretStore {
    Aws(AwsSecretStore),
    Broker(BrokerSecretStore),
}
impl SecretStore for HostSecretStore {
    fn get(&mut self, name: &str) -> Result<String> {
        match self {
            Self::Aws(store) => store.get(name),
            Self::Broker(store) => store.get(name),
        }
    }
}

#[cfg(test)]
mod tests;
