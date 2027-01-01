//! Face host and domain worker lifetimes are subordinate to the serve process.
use super::{
    AppPresenceBackend, Settings,
    accounts::{self, Accounts},
    apps,
    bridge::Bridge,
    cogent::{self, Cogent},
    media_call::{bind_media_call, media_wait},
    secret_talk::{self, Quiet},
    socket::DomainSocket,
    turn_log::Logs,
    unread,
};
use crate::face_presence::PresenceBackend;
use crate::{
    Kernel,
    face_presence::{
        FaceHandle, FaceInbound, FacePairing, FacePresenceService, FaceTts, SecretResolver,
    },
    operator::socket::StateLock,
};
use coglet_llm::computer::{TurnModality, browser, browser::look::CAPABILITY as LOOK};
use coglet_proto::conversation::{ProgressStep, SUPPORTED_V10, Source, valid_companion_domain};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Notify, oneshot, watch};

/// The Computer planner can work through several web pages in one turn.
const COMPUTER_TURN: Duration = Duration::from_secs(300);
const DOMAIN_TURN: Duration = Duration::from_secs(120);
/// The app gives one browser request 30 seconds, plus task setup and cleanup.
const BROWSER_REPLY: Duration = Duration::from_secs(75);
/// The same, plus the two minutes a person has to answer the app's card.
const BROWSER_CARD_REPLY: Duration = Duration::from_secs(240);
/// Kept free so a turn whose card nobody answers still ends with an answer.
/// Shorter than the planner's own wrap-up time, so it takes no further step.
pub(super) const AFTER_BROWSER: Duration = Duration::from_secs(50);
/// Less than this is no time to read a card, so none is shown.
const SHORTEST_CARD: Duration = Duration::from_secs(30);
/// Left after the coglets' work in Chrome, so that the planner can still answer.
#[cfg(feature = "chrome-coglets")]
const TO_ANSWER: Duration = Duration::from_secs(40);
/// The same, plus time for the coglets to say what they have. They use no tools in it.
#[cfg(feature = "chrome-coglets")]
const TO_REPORT: Duration = Duration::from_secs(75);

/// How long to wait for the app to answer one browser call with `left` of the
/// turn to go. `None` means too little time remains to send it.
fn browser_wait(asks: bool, left: Duration) -> Option<Duration> {
    let usable = left.saturating_sub(AFTER_BROWSER);
    let (shortest, longest) = if asks {
        (SHORTEST_CARD, BROWSER_CARD_REPLY)
    } else {
        (Duration::from_secs(1), BROWSER_REPLY)
    };
    (usable >= shortest).then(|| usable.min(longest))
}

/// An exchange of the app's own conversation, as long as the person stays with this face.
struct Remembered {
    said: (String, String),
    /// Where the person was.
    place: Option<Value>,
    /// Its answer can repeat something private, so the cogent on Cogora isn't told.
    withheld: bool,
}

/// The app answers a turn's calls one at a time. Once one goes unanswered, any
/// later call would only queue behind it and use up the turn.
#[derive(Default)]
struct AppCalls {
    unanswered: bool,
}
impl AppCalls {
    /// Sends one browser or media call and waits for its answer. An error code in place
    /// of an answer lets the planner say what happened instead of losing the turn.
    async fn browser<F: Future<Output = Result<serde_json::Value, String>>>(
        &mut self,
        wait: Option<Duration>,
        send: impl FnOnce() -> F,
    ) -> Result<serde_json::Value, String> {
        let Some(wait) = wait.filter(|_| !self.unanswered) else {
            return Ok(not_sent());
        };
        match tokio::time::timeout(wait, send()).await {
            Ok(value) => value,
            Err(_) => {
                self.unanswered = true;
                Ok(json!({"kind":"tool_result","result":{"error":"deadline_exceeded"}}))
            }
        }
    }
}
fn not_sent() -> serde_json::Value {
    json!({"kind":"tool_result","result":{"error":"not_sent"}})
}

/// Kept free after a desktop computer-use call so the planner still has room to answer.
const AFTER_DESKTOP: Duration = Duration::from_secs(15);
/// Maximum wait for a single long-running shell/AppleScript call.
const DESKTOP_LONG_REPLY: Duration = Duration::from_secs(125);
/// Maximum wait for standard desktop computer-use calls (fs/screen/ax/gui).
const DESKTOP_REPLY: Duration = Duration::from_secs(60);

fn desktop_wait(cap: &str, left: Duration) -> Option<Duration> {
    let usable = left.saturating_sub(AFTER_DESKTOP);
    let longest = if cap.starts_with("shell.") || cap == "applescript.run" {
        DESKTOP_LONG_REPLY
    } else {
        DESKTOP_REPLY
    };
    (usable >= Duration::from_secs(1)).then(|| usable.min(longest))
}

fn bind_turn_call(call: &mut Value, turn: &str, wait: Option<Duration>) {
    call["turn_id"] = json!(turn);
    if let Some(wait) = wait {
        call["expires_at"] = json!(
            (std::time::SystemTime::now() + wait)
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64()
        );
    }
}

