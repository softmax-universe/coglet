//! Pooled Stage-2 client. Construction, refresh and use run only on blocking workers.
use crate::face_presence::SecretResolver;
use coglet_llm::transcript_cleaner::{CleanerConfig, VoiceContext, clean_transcript};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(super) struct CleanerPool {
    endpoint: String,
    model: String,
    secrets: SecretResolver,
    refresh_gate: Mutex<()>,
    cached: Mutex<Option<(Instant, CleanerConfig)>>,
}
impl CleanerPool {
    pub fn new(endpoint: String, model: String, secrets: SecretResolver) -> Self {
        Self {
            endpoint,
            model,
            secrets,
            refresh_gate: Mutex::new(()),
            cached: Mutex::new(None),
        }
    }
    pub fn enabled(&self) -> bool {
        self.model != "off"
    }
    /// Warm secret and HTTP pool without sending transcript data or blocking startup.
    pub fn prewarm(self: &Arc<Self>) {
        let pool = self.clone();
        tokio::task::spawn_blocking(move || {
            let _ = pool.config();
        });
    }
    fn config(&self) -> Option<CleanerConfig> {
        if !self.enabled() {
            return None;
        }
        let fresh = || {
            self.cached
                .lock()
                .unwrap()
                .as_ref()
                .filter(|(ts, _)| ts.elapsed() < Duration::from_secs(30 * 60))
                .map(|(_, cfg)| cfg.clone())
        };
        if let Some(cfg) = fresh() {
            return Some(cfg);
        }
        let _refresh = self.refresh_gate.lock().unwrap();
        if let Some(cfg) = fresh() {
            return Some(cfg);
        }
        // Remove and drop the expired credential/client on this blocking worker.
        let stale = self.cached.lock().unwrap().take();
        drop(stale);
        let mut resolver = |provider: &str| (self.secrets)(provider);
        let mut cfg = CleanerConfig::default();
        cfg.endpoint = self.endpoint.clone();
        cfg.model = self.model.clone();
        let cfg = cfg.with_secret(&mut resolver, "openai").ok()?;
        *self.cached.lock().unwrap() = Some((Instant::now(), cfg.clone()));
        Some(cfg)
    }
    /// `None` when the raw words must do: no answer in time, or not a usable one.
    /// Call strictly inside spawn_blocking. No cache lock spans an HTTP call.
    pub fn clean_blocking(
        &self,
        raw: &str,
        context: &VoiceContext,
        active: impl Fn() -> bool,
    ) -> Option<String> {
        if !active() {
            return None;
        }
        let cfg = self.config()?;
        if !active() {
            return None;
        }
        let result = clean_transcript(raw, context, &cfg);
        if !active()
            || result.fallback
            || result.cleaned.trim().is_empty()
            || result.cleaned.len() > 4096
        {
            None
        } else {
            Some(result.cleaned)
        }
    }
}
impl Drop for CleanerPool {
    fn drop(&mut self) {
        let cached = std::mem::take(&mut self.cached);
        let _ = std::thread::spawn(move || drop(cached)).join();
    }
}

pub(super) fn voice_context(target: &str, name: &str, recent_turns: Vec<String>) -> VoiceContext {
    let mut context = VoiceContext {
        app_name: if !name.trim().is_empty() {
            name
        } else {
            match target {
                "minecraft" => "Minecraft",
                "mindustry" => "Mindustry",
                _ => target,
            }
        }
        .to_owned(),
        recent_turns,
        ..Default::default()
    };
    let terms: &[&str] = match target {
        "minecraft" => {
            context.entities = vec!["Pip".into()];
            &[
                "tree", "trees", "oak", "spruce", "birch", "pine", "wood", "log", "leaves",
                "block", "blocks", "clear", "dig", "mine", "chop", "cut", "build", "place",
                "craft", "follow", "stop", "come", "house", "wall", "roof", "bridge", "chest",
                "torch", "stone", "dirt", "grass", "water", "lava", "plot",
            ]
        }
        _ => &[],
    };
    context.domain_terms = terms.iter().map(|s| (*s).to_owned()).collect();
    context
}
