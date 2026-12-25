//! Opt-in trusted-local metadata export. Not a new wire/debug API. The owning
//! operator explicitly selects targets; event payloads, code and prompts never
//! leave the router. Manage bytes still use ADR-0047's disclosure gate.
use super::*;
use std::{collections::BTreeSet, io::Write, os::unix::fs::OpenOptionsExt, path::PathBuf};
// Nested in a `#[cfg(unix)]` module, so the tests inherit the unix gate.
#[cfg(test)]
#[path = "console_publish_tests.rs"]
mod console_publish_tests;
#[cfg(test)]
#[path = "console_status_tests.rs"]
mod console_status_tests;
#[cfg(test)]
#[path = "console_tests.rs"]
mod console_tests;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub actor: String,
    pub targets: Vec<String>,
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        if !valid("source-id", &json!(self.actor))
            || self.targets.is_empty()
            || self.targets.len() > 16
            || self.targets.iter().collect::<BTreeSet<_>>().len() != self.targets.len()
            || self.targets.iter().any(|t| !valid("coglet-id", &json!(t)))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
impl Kernel {
    pub async fn enable_console(&self, settings: Settings) -> Result<()> {
        settings.validate()?;
        self.work(move |s| {
            s.console_targets = settings.targets.into_iter().collect();
            s.console_events.clear();
            s.console_cursors.clear();
            Ok(())
        })
        .await
    }
    /// Trusted-local, explicitly selected export. Presence uses the named
    /// actor's exact get grant on every snapshot; no owner authority is inferred.
    pub async fn console_metadata(&self, settings: Settings) -> Result<Value> {
        settings.validate()?;
        self.work(move |s| {
            let mut targets = Vec::new();
            for target in &settings.targets {
                let registration = s.registration(target)?;
                let events = s.console_events.iter().filter(|e| e["target"] == *target).rev().take(64).cloned().collect::<Vec<_>>();
                let peer = registration.device.parse::<EndpointId>().map_err(|_| Error::Invalid)?;
                let connected = s.live.get(&peer).is_some_and(|l| !l.sessions.is_empty());
                let fresh = s.live.get(&peer).and_then(|l| l.accepted)
                    .is_some_and(|at| (s.elapsed)().saturating_sub(at) <= Duration::from_secs(30));
                let mut status = Value::Null;
                if fresh && connected {
                    let health: Option<String> = s.store.db.query_row("SELECT metadata FROM health WHERE peer=?1", [peer.to_string()], |r| r.get(0)).optional()?;
                    if let Some(raw) = health {
                        let health: Value = serde_json::from_str(&raw)?;
                        if let Some(item) = health["coglets"].as_array().and_then(|items| items.iter().find(|item| item["coglet"] == *target)) {
                            let st = &item["status"];
                            status = json!({"state":st["state"],"step":st["step"].to_string(),"live_tree":st["live_tree"],"generation":st["generation"].to_string(),"pending":st["pending"]});
                        }
                    }
                }
                targets.push(json!({"coglet":target,"device":registration.device,"connected":connected,"events":events,"status":status,"turn_latency":s.turns.snapshot(target)?,
                    // Provider-reported tokens in the trailing minute; null = never observed.
                    "usage":{"tokens_per_min":s.turns.tokens_per_min(target)}}));
            }
            let cogent = format!("hub:{}",s.hub);
            // Failure is unknown, never an empty/absent presence claim.
            let presence = s.store.presence_get(&json!({"cogent":cogent}), &settings.actor, None).ok();
            Ok(json!({"hub":s.hub.to_string(),"targets":targets,"presence":presence,"process":s.turns.process_usage()}))
        }).await
    }
}

/// One publication. A failure leaves any earlier export in place.
fn publish(root: &Path, raw: &[u8]) -> std::io::Result<()> {
    if raw.len() > 2 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "console export bound",
        ));
    }
    // The root is service-owned 0700; create_new refuses stale/symlink staging.
    let staging = root.join(format!(
        ".console-{}.pending",
        iroh::SecretKey::generate().public()
    ));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&staging)?;
    let published = file
        .write_all(raw)
        .and_then(|()| file.sync_all())
        .and_then(|()| std::fs::rename(&staging, root.join("console.json")));
    if published.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    published
}

/// Called only by the router host. Publication is private and atomic in its
/// already-locked 0700 state directory. Browser freshness is independently timed.
/// A failed publication is retried on the next tick; meanwhile the last export
/// ages out.
pub async fn run(kernel: Kernel, settings: Settings, root: PathBuf) -> std::io::Result<()> {
    settings.validate().map_err(std::io::Error::other)?;
    kernel
        .enable_console(settings.clone())
        .await
        .map_err(std::io::Error::other)?;
    let session = iroh::SecretKey::generate().public().to_string();
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut failing = false;
    loop {
        interval.tick().await;
        let mut value = match kernel.console_metadata(settings.clone()).await {
            Ok(v) => v,
            Err(_) => json!({"error":"router metadata unavailable"}),
        };
        value["version"] = json!(1);
        value["session"] = json!(session);
        value["published_at"] = json!(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(std::io::Error::other)?
                .as_secs()
        );
        let raw = serde_json::to_vec(&value)?;
        if raw.len() > 2 * 1024 * 1024 {
            return Err(std::io::Error::other("console export bound"));
        }
        // The root is service-owned 0700; create_new refuses stale/symlink staging.
        let staging = root.join(format!(
            ".console-{}.pending",
            iroh::SecretKey::generate().public()
        ));
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&staging)?;
        file.write_all(&raw)?;
        file.sync_all()?;
        std::fs::rename(&staging, root.join("console.json"))?;
    }
}
