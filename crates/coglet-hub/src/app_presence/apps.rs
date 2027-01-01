//! Runtime apps answer through the person's Cogent; presence grants no rights (ADR-0072).
use super::{AppPresenceBackend, cogent::Cogent, turn_log::TurnLog, web};
use crate::face_presence::FaceHandle;
use serde::Deserialize;
use serde_json::json;
use std::{collections::BTreeMap, io::Write, path::Path, sync::Arc, time::Duration};
use tokio::{
    sync::watch as signal,
    task::{JoinHandle, JoinSet},
    time::Instant,
};
const PROBE: Duration = Duration::from_secs(10);
const AGAIN: Duration = Duration::from_secs(60);
const APP_TURN: Duration = Duration::from_secs(60);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub struct RuntimeApp {
    pub runtime_id: String,
    pub path: String,
    pub app_claim: Claim,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub struct Claim {
    pub app_id: String,
    pub display_name: String,
    pub device_id: String,
}
pub(super) fn the_one<'a>(apps: &'a [RuntimeApp], bundle: &str) -> Option<&'a RuntimeApp> {
    let mut matching = apps
        .iter()
        .filter(|a| a.app_claim.app_id.eq_ignore_ascii_case(bundle));
    matching.next().filter(|_| matching.next().is_none())
}
pub fn computer_id(home: &Path) -> Option<String> {
    let folder = home.join("Library/Application Support/Softmax");
    let file = folder.join("computer-id");
    if !file.exists() {
        std::fs::create_dir_all(&folder).ok()?;
        let new = folder.join(format!("computer-id.{}", std::process::id()));
        let id = hex::encode(crate::face_presence::random16());
        std::fs::File::create(&new)
            .and_then(|mut f| f.write_all(id.as_bytes()))
            .ok()?;
        let _ = std::fs::hard_link(&new, &file);
        let _ = std::fs::remove_file(&new);
    }
    let id = std::fs::read_to_string(&file).ok()?;
    let id = id.trim();
    let fits = |b: u8| b.is_ascii_alphanumeric() || b".-_".contains(&b);
    ((1..=128).contains(&id.len()) && id.bytes().all(fits)).then(|| id.to_owned())
}
pub(super) fn start(
    backend: Arc<AppPresenceBackend>,
    cogent: Option<Arc<Cogent>>,
    shares: bool,
) -> Option<JoinHandle<()>> {
    let cogent = cogent.filter(|_| shares)?;
    let id = computer_id(Path::new(&std::env::var_os("HOME")?))?;
    Some(tokio::spawn(watch(backend, cogent, id)))
}
pub(super) fn shared_question(quiet: &super::secret_talk::Quiet, text: &str) -> Option<String> {
    (!quiet.holds() && !super::secret_talk::names_secret(text, ""))
        .then(|| super::turn_log::scrub(text))
}
fn hold_after_answer(quiet: &super::secret_talk::Quiet, question: &str, answer: &str) {
    if super::secret_talk::names_secret(question, answer) {
        quiet.start();
    }
}
#[derive(Debug, PartialEq)]
enum AppReply {
    Answer(String),
    Fallback,
    Stopped,
}
async fn request(
    backend: &Arc<AppPresenceBackend>,
    cogent: Arc<Cogent>,
    app: RuntimeApp,
    text: &str,
    voice: bool,
    current: impl Fn() -> bool + Send + Sync + 'static,
    mut cancelled: signal::Receiver<bool>,
) -> AppReply {
    let current = Arc::new(current);
    if *cancelled.borrow() || !current() {
        return AppReply::Stopped;
    }
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _guard = super::runtime::CancelOnDrop::new(stopped.clone());
    let valid = current.clone();
    let stop = cancelled.clone();
    let question = coglet_llm::transcript_cleaner::strip_asr_prefix(text).to_owned();
    let destination = app.clone();
    let presence = backend.clone();
    let asking = tokio::task::spawn_blocking(move || {
        cogent.ask_app(&app.path, Some(&question), voice, APP_TURN, || {
            !stopped.load(std::sync::atomic::Ordering::SeqCst)
                && !*stop.borrow()
                && valid()
                && presence.runtime_app_valid(&app)
        })
    });
    let answer = tokio::select! {
        biased;
        _ = cancelled.wait_for(|v| *v) => return AppReply::Stopped,
        answer = asking => answer.ok().and_then(Result::ok),
    };
    let said = answer.as_ref().and_then(|a| a["say"].as_str());
    if said.is_none() {
        let _ = backend.runtime_app_silent(&destination).await;
    }
    if *cancelled.borrow() || !current() {
        return AppReply::Stopped;
    }
    match said {
        Some(said) => AppReply::Answer(said.to_owned()),
        None => AppReply::Fallback,
    }
}
#[allow(clippy::too_many_arguments)]
pub(super) async fn answer(
    backend: &Arc<AppPresenceBackend>,
    handle: &FaceHandle,
    cogent: Arc<Cogent>,
    app: RuntimeApp,
    turn: &str,
    text: &str,
    voice: bool,
    current: impl Fn() -> bool + Send + Sync + Clone + 'static,
    cancelled: signal::Receiver<bool>,
    log: &TurnLog,
    quiet: &super::secret_talk::Quiet,
) -> std::ops::ControlFlow<()> {
    let said = match request(
        backend,
        cogent,
        app,
        text,
        voice,
        current.clone(),
        cancelled.clone(),
    )
    .await
    {
        AppReply::Fallback => return std::ops::ControlFlow::Continue(()),
        AppReply::Stopped => {
            let _ = handle.fail_turn(turn).await;
            return std::ops::ControlFlow::Break(());
        }
        AppReply::Answer(said) => said,
    };
    hold_after_answer(quiet, text, &said);
    let spoken =
        current() && !*cancelled.borrow() && handle.speak(turn, &said, true).await.unwrap_or(false);
    log.set("outcome", json!(if spoken { "done" } else { "failed" }));
    if !(spoken && handle.finish_turn(turn).await.unwrap_or(false)) {
        let _ = handle.fail_turn(turn).await;
    }
    std::ops::ControlFlow::Break(())
}
pub(super) async fn watch(backend: Arc<AppPresenceBackend>, cogent: Arc<Cogent>, computer: String) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .build();
    let Ok(client) = client else {
        return;
    };
    let mut face = crate::face_presence::PresenceBackend::subscribe(&*backend);
    let mut pause = Duration::from_secs(1);
    let mut rejected: Option<String> = None;
    loop {
        if face.wait_for(|s| s.face_present).await.is_err() {
            return;
        }
        let ended = tokio::select! {
            ended = follow(&backend, &cogent, &client, &computer, &mut rejected) => ended,
            _ = face.wait_for(|s| !s.face_present) => Ok(()),
        };
        let _ = backend.set_runtime_apps(vec![]).await;
        pause = match ended {
            Ok(()) => Duration::from_secs(1),
            Err(true) => web::LONG_PAUSE,
            Err(false) => (pause * 2).min(AGAIN),
        };
        tokio::select! {
            () = tokio::time::sleep(pause) => {}
            _ = face.wait_for(|s| !s.face_present) => {}
        }
    }
}
async fn follow(
    backend: &Arc<AppPresenceBackend>,
    cogent: &Arc<Cogent>,
    client: &reqwest::Client,
    computer: &str,
    rejected: &mut Option<String>,
) -> Result<(), bool> {
    #[derive(Deserialize)]
    struct Listed {
        apps: Vec<RuntimeApp>,
    }
    let signing = cogent.clone();
    let reject_now = rejected.take();
    let token =
        tokio::task::spawn_blocking(move || signing.auth_header(reject_now.as_deref())).await;
    let auth = token.map_err(|_| false)?.map_err(|_| false)?;
    let request = client.get(format!("{}/v1/runtimes/apps", cogent.url()));
    let request = request.header(auth.name, &auth.value).send();
    let answer = tokio::time::timeout(web::SILENCE, request).await;
    let mut response = answer.map_err(|_| false)?.map_err(|_| false)?;
    match response.status().as_u16() {
        200 => {}
        300..=399 | 401 => {
            *rejected = Some(auth.value);
            return Err(false);
        }
        status => return Err(matches!(status, 403 | 404)),
    }
    let mut front = backend.subscribe_app_presence();
    let mut probes = JoinSet::new();
    let mut tried: BTreeMap<RuntimeApp, Instant> = BTreeMap::new();
    let mut text = Vec::new();
    let mut heard = Instant::now();
    loop {
        if let Some(app) = backend.unconfirmed_app()
            && tried.get(&app).is_none_or(|at| at.elapsed() >= AGAIN)
        {
            tried.insert(app.clone(), Instant::now());
            let (cogent, listed) = (cogent.clone(), backend.clone());
            probes.spawn_blocking(move || {
                let current = || listed.runtime_app_listed(&app);
                let answer = cogent.ask_app(&app.path, None, false, PROBE, current);
                (app, answer.is_ok_and(|a| a["app"] == "ready"))
            });
        }
        tokio::select! {
            chunk = response.chunk() => {
                let Ok(Some(chunk)) = chunk else {
                    return Ok(());
                };
                heard = Instant::now();
                text.extend_from_slice(&chunk);
                while let Some(end) = text.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = text.drain(..=end).collect();
                    let Some(data) = line.strip_prefix(b"data:") else {
                        continue;
                    };
                    let mut listed: Listed = serde_json::from_slice(data).map_err(|_| false)?;
                    listed.apps.retain(|a| a.app_claim.device_id == computer);
                    tried.retain(|app, _| listed.apps.contains(app));
                    backend.set_runtime_apps(listed.apps).await.map_err(|_| false)?;
                }
                if text.len() > web::MAX_LINE {
                    return Err(false);
                }
            }
            Some(Ok((runtime, ready))) = probes.join_next() => {
                if ready {
                    backend.runtime_app_ready(&runtime).await.map_err(|_| false)?;
                }
            }
            changed = front.changed() => changed.map_err(|_| false)?,
            () = tokio::time::sleep_until(heard + web::SILENCE) => return Ok(()),
        }
    }
}
#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn an_app_answer_naming_a_secret_withholds_the_unmarked_followup() {
        let quiet = super::super::secret_talk::Quiet::default();
        let question = super::shared_question(&quiet, "help me sign in").unwrap();
        super::hold_after_answer(&quiet, &question, "What is your password?");
        assert!(super::shared_question(&quiet, "it's blue horse").is_none());
        for _ in 0..coglet_llm::computer::HISTORY_TURNS {
            quiet.count();
        }
        assert!(super::shared_question(&quiet, "hello").is_some());
        super::hold_after_answer(&quiet, "hello", "Good morning.");
        assert!(!quiet.holds());
    }
    #[test]
    #[rustfmt::skip]
    fn private_followups_stay_local_until_the_hold_expires() {
        let quiet = super::super::secret_talk::Quiet::default();
        drop(quiet.unheard("my password"));
        for _ in 0..coglet_llm::computer::HISTORY_TURNS {
            assert!(super::shared_question(&quiet, "it's blue horse").is_none());
            quiet.count();
        }
        assert_eq!(super::shared_question(&quiet, "hello").as_deref(), Some("hello"));
        quiet.start();
        assert!(super::shared_question(&quiet, "and the next one?").is_none());
    }
    #[test]
    fn app_questions_are_withheld_or_scrubbed_before_routing() {
        let quiet = super::super::secret_talk::Quiet::default();
        assert!(super::shared_question(&quiet, "my password is blue horse").is_none());
        let clean = super::shared_question(&quiet, "Cookie: sid=abcdef; b=c\nnext").unwrap();
        assert!(!clean.contains("abcdef"));
        assert!(clean.contains("next"));
    }
    use super::*;
    use crate::{Kernel, app_presence::cogent::Settings, face_presence::PresenceBackend};
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Read};
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::PermissionsExt;
    fn cogora(probed: std::sync::mpsc::Sender<String>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let window = |id: &str, device: &str| {
            json!({"runtime_id": id, "path": format!("/user/a/runtimes/{id}"), "app_claim":
                {"app_id": "com.example.Notes", "display_name": "Notes", "device_id": device,
                 "device_name": "Mac"}})
        };
        let listed = json!({"apps": [window("here", "mine"), window("away", "other")]});
        std::thread::spawn(move || {
            let mut open: Vec<TcpStream> = vec![];
            for mut stream in listener.incoming().map(Result::unwrap) {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut head, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    let line = line.to_ascii_lowercase();
                    if let Some(n) = line.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    head += &line;
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let ok = "HTTP/1.1 200 OK\r\nconnection: close\r\n";
                if head.starts_with("get /v1/runtimes/apps ") {
                    write!(stream, "{ok}\r\ndata: {listed}\n\n").unwrap();
                    open.push(stream);
                    continue;
                }
                let reply = if head.starts_with("get /v1/connect/cogent ") {
                    json!({"path": "/user/a/cogent"}).to_string()
                } else {
                    let body: Value = serde_json::from_slice(&body).unwrap();
                    let path = body["body"]["app_ask"]["path"].as_str().unwrap();
                    probed.send(path.to_owned()).unwrap();
                    let reply = if body["body"]["app_ask"]["text"].is_string() {
                        json!({"trouble": "disconnected"})
                    } else {
                        json!({"app": "ready"})
                    };
                    let said = json!({"body": {"number": body["body"]["number"],
                        "app": reply["app"], "trouble": reply["trouble"]}});
                    format!("data: {said}\n\n")
                };
                write!(stream, "{ok}content-length: {}\r\n\r\n{reply}", reply.len()).unwrap();
            }
        });
        url
    }
    #[tokio::test]
    #[rustfmt::skip]
    async fn an_app_of_this_computer_is_listed_probed_and_shown() {
        let root = tempfile::tempdir().unwrap();
        let tool = root.path().join("cloudflared");
        std::fs::write(&tool, "#!/bin/sh\necho aa.bb.cc\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
        while std::process::Command::new(&tool).output().is_err() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let host = iroh::SecretKey::generate().public();
        let sample = crate::app_presence::clock::resume(root.path()).unwrap();
        let kernel = Kernel::open_with_presence_clock(root.path(), host, Arc::new(|| Some(1)), sample.clone()).unwrap();
        let face = format!("coglet:{}", iroh::SecretKey::generate().public());
        let backend = Arc::new(AppPresenceBackend::new(kernel, &face, sample).unwrap());
        backend.init_or_upsert_face(host).await.unwrap();
        backend.set_face_present(true, "test").await.unwrap();
        let front = backend.foreground(1, "com.example.Notes".into());
        front.await.unwrap();
        let (tell, probed) = std::sync::mpsc::channel();
        let cogent = Arc::new(Cogent::new(Settings {
            cloudflared: Some(tool.clone()),
            token_socket: None,
            url: cogora(tell),
            stream_turn_logs: false,
        }));
        let watching = tokio::spawn(watch(backend.clone(), cogent.clone(), "mine".into()));
        let shown = || backend.places().iter().any(|p| p.name == "Notes");
        let until = Instant::now() + Duration::from_secs(10);
        while !shown() && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(shown());
        assert_eq!(probed.try_iter().collect::<Vec<_>>(), ["/user/a/runtimes/here"]);
        let app = backend.runtime_app_at(None).unwrap();
        let (cancel, cancelled) = signal::channel(false);
        for (current, stop, expected) in [
            (true, false, AppReply::Fallback),
            (false, false, AppReply::Stopped),
            (true, true, AppReply::Stopped),
        ] {
            backend.runtime_app_ready(&app).await.unwrap();
            cancel.send(stop).unwrap();
            let reply = request(&backend, cogent.clone(), app.clone(), "hello", false, move || current, cancelled.clone()).await;
            assert_eq!(reply, expected);
            if current && !stop {
                assert!(backend.runtime_app_at(None).is_none());
            }
        }
        for update in [ vec![], vec![RuntimeApp { path: "/replacement".into(), ..app.clone() }], vec![app.clone(), app.clone()], ] {
            backend.set_runtime_apps(vec![app.clone()]).await.unwrap(); backend.runtime_app_ready(&app).await.unwrap();
            let entered = root.path().join("entered"); let release = root.path().join("release");
            let _ = std::fs::remove_file(&entered); let _ = std::fs::remove_file(&release);
            std::fs::write(&tool, format!("#!/bin/sh\ntouch '{}'\nwhile test ! -f '{}'; do sleep 0.01; done\necho aa.bb.cc\n", entered.display(), release.display())).unwrap();
            let (tell, sent) = std::sync::mpsc::channel(); let c = Arc::new(Cogent::new(Settings { cloudflared: Some(tool.clone()),
                token_socket: None, url: cogora(tell), stream_turn_logs: false })); let (b, a, stop) = (backend.clone(), app.clone(), cancelled.clone());
            cancel.send(false).unwrap(); let asking =
                tokio::spawn(async move { request(&b, c, a, "hello", false, || true, stop).await });
            let until = Instant::now() + Duration::from_secs(5); while !entered.exists() && Instant::now() < until {
                tokio::time::sleep(Duration::from_millis(5)).await; } assert!(entered.exists());
            backend.set_runtime_apps(update).await.unwrap(); std::fs::write(&release, "").unwrap();
            assert!(!backend.runtime_app_listed(&app)); // Also fences a waiting probe.
            assert_eq!(asking.await.unwrap(), AppReply::Fallback); assert!(sent.try_iter().next().is_none()); }
        backend.set_face_present(false, "test").await.unwrap();
        assert!(!shown());
        watching.abort();
        std::fs::write(root.path().join("signed-out"), "#!/bin/sh\nexit 1\n").unwrap();
        let tool = root.path().join("signed-out");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
        backend.set_face_present(true, "test").await.unwrap();
        let front = backend.foreground(2, "com.example.Notes".into());
        front.await.unwrap();
        let (tell, probed) = std::sync::mpsc::channel();
        let cogent = Arc::new(Cogent::new(Settings {
            cloudflared: Some(tool.clone()),
            token_socket: None,
            url: cogora(tell),
            stream_turn_logs: false,
        }));
        let watching = tokio::spawn(watch(backend.clone(), cogent, "mine".into()));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!shown());
        assert!(probed.try_iter().next().is_none());
        watching.abort();
    }
}