pub(super) struct CancelOnDrop {
    stopped: Arc<AtomicBool>,
    notify: Option<Arc<Notify>>,
}
impl CancelOnDrop {
    pub(super) fn new(stopped: Arc<AtomicBool>) -> Self {
        Self {
            stopped,
            notify: None,
        }
    }
    pub(super) fn with_notify(stopped: Arc<AtomicBool>, notify: Arc<Notify>) -> Self {
        Self {
            stopped,
            notify: Some(notify),
        }
    }
}
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(notify) = &self.notify {
            notify.notify_waiters();
        }
    }
}
pub struct Runtime {
    /// Domain-scoped reference discovery for host planners; never merged into root policy.
    pub bridge: Arc<Bridge>,
    pub face: FacePresenceService,
    stop: Option<oneshot::Sender<()>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    logs: Logs,
    arbitration: Option<super::arbitration::Participation>,
}
impl Runtime {
    pub async fn start(
        root: &Path,
        lock: &StateLock,
        kernel: Kernel,
        endpoint: &iroh::Endpoint,
        settings: Settings,
        sample: Arc<dyn Fn() -> Option<crate::presence::MonotonicSample> + Send + Sync>,
        fallback: Option<String>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        settings.validate()?;
        let resolver = super::secrets::resolver(&settings.openai_scope, fallback)
            .map_err(|_| "secret resolver setup failed")?;
        let cleaner = Arc::new(super::cleaner::CleanerPool::new(
            settings.llm_endpoint.clone(),
            settings.cleaner_model.clone(),
            resolver.clone(),
        ));
        if cleaner.enabled() {
            cleaner.prewarm();
        }
        let tts = FaceTts::new(
            coglet_llm::pcm_synthesizer::PcmSynthesizerConfig::new(
                &settings.tts_endpoint,
                "openai",
            ),
            resolver.clone(),
        )?;
        let backend = Arc::new(AppPresenceBackend::new(
            kernel,
            &settings.face_coglet,
            sample,
        )?);
        let device = settings.paired_device.parse()?;
        let pairing = FacePairing {
            hub: endpoint.id().to_string(),
            device: settings.paired_device,
            addresses: endpoint.addr().ip_addrs().map(|a| a.to_string()).collect(),
        };
        let (face, mut inbound) = FacePresenceService::start_with_versions(
            backend.clone(),
            device,
            pairing,
            Some(tts),
            &SUPPORTED_V10,
        )
        .await?;
        backend.set_handle(face.handle());
        let accounts = super::secrets::composio().map_err(|_| "secret resolver setup failed")?;
        let spotify =
            super::secrets::spotify_client_id().map_err(|_| "secret resolver setup failed")?;
        let accounts = Accounts::new(accounts, spotify).kept_at(root.join("gmail-accounts.json"));
        let bridge = Bridge::new(backend.clone(), Arc::new(accounts));
        let socket = DomainSocket::bind(root, lock).await?;
        let (stop, stopping) = oneshot::channel();
        let domain_task = tokio::spawn(bridge.clone().serve(socket, stopping));
        let handle = face.handle();
        let cogent = settings.cogent.clone().map(|s| Arc::new(Cogent::new(s)));
        if let Some(c) = cogent.clone() {
            tokio::task::spawn_blocking(move || {
                let _ = c.warm();
            });
        }
        let shares = settings.web_presence.is_some();
        let apps = apps::start(backend.clone(), cogent.clone(), shares);
        let logs = Logs::start(root.to_path_buf(), cogent.clone())?;
        let arbitration = settings
            .web_presence
            .clone()
            .map(super::arbitration::Participation::start);
        let page_settings = settings.web_presence.clone();
        let pages = settings
            .web_presence
            .map(|s| tokio::spawn(super::web::watch(backend.clone(), s)));
        let turn_logs = logs.clone();
        let runtime_bridge = bridge.clone();
        let host = tokio::spawn(async move {
            let mut turns = tokio::task::JoinSet::new();
            // Serialize each domain through history commit so immediate follow-ups
            // after TurnDone see the completed reply, not a delayed JoinSet reap.
            let history = Arc::new(Mutex::new((0u64, VecDeque::<Remembered>::new())));
            let quiet = Quiet::default();
            let mut turn_gates =
                std::collections::BTreeMap::<String, Arc<tokio::sync::Mutex<()>>>::new();
            let mut cancellations =
                std::collections::BTreeMap::<String, watch::Sender<bool>>::new();
            let mut presence = backend.subscribe();
            let mut cadence = tokio::time::interval(std::time::Duration::from_secs(5));
            cadence.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    Some(result)=turns.join_next(),if !turns.is_empty()=>{
                        if let Ok(id) = result { cancellations.remove(&id); }
                    },
                    _=cadence.tick()=>{ let _=backend.tick().await; },
                    changed=presence.changed()=>{
                        if changed.is_err() { break; }
                        if !presence.borrow().face_present {
                            let mut history = history.lock().unwrap();
                            history.1.clear();
                            history.0 = backend.computer_session();
                            for cancel in cancellations.values() { cancel.send_replace(true); }
                        }
                    },
                    event=inbound.recv()=>match event {
                        Some(event @ FaceInbound::ForegroundChanged {..})=>{let _=handle.foreground_changed(&backend,event).await;},
                        Some(FaceInbound::Turn {text,turn_id,source,image,focus_seq,generation})=>{
                            let unheard = quiet.unheard(&text);
                            let log = logs.begin(&turn_id);
                            log.set("source", json!(format!("{source:?}")));
                            log.set("heard", json!(text));
                            if image.is_some() { log.set("image", json!("picture shown")); }
                            let modality = match source {
                                Source::Voice => TurnModality::Voice,
                                Source::Text => TurnModality::Text,
                            };
                            if generation != handle.generation() || !handle.is_face_present() { log.set("outcome", json!("stale")); continue; }
                            if turns.len()>=8 || cancellations.contains_key(&turn_id) {log.set("outcome", json!("too_many_turns"));let _=handle.fail_turn(&turn_id).await;continue;}
                            let (cancel, mut cancelled) = watch::channel(false);
                            cancellations.insert(turn_id.clone(), cancel);
                            let page_foreground = backend.page_foreground(focus_seq);
                            let mut target=if image.is_some() { Ok(("computer".to_owned(), String::new())) } else { backend.route_with_context(focus_seq) };
                            if let Ok((domain, _)) = &mut target
                                && domain != "computer"
                                && bridge.offers_browser()
                                && coglet_llm::computer::browser::names_chrome(&text)
                            {
                                *domain = "computer".into();
                            }
                            let page_settings = page_settings.clone();
                            let cleaner = cleaner.clone();
                            let cogent = cogent.clone();
                            let history = history.clone();
                            let quiet = quiet.clone();
                            let epoch = backend.computer_session();
                            let turn_gate = turn_gates.entry(target.as_ref().map(|(domain, _)| domain.clone()).unwrap_or_default()).or_default().clone();
                            let (backend,bridge,handle,resolver,model,llm_endpoint,language)=(backend.clone(),bridge.clone(),handle.clone(),resolver.clone(),settings.model.clone(),settings.llm_endpoint.clone(),settings.language.clone());
                            turns.spawn(async move {
                                let (target, foreground_name)=match target {
                                    Ok(target)=>target,
                                    Err(reason)=>{log.set("outcome", json!("no_route"));log.set("error", json!(reason));let _=handle.speak(&turn_id,&reason,true).await;let _=handle.fail_turn(&turn_id).await;return turn_id;}
                                };
                                log.set("route", json!(target));
                                log.set("app_in_front", json!(foreground_name));
                                let asked = tokio::time::Instant::now();
                                let mut looking = tokio::task::JoinSet::new();
                                if target == "computer" {
                                    let (bridge, log) = (bridge.clone(), log.clone());
                                    looking.spawn(async move {
                                        let began = std::time::Instant::now();
                                        let context = screen_context(bridge).await;
                                        log.phase("context_fetch", began);
                                        context
                                    });
                                }
                                let cogent = cogent.filter(|_| target == "computer");
                                let catching_up = cogent.clone().map(|c| {
                                    let observe = log.observer();
                                    tokio::task::spawn_blocking(move || {
                                        let began = std::time::Instant::now();
                                        let result = c.catch_up();
                                        observe("catch_up", began);
                                        result
                                    })
                                });
                                let custody = std::time::Instant::now();
                                if backend.attention_call(&target,&turn_id,false).await.is_err() {log.set("error", json!("attention refused"));let _=handle.fail_turn(&turn_id).await;return turn_id;}
                                let _turn_guard = {
                                    tokio::select! {
                                        biased;
                                        _ = async { let _ = cancelled.wait_for(|v| *v).await; } => {
                                            log.set("outcome", json!("cancelled"));
                                            let _=handle.fail_turn(&turn_id).await;
                                            let _=backend.attention_call(&target,&turn_id,true).await;
                                            return turn_id;
                                        },
                                        guard = turn_gate.lock() => guard,
                                    }
                                };
                                log.phase("turn_custody", custody);
                                let mut unheard = unheard;
                                if backend.computer_session() != epoch || handle.generation() != generation {
                                    log.set("outcome", json!("stale"));
                                    let _=handle.fail_turn(&turn_id).await;
                                    let _=backend.attention_call(&target,&turn_id,true).await;
                                    return turn_id;
                                }
                                // With an app in front that answers, the question is for that app.
                                if target == "computer" && image.is_none()
                                    && !(bridge.offers_browser() && coglet_llm::computer::browser::names_chrome(&text))
                                    && let Some(question) = apps::shared_question(&quiet, &text)
                                    && let Some((cogent, app)) = cogent.clone().zip(backend.runtime_app_at(focus_seq))
                                {
                                    let (session, face) = (backend.clone(), handle.clone());
                                    let current = move || session.computer_session() == epoch && face.generation() == generation;
                                    if apps::answer(&backend, &handle, cogent, app, &turn_id, &question, matches!(source, Source::Voice), current, cancelled.clone(), &log, &quiet).await.is_break() {
                                        let _=backend.attention_call(&target,&turn_id,true).await;
                                        return turn_id;
                                    }
                                }
                                let (prior, places, withheld, private_before): (cogent::Past, Vec<Option<Value>>, Vec<bool>, bool) = {
                                    let mut h = history.lock().unwrap();
                                    let session = backend.computer_session();
                                    if h.0 != session { h.1.clear(); h.0 = session; }
                                    let (prior, places) = h.1.iter().map(|r| (r.said.clone(), r.place.clone())).unzip();
                                    (prior, places, h.1.iter().map(|r| r.withheld).collect(), quiet.holds())
                                };
                                // Abort of the async task must fence surviving blocking work too.
                                let stopped = Arc::new(AtomicBool::new(false));
                                let stop_notify = Arc::new(Notify::new());
                                let guard = CancelOnDrop::with_notify(stopped.clone(), stop_notify.clone());
                                let original_words = text.clone();
                                let text = if !matches!(source, Source::Voice) || !cleaner.enabled() { text }
                                else if target == "computer" { coglet_llm::transcript_cleaner::strip_asr_prefix(&text).to_owned() }
                                else {
                                    let asked = tokio::time::Instant::now();
                                    let context = super::cleaner::voice_context(&target, &foreground_name, backend.domain_recent_turns(&target));
                                    let raw = text.clone();
                                    let cancelled = cancelled.clone();
                                    let stopped = stopped.clone();
                                    let cleaned = tokio::task::spawn_blocking(move || cleaner.clean_blocking(&raw, &context, || !stopped.load(Ordering::Acquire) && !*cancelled.borrow() && cancelled.has_changed().is_ok()))
                                        .await.ok().flatten();
                                    log.step("clean", json!({"took_ms":asked.elapsed().as_millis() as u64,"changed":cleaned.as_ref().is_some_and(|c| *c != text),"fallback":cleaned.is_none()}));
                                    cleaned.unwrap_or(text)
                                };
                                log.set("text", json!(text));
                                if *cancelled.borrow() || backend.computer_session() != epoch || handle.generation() != generation {
                                    log.set("outcome", json!(if *cancelled.borrow() { "cancelled" } else { "stale" }));
                                    let _=handle.fail_turn(&turn_id).await;
                                    let _=backend.attention_call(&target,&turn_id,true).await;
                                    return turn_id;
                                }
                                use coglet_llm::computer::context as facts;
                                let preparing = std::time::Instant::now();
                                let context = tokio::select! {
                                    biased;
                                    _ = async { let _ = cancelled.wait_for(|v| *v).await; } => Value::Null,
                                    seen = tokio::time::timeout(context::remaining(facts::WAIT, asked), looking.join_next()) => match seen {
                                        Ok(Some(Ok(context))) => context,
                                        _ => Value::Null,
                                    },
                                };
                                drop(looking);
                                let context = if context.is_null() { facts::fallback(&foreground_name, asked.elapsed() > LATE) } else { context };
                                let place = facts::place(&context);
                                let (prior, places) = if let (Some(cogent), Some(catching_up)) = (&cogent, catching_up) {
                                    let left = context::remaining(cogent::WAIT, asked);
                                    let state = match tokio::time::timeout(left, catching_up).await {
                                        Ok(Ok(Ok(()))) => "caught_up",
                                        Ok(Ok(Err(why))) => why,
                                        _ => "late",
                                    };
                                    log.set("cogent", json!(state));
                                    cogent.joined(prior, places, &withheld)
                                } else { (prior, places) };
                                log.phase("preparation_wait", preparing);
                                let image_shown = image.is_some();
                                let result = tokio::select! {
                                    biased;
                                    _=cancelled.wait_for(|v| *v)=>Err(()),
                                    result=tokio::time::timeout(if target == "computer" { COMPUTER_TURN } else { DOMAIN_TURN },
                                        run_turn(&backend,&bridge,&handle,&resolver,&model,&llm_endpoint,TurnRequest { target: &target, turn: &turn_id, text: &text, original_words: &original_words, image, modality, language, history: prior, stopped, stop_notify, log: log.clone(), context: &context, places, shared: cogent.is_some(), public_search_queries: super::chrome::PublicSearchQueries::default(), page_settings, page_foreground }))=>result.map_err(|_| ()),
                                };
                                drop(guard);
                                match &result {
                                    _ if *cancelled.borrow() => log.set("outcome", json!("cancelled")),
                                    Ok(Ok(reply)) => { log.set("outcome", json!("done")); log.set("reply", json!(reply)); },
                                    Ok(Err(error)) => { log.set("outcome", json!("failed")); log.set("error", json!(error)); },
                                    Err(()) => log.set("outcome", json!("timed_out")),
                                }
                                let text = if image_shown { format!("(I showed you a picture.) {text}") } else { text };
                                let completed = match result {
                                    Ok(Ok(reply)) if !*cancelled.borrow() => {
                                        if target != "computer" {
                                            backend.record_domain_turn(&target, epoch, &text, reply.as_deref());
                                            None
                                        } else { reply.map(|reply| (text, reply)) }
                                    },
                                    Ok(Ok(_)) => None,
                                    _ => { let _=handle.fail_turn(&turn_id).await; None }
                                };
                                if completed.is_none() && log.read_private() { quiet.start(); }
                                if let Some((text, reply)) = completed {
                                    // Cogora cannot forget: do not share private turns or secret talk.
                                    let private = log.read_private() || secret_talk::names_secret(&text, &reply);
                                    let withheld = private || private_before;
                                    unheard.answered();
                                    if private { quiet.start(); } else if private_before { quiet.count(); }
                                    if withheld && cogent.is_some() { log.set("cogent_told", json!(false)); }
                                    if let Some(cogent) = cogent.filter(|_| !withheld) {
                                        let id = crate::hash::sha256_hex(format!("{turn_id} {:?}", std::time::SystemTime::now()).as_bytes());
                                        cogent.note(id, &text, &reply);
                                        tokio::spawn(async move {
                                            let telling = cogent.clone();
                                            if tokio::task::spawn_blocking(move || telling.tell()).await.is_ok_and(|told| told.is_ok()) { return; }
                                            tokio::time::sleep(cogent::PAUSE).await;
                                            let _ = tokio::task::spawn_blocking(move || cogent.tell()).await;
                                        });
                                    }
                                    let mut history = history.lock().unwrap();
                                    if backend.computer_session() == epoch && handle.generation() == generation && backend.get_snapshot().face_present {
                                        if history.1.len() == coglet_llm::computer::HISTORY_TURNS { history.1.pop_front(); }
                                        let said = (coglet_llm::computer::bounded_history_text(&text), coglet_llm::computer::bounded_history_text(&reply));
                                        history.1.push_back(Remembered { said, place, withheld });
                                        if facts::turned_off(&context) { for r in history.1.iter_mut() { r.place = None; } }
                                    }
                                }
                                drop(unheard);
                                drop(_turn_guard);
                                let _=backend.attention_call(&target,&turn_id,true).await;
                                turn_id
                            });
                        },
                        Some(FaceInbound::ConsumeUpdates { domain, turn_id, generation }) => {
                            if generation != handle.generation() || !handle.is_face_present() {
                                continue;
                            }
                            if turns.len() >= 8
                                || cancellations.contains_key(&turn_id)
                                || !valid_companion_domain(&domain)
                            {
                                let _ = handle.fail_turn(&turn_id).await;
                                continue;
                            }
                            let (cancel, mut cancelled) = watch::channel(false);
                            cancellations.insert(turn_id.clone(), cancel);
                            let epoch = backend.computer_session();
                            let (backend, handle) = (backend.clone(), handle.clone());
                            turns.spawn(async move {
                                if *cancelled.borrow()
                                    || backend.computer_session() != epoch
                                    || handle.generation() != generation
                                {
                                    let _ = handle.fail_turn(&turn_id).await;
                                    return turn_id;
                                }
                                let Ok((label, items)) = backend.consume_domain_updates(&domain).await else {
                                    let _ = handle.fail_turn(&turn_id).await;
                                    return turn_id;
                                };
                                if *cancelled.borrow()
                                    || backend.computer_session() != epoch
                                    || handle.generation() != generation
                                {
                                    let _ = handle.fail_turn(&turn_id).await;
                                    return turn_id;
                                }
                                let spoken = unread::spoken(&label, &items);
                                let spoke = tokio::select! {
                                    biased;
                                    _ = cancelled.wait_for(|v| *v) => Ok(false),
                                    res = tokio::time::timeout(
                                        std::time::Duration::from_secs(120),
                                        handle.speak(&turn_id, &spoken, true),
                                    ) => match res {
                                        Ok(Ok(done)) => Ok(done),
                                        _ => Err(()),
                                    },
                                };
                                let finished = match spoke {
                                    Ok(true) if !*cancelled.borrow() => {
                                        handle.finish_turn(&turn_id).await.unwrap_or(false)
                                    }
                                    _ => false,
                                };
                                if !finished {
                                    let _ = handle.fail_turn(&turn_id).await;
                                }
                                turn_id
                            });
                        },
                        Some(FaceInbound::DismissUpdates { domain, ids }) => {
                            if backend.dismiss_domain_updates(&domain, ids).await.is_err() {
                                eprintln!("unread update dismissal failed");
                            }
                        },
                        Some(FaceInbound::Cancel {turn_id})=>{
                            if let Some(cancel) = cancellations.get(&turn_id) { cancel.send_replace(true); }
                        },
                        None=>break,
                    }
                }
            }
            turns.shutdown().await;
        });
        Ok(Self {
            face,
            stop: Some(stop),
            bridge: runtime_bridge,
            tasks: [domain_task, host]
                .into_iter()
                .chain(pages)
                .chain(apps)
                .collect(),
            logs: turn_logs,
            arbitration,
        })
    }
    /// Keeps what is known of the requests that this stop cuts short. Call it first:
    /// the app that started the hub may already be gone.
    pub fn log_interrupted(&self) {
        self.logs.finish(std::time::Duration::from_secs(1));
    }
    pub async fn shutdown(mut self) {
        if let Some(arbitration) = self.arbitration.take() {
            arbitration.shutdown().await;
        }
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if !self.tasks.is_empty() {
            let first = self.tasks.remove(0);
            let _ = first.await;
        }
        for task in self.tasks.drain(..) {
            task.abort();
            let _ = task.await;
        }
        self.log_interrupted();
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        for task in &self.tasks {
            task.abort();
        }
    }
}
use super::turn_request::TurnRequest;
#[path = "context.rs"]
mod context;
use context::{LATE, screen_context};
fn progress_step(step: coglet_llm::computer::progress::Step) -> ProgressStep {
    use coglet_llm::computer::progress::Step;
    match step {
        Step::Thinking => ProgressStep::Thinking,
        Step::Searching => ProgressStep::Searching,
        Step::Reading => ProgressStep::Reading,
        Step::Working => ProgressStep::Working,
    }
}
async fn run_turn(
    backend: &Arc<AppPresenceBackend>,
    bridge: &Arc<Bridge>,
    face: &FaceHandle,
    secrets: &SecretResolver,
    model: &str,
    llm_endpoint: &str,
    request: TurnRequest<'_>,
) -> Result<Option<String>, String> {
    let TurnRequest {
        target,
        turn,
        text,
        original_words,
        modality,
        image,
        language,
        history,
        stopped,
        stop_notify,
        log,
        context,
        places,
        shared,
        public_search_queries,
        page_settings,
        page_foreground,
    } = request;
    let context = context.clone();
    let mut completed = None;
    if target == "computer" {
        let deadline = std::time::Instant::now() + COMPUTER_TURN;
        let mut page = match page_foreground
            .as_ref()
            .filter(|p| backend.page_foreground(None).as_ref() == Some(*p))
        {
            Some((_, bundle)) => super::page::Page::discover(page_settings, bundle, &context).await,
            None => None,
        };
        let page_backend = backend.clone();
        let (mut catalog, mut coglets) = super::chrome::split(bridge.catalog()?);
        if page.is_some() {
            super::page::offer(&mut catalog);
        }
        if let Some(offered) = &mut coglets {
            super::chrome::offer_search(&catalog, offered, &public_search_queries);
        }
        let domain_updates = backend
            .recent_and_held_domain_updates()
            .await
            .map_err(|_| "domain updates unavailable")?;
        let (bridge, secrets, model, llm_endpoint, text) = (
            bridge.clone(),
            secrets.clone(),
            model.to_owned(),
            llm_endpoint.to_owned(),
            text.to_owned(),
        );
        #[cfg(feature = "chrome-coglets")]
        let original_words = original_words.to_owned();
        #[cfg(not(feature = "chrome-coglets"))]
        let _ = original_words;
        let runtime = tokio::runtime::Handle::current();
        let app_turn = turn.to_owned();
        face.track_progress(turn);
        let (shown, shown_turn) = (face.clone(), turn.to_owned());
        let mut app = AppCalls::default();
        let result = tokio::task::spawn_blocking(move || {
            let key = secrets("openai").map_err(|_| "planner credential unavailable")?;
            let steps = log.clone();
            #[cfg(feature = "chrome-coglets")]
            let (coglet_model, coglet_endpoint, coglet_language) =
                (model.clone(), llm_endpoint.clone(), language.clone());
            // The same screen facts as the planner gets.
            #[cfg(feature = "chrome-coglets")]
            let facts = {
                use coglet_llm::computer::context;
                let earlier = context::earlier(&places);
                context::facts(&context).map(|mut facts| {
                    if !earlier.is_empty() {
                        facts["earlier"] = json!(earlier);
                    }
                    facts
                })
            };
            #[cfg(feature = "chrome-coglets")]
            let (mut task_done, mut warm) = {
                use coglet_llm::computer::context::page_in_front;
                let likely = facts.as_ref().is_some_and(page_in_front);
                let offered = coglets.as_deref().filter(|_| likely && page.is_none());
                (false, offered.map(super::chrome::Warm::start))
            };
            #[cfg(not(feature = "chrome-coglets"))]
            let _ = coglets;
            let planner = coglet_llm::computer::Planner::with_endpoint(model, llm_endpoint)
                .map_err(|_| "planner unavailable")?
                .with_pasted_image(image.as_ref().map(|i| i.data_url()))
                .with_domain_updates(domain_updates)
                .with_context(&context)
                .with_places(&places)
                .with_shared_history(shared)
                .with_language(language)
                .with_deadline(deadline)
                .with_trace(move |step, value| steps.step(step, value))
                .with_steps(move |step| shown.progress(&shown_turn, progress_step(step)));
            let active = |spare: Duration| {
                !stopped.load(Ordering::Acquire) && std::time::Instant::now() + spare < deadline
            };
            let mut perform = |cap: &str, args: serde_json::Value| {
                if cap.starts_with("web_page.") {
                    if page_backend.page_foreground(None) != page_foreground { page = None; }
                    return Ok(match page.as_mut().filter(|_| active(Duration::ZERO)) {
                        Some(page) => runtime.block_on(page.perform(cap, args, deadline, || active(Duration::ZERO) && page_backend.page_foreground(None) == page_foreground)),
                        None => json!({"error":"page_unavailable"}),
                    });
                }
                if super::media::handles(cap) {
                    if !active(super::media::LONGEST) {
                        return Ok(json!({"error": "deadline_exceeded"}));
                    }
                    return Ok(bridge.make_image(cap, &args, || active(Duration::ZERO)));
                }
                if accounts::reads(cap) {
                    return Ok(bridge.read_account(cap, &args, active(accounts::LONGEST)));
                }
                runtime
                    .block_on(async {
                        if !active(Duration::ZERO) {
                            return Err("turn cancelled".to_owned());
                        }
                        let mut call =
                            json!({"kind":"tool_call","capability":cap,"arguments":args});
                        let press = cap == super::chrome::PRESS;
                        let desktop = coglet_llm::computer::is_desktop_computer_use(cap);
                        let concurrent = coglet_llm::computer::is_concurrent_tool(cap);
                        let value = if press || cap == LOOK || browser::is_browser(cap) {
                            // The app ties the browser task to its own live turn.
                            call["turn_id"] = json!(app_turn);
                            let left =
                                deadline.saturating_duration_since(std::time::Instant::now());
                            let asks = press || coglet_llm::computer::browser::may_ask(cap);
                            app.browser(browser_wait(asks, left), || async {
                                let mut reply = bridge.request("computer", call).await?;
                                reply.next_within(COMPUTER_TURN).await
                            })
                            .await?
                        } else if desktop {
                            let left =
                                deadline.saturating_duration_since(std::time::Instant::now());
                            let Some(wait) = desktop_wait(cap, left) else {
                                return Ok(json!({"error": "deadline_exceeded"}));
                            };
                            if !concurrent && app.unanswered {
                                not_sent()
                            } else {
                                bind_turn_call(&mut call, &app_turn, Some(wait));
                                let mut reply = bridge.request("computer", call).await?;
                                let notified = stop_notify.notified();
                                tokio::pin!(notified);
                                notified.as_mut().enable();
                                if stopped.load(Ordering::Acquire) {
                                    bridge.send_cancel("computer", &app_turn).await;
                                    return Err("turn cancelled".to_owned());
                                }
                                tokio::select! {
                                    biased;
                                    _ = &mut notified => {
                                        bridge.send_cancel("computer", &app_turn).await;
                                        return Err("turn cancelled".to_owned());
                                    }
                                    answer = reply.next_within(wait) => match answer {
                                        Ok(value) => value,
                                        Err(err) if err == "domain reply timeout" => {
                                            if !concurrent {
                                                app.unanswered = true;
                                            }
                                            json!({"kind":"tool_result","result":{"error":"deadline_exceeded"}})
                                        }
                                        Err(err) => return Err(err),
                                    }
                                }
                            }
                        } else if app.unanswered {
                            not_sent()
                        } else if cap.starts_with("media.") {
                            let left =
                                deadline.saturating_duration_since(std::time::Instant::now());
                            let wait = media_wait(left);
                            bind_media_call(&mut call, &app_turn, wait);
                            app.browser(wait, || async {
                                let mut reply = bridge.request("computer", call).await?;
                                reply.next_within(COMPUTER_TURN).await
                            })
                            .await?
                        } else {
                            bridge.request("computer", call).await?.next().await?
                        };
                        if value["kind"] != "tool_result" {
                            return Err("invalid tool reply".to_owned());
                        }
                        Ok(value["result"].clone())
                    })
                    .map_err(|error| {
                        log.step("tool_failed", json!({"tool":cap,"error":error}));
                        "Computer tool failed".to_owned()
                    })
            };
            planner
                .run_while_with_modality(
                    &key,
                    &text,
                    modality,
                    &history,
                    &catalog,
                    || active(Duration::ZERO),
                    |cap, args| {
                        #[cfg(feature = "chrome-coglets")]
                        if let (coglet_llm::computer::browser::TASK, Some(offered)) =
                            (cap, &coglets)
                        {
                            use coglet_llm::computer::browser::{MAY_HAVE_ACTED, ONE_TASK, first};
                            if std::mem::replace(&mut task_done, true) {
                                return Ok(json!({"error": ONE_TASK}));
                            }
                            let warm = warm
                                .take()
                                .unwrap_or_else(|| super::chrome::Warm::start(offered));
                            let left =
                                deadline.saturating_duration_since(std::time::Instant::now());
                            let task = super::chrome::Task {
                                offered,
                                model: &coglet_model,
                                endpoint: &coglet_endpoint,
                                key: &key,
                                task: args["task"].as_str().unwrap_or(&text),
                                words: &original_words,
                                public_search_queries: &public_search_queries,
                                spoken: matches!(modality, TurnModality::Voice),
                                facts: facts.clone(),
                                language: coglet_language.as_deref(),
                                left: left.saturating_sub(TO_REPORT),
                                first: first(&args),
                                replied: &|kind, at, reply| log.step_at(kind, at, reply),
                            };
                            let mut browser = |cap: &str, args: serde_json::Value| {
                                let called = std::time::Instant::now();
                                let result = perform(cap, args.clone())?;
                                let took = called.elapsed().as_millis() as u64;
                                let mut kept = result.clone();
                                let pictured = ["browser.picture", LOOK].contains(&cap);
                                if pictured && let Some(data) = kept.get_mut("data") {
                                    // The model sees it, but no log holds it.
                                    *data = json!(format!("{} bytes", data.as_str().map_or(0, str::len)));
                                }
                                log.step("chrome", json!({"tool":cap,"took_ms":took,"args":args,"result":kept}));
                                Ok(result)
                            };
                            return Ok(match task.run(warm, &mut browser, &|| active(TO_ANSWER)) {
                                Ok(answer) => json!({"answer": answer}),
                                Err(failed) => {
                                    log.step("chrome_failed", json!({"error":failed.reason,"may_have_acted":failed.may_have_acted}));
                                    json!({"error": if failed.may_have_acted {
                                        MAY_HAVE_ACTED
                                    } else if active(Duration::ZERO) {
                                        "unavailable"
                                    } else {
                                        "cancelled"
                                    }})
                                }
                            });
                        }
                        perform(cap, args)
                    },
                )
                .map_err(|error| {
                    log.set("planner_error", json!(error));
                    "Computer planner failed".to_owned()
                })
        })
        .await
        .map_err(|_| "planner worker failed")??;
        if !face
            .speak(turn, &result, true)
            .await
            .map_err(|_| "speech failed")?
        {
            return Err("speech suppressed".into());
        }
        completed = Some(result);
    } else {
        let mut reply = bridge
            .request(
                target,
                json!({"kind":"conversation_turn","turn_id":turn,"text":text}),
            )
            .await?;
        face.track_progress(turn);
        face.progress(turn, ProgressStep::Working);
        let mut done = false;
        let mut speech = Vec::new();
        for _ in 0..64 {
            let value = reply.next().await?;
            match value["kind"].as_str() {
                Some("speech") => {
                    let text = value["text"]
                        .as_str()
                        .filter(|s| s.len() <= 4096)
                        .ok_or("invalid speech")?;
                    speech.push(text.to_owned());
                    let last = value["final_chunk"].as_bool().unwrap_or(false);
                    face.speak(turn, text, last)
                        .await
                        .map_err(|_| "speech failed")?;
                    if !last {
                        face.progress(turn, ProgressStep::Working);
                    }
                }
                Some("mood") => {
                    let m = &value["mood"];
                    let mood = coglet_proto::conversation::Mood {
                        name: m["name"].as_str().ok_or("invalid mood")?.into(),
                        intensity: u32::try_from(m["intensity"].as_u64().ok_or("invalid mood")?)
                            .map_err(|_| "invalid mood")?,
                        duration_ms: u32::try_from(
                            m["duration_ms"].as_u64().ok_or("invalid mood")?,
                        )
                        .map_err(|_| "invalid mood")?,
                    };
                    face.mood(turn, mood).await.map_err(|_| "mood failed")?;
                }
                Some("done") => {
                    done = true;
                    break;
                }
                _ => return Err("invalid domain turn reply".into()),
            }
        }
        if !done {
            return Err("domain reply budget exceeded".into());
        }
        if !speech.is_empty() {
            completed = Some(speech.join(" "));
        }
    }
    if !face
        .finish_turn(turn)
        .await
        .map_err(|_| "speech completion failed")?
    {
        return Err("completion suppressed".into());
    }
    Ok(completed)
}
#[cfg(test)]
mod browser_wait_tests {
    use super::*;
    #[test]
    fn a_wait_always_leaves_time_to_answer() {
        let seconds =
            |asks, left| browser_wait(asks, Duration::from_secs(left)).map(|wait| wait.as_secs());
        assert_eq!(seconds(true, 300), Some(240));
        assert_eq!(seconds(true, 160), Some(110));
        assert_eq!(seconds(true, 80), Some(30));
        assert_eq!(seconds(true, 79), None, "too short to read a card");
        assert_eq!(seconds(false, 300), Some(75));
        assert_eq!(seconds(false, 60), Some(10));
        assert_eq!(seconds(false, 50), None);
        assert_eq!(seconds(false, 0), None);
    }
    #[tokio::test(start_paused = true)]
    async fn nothing_is_sent_after_an_unanswered_call() {
        let mut app = AppCalls::default();
        let wait = Some(Duration::from_secs(110));
        let answered = app.browser(wait, || async { Ok(json!("answer")) }).await;
        assert_eq!(answered.unwrap(), json!("answer"));
        assert!(!app.unanswered);
        let gone = app.browser(wait, || async { Err("gone".to_owned()) }).await;
        assert!(gone.is_err(), "a lost app still ends the turn");
        let start = tokio::time::Instant::now();
        let card = app.browser(wait, std::future::pending).await.unwrap();
        assert_eq!(card["result"]["error"], "deadline_exceeded");
        assert_eq!(start.elapsed(), Duration::from_secs(110));
        let mut sent = false;
        let next = app
            .browser(wait, || {
                sent = true;
                async { Ok(json!("late")) }
            })
            .await;
        assert_eq!(next.unwrap(), not_sent());
        assert!(!sent);
    }
    #[tokio::test]
    async fn a_call_without_enough_time_is_not_sent() {
        let mut app = AppCalls::default();
        let result = app
            .browser(None, || async { panic!("must not be sent") })
            .await;
        assert_eq!(result.unwrap(), not_sent());
        assert!(!app.unanswered, "later calls may still fit");
    }
}
#[cfg(test)]
mod cleaner_cancellation_tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn abort_during_secret_refresh_never_sends_transcript() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let (entered, entering) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let released = Mutex::new(released);
        let pool = Arc::new(super::super::cleaner::CleanerPool::new(
            format!(
                "http://{}/v1/chat/completions",
                listener.local_addr().unwrap()
            ),
            "gpt-5.4-mini".into(),
            Arc::new(move |_| {
                entered.send(()).unwrap();
                released.lock().unwrap().recv().unwrap();
                Ok("test-only-key".into())
            }),
        ));
        let (done, completion) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let stopped = Arc::new(AtomicBool::new(false));
            let _guard = CancelOnDrop::new(stopped.clone());
            tokio::task::spawn_blocking(move || {
                let result = pool.clean_blocking("private transcript", &Default::default(), || {
                    !stopped.load(Ordering::Acquire)
                });
                let _ = done.send(result);
            })
            .await
            .unwrap();
        });
        tokio::task::spawn_blocking(move || {
            entering
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap()
        })
        .await
        .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        release.send(()).unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), completion)
                .await
                .unwrap()
                .unwrap(),
            None
        );
        assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    }
}
