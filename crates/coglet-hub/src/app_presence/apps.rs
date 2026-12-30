//! First-party app claims. A fresh owner snapshot selects a destination, never a grant.
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read};

pub const ATHENA: &str = "com.softmax.athena.desktop";
#[derive(Deserialize)]
pub struct App {
    pub runtime_id: String,
    pub path: String,
    pub app_claim: Claim,
}
#[derive(Deserialize)]
pub struct Claim {
    pub app_id: String,
    pub device_id: String,
}
#[derive(Deserialize)]
pub struct Snapshot {
    pub apps: Vec<App>,
}
/// Shared convention: $HOME/.config/softmax/computer-id, random nonsecret ID.
/// Only a participating app creates it. Missing/invalid means unknown, never IP matching.
pub fn computer_id() -> Option<String> {
    let path =
        std::path::PathBuf::from(std::env::var_os("HOME")?).join(".config/softmax/computer-id");
    let mut bytes = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(130)
        .read_to_string(&mut bytes)
        .ok()?;
    let id = bytes.trim();
    (!id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
    .then(|| id.to_owned())
}
pub fn select(snapshot: Snapshot, device: &str) -> Result<App, &'static str> {
    let mut matches = snapshot
        .apps
        .into_iter()
        .filter(|a| a.app_claim.app_id == ATHENA && a.app_claim.device_id == device);
    let app = matches
        .next()
        .ok_or("Athena is not connected on this computer.")?;
    if matches.next().is_some() {
        return Err("More than one Athena window is connected. Choose one in Athena.");
    }
    let valid = |s: &str| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
    };
    if !valid(&app.runtime_id)
        || !app.path.starts_with("/user/")
        || !app.path.split('/').skip(1).all(valid)
    {
        return Err("Athena advertised an invalid destination.");
    }
    Ok(app)
}
impl super::cogent::Cogent {
    /// One bounded owner SSE snapshot and correlated question; never retries uncertain sends.
    pub fn ask_athena(&self, text: &str, id: &str) -> Result<String, &'static str> {
        let device = computer_id().ok_or("The shared computer identity is unavailable.")?;
        self.with_app_connection(|send, cogent| {
            exchange(
                &|path, body| send(path, body).map(|r| Box::new(r) as Box<dyn Read>),
                cogent,
                &device,
                text,
                id,
            )
        })
    }
}
type AppSend<'a> = dyn Fn(&str, Option<&Value>) -> Result<Box<dyn Read>, &'static str> + 'a;
fn exchange(
    send: &AppSend<'_>,
    cogent: &str,
    device: &str,
    text: &str,
    id: &str,
) -> Result<String, &'static str> {
    let stream = send("/v1/runtimes/apps", None)?;
    let mut snapshot = None;
    for line in BufReader::new(stream.take(512 * 1024)).lines() {
        let line = line.map_err(|_| "App presence disconnected.")?;
        if let Some(data) = line.strip_prefix("data:") {
            snapshot =
                Some(serde_json::from_str::<Snapshot>(data).map_err(|_| "Invalid app presence.")?);
            break;
        }
    }
    let app = select(snapshot.ok_or("App presence unavailable.")?, device)?;
    let owner = |path: &str| {
        path.strip_prefix("/user/")
            .and_then(|p| p.split('/').next())
            .map(str::to_owned)
    };
    if owner(cogent).is_none() || owner(cogent) != owner(&app.path) {
        return Err("App presence belongs to a different owner.");
    }
    let question = json!({"id":id,"runtime_id":app.runtime_id,"target_path":format!("{}/babybear",app.path),"text":text});
    let body = json!({"kind":"cogent.ask","timeout_ms":120000,"body":{"number":1,"app_question":question}});
    let response = send(&format!("/v1/coglets{cogent}:ask"), Some(&body))?;
    for line in BufReader::new(response.take(512 * 1024)).lines() {
        let line = line.map_err(|_| "Athena disconnected; the outcome is unknown.")?;
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let v: Value = serde_json::from_str(data).map_err(|_| "Invalid Athena reply.")?;
        let b = &v["body"];
        if b["id"] == id && b["runtime_id"] == app.runtime_id && b["number"] == 1 {
            return b["say"]
                .as_str()
                .filter(|s| s.len() <= 8000)
                .map(str::to_owned)
                .ok_or("Invalid Athena answer.");
        }
    }
    Err("Athena did not answer; the outcome is unknown. Check before retrying.")
}
#[cfg(test)]
mod tests {
    use super::*;
    fn app(id: &str, device: &str) -> App {
        App {
            runtime_id: id.into(),
            path: format!("/user/owner/runtimes/{id}"),
            app_claim: Claim {
                app_id: ATHENA.into(),
                device_id: device.into(),
            },
        }
    }
    #[test]
    fn exchange_correlates_and_preserves_denial_disconnect_and_wrong_owner() {
        use std::cell::Cell;
        for mode in ["ok", "denied", "disconnect", "wrong_owner", "stale"] {
            let calls = Cell::new(0);
            let send = |path: &str, body: Option<&Value>| -> Result<Box<dyn Read>, &'static str> {
                calls.set(calls.get() + 1);
                if path == "/v1/runtimes/apps" {
                    let owner = if mode == "wrong_owner" {
                        "other"
                    } else {
                        "owner"
                    };
                    let data = json!({"apps":[{"runtime_id":"r1","path":format!("/user/{owner}/runtimes/r1"),"app_claim":{"app_id":ATHENA,"device_id":"here"}}]});
                    return Ok(Box::new(std::io::Cursor::new(format!("data: {data}\n\n"))));
                }
                assert_eq!(path, "/v1/coglets/user/owner/cogent:ask");
                assert_eq!(body.unwrap()["body"]["app_question"]["runtime_id"], "r1");
                if mode == "denied" {
                    return Err("denied");
                }
                if mode == "disconnect" {
                    return Ok(Box::new(std::io::empty()));
                }
                let runtime = if mode == "stale" { "old" } else { "r1" };
                Ok(Box::new(std::io::Cursor::new(format!(
                    "data: {}\n\n",
                    json!({"body":{"id":"q1","runtime_id":runtime,"number":1,"say":"Screen answer"}})
                ))))
            };
            let result = exchange(
                &send,
                "/user/owner/cogent",
                "here",
                "What is on screen?",
                "q1",
            );
            if mode == "ok" {
                assert_eq!(result, Ok("Screen answer".into()));
            } else {
                assert!(result.is_err());
            }
            assert_eq!(calls.get(), if mode == "wrong_owner" { 1 } else { 2 });
        }
    }
    #[test]
    fn destinations_are_live_unique_and_computer_local() {
        assert!(
            select(
                Snapshot {
                    apps: vec![app("one", "here")]
                },
                "here"
            )
            .is_ok()
        );
        assert!(select(Snapshot { apps: vec![] }, "here").is_err());
        assert!(
            select(
                Snapshot {
                    apps: vec![app("one", "elsewhere")]
                },
                "here"
            )
            .is_err()
        );
        assert!(
            select(
                Snapshot {
                    apps: vec![app("one", "here"), app("two", "here")]
                },
                "here"
            )
            .is_err()
        );
        assert!(
            select(
                Snapshot {
                    apps: vec![app("../bad", "here")]
                },
                "here"
            )
            .is_err()
        );
    }
}
