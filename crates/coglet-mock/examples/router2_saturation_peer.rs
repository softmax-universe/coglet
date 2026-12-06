//! Saturated-stream control-fairness peer for router2 on both backends.
//!
//! The router's trusted-local raw QUIC connection to an enrolled device is
//! saturated with held bulk streams. The device-side `Session` scheduler (the
//! production `coglet_proto` transport shared by `router2-reference` and
//! `router2-mock`) must still service control methods, refuse excess bulk with
//! retryable `resource_exhausted` without reaching the handler, and admit the
//! identical refused frame once capacity returns. Requests, scripted replies,
//! hold/release schedule and expected handler order all come from
//! `generate_router2_saturation_cases.py`; no observed reply is an expectation.
//! Trusted-local raw sender seam: not Kernel sender policy, not DeviceHandler.
use coglet_mock::hub::Result;
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
    wire,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, task::JoinHandle};

#[path = "support/router2_backend.rs"]
pub mod backend;
use backend::Backend;

#[derive(Default)]
struct Log {
    started: Vec<String>,
    done: Vec<String>,
    released: BTreeSet<String>,
}

/// Scripted device. Only ids in `hold` block until released; every answer is the
/// generator's, looked up by correlation id.
struct Script {
    replies: BTreeMap<String, Value>,
    hold: BTreeSet<String>,
    log: Mutex<Log>,
    changed: tokio::sync::Notify,
}
impl Script {
    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.log.lock().expect("script log")
    }
    fn count(&self, id: &str) -> usize {
        self.log().started.iter().filter(|s| *s == id).count()
    }
    fn release(&self, ids: &[String]) {
        self.log().released.extend(ids.iter().cloned());
        self.changed.notify_waiters();
    }
}
impl OperationHandler for Script {
    fn handle<'a>(
        &'a self,
        _: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let id = request["correlation_id"].as_str().unwrap_or("").to_owned();
            self.log().started.push(id.clone());
            self.changed.notify_waiters();
            loop {
                let wake = self.changed.notified();
                tokio::pin!(wake);
                wake.as_mut().enable();
                if !self.hold.contains(&id) || self.log().released.contains(&id) {
                    break;
                }
                wake.await;
            }
            self.log().done.push(id.clone());
            self.changed.notify_waiters();
            self.replies
                .get(&id)
                .cloned()
                .unwrap_or_else(|| json!({"type":"error","correlation_id":id,"error":{"code":"internal","message":"unscripted","retryable":false}}))
        })
    }
}

fn expectation(case: &str) -> Result<Value> {
    let out = std::process::Command::new("python3")
        .arg("crates/coglet-mock/generate_router2_saturation_cases.py")
        .arg("--case")
        .arg(case)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "independent expectation failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

async fn unary(connection: &iroh::endpoint::Connection, request: Value) -> Result<Value> {
    let (mut send, mut recv) = connection.open_bi().await?;
    wire::write_frame(&mut send, &request).await?;
    send.finish()?;
    let reply =
        tokio::time::timeout(Duration::from_secs(12), wire::read_frame(&mut recv)).await??;
    let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
    if eof.is_some() {
        return Err("trailing unary bytes".into());
    }
    Ok(reply)
}

fn same(got: &Value, want: &Value, what: &str) -> Result<()> {
    if got == want {
        Ok(())
    } else {
        Err(format!("saturation {what} differs: got {got} expected {want}").into())
    }
}

async fn settle(
    script: &Script,
    held: &mut BTreeMap<String, JoinHandle<Result<Value>>>,
    ids: &[String],
    expected: &BTreeMap<String, Value>,
) -> Result<()> {
    script.release(ids);
    for id in ids {
        let task = held.remove(id).ok_or("release names an unheld stream")?;
        let reply = tokio::time::timeout(Duration::from_secs(8), task).await???;
        same(&reply, &expected[id], "released held reply")?;
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let case = std::env::var("COGLET_CONFORMANCE_CASE")?;
    let expected = expectation(&case)?;
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let requests = expected["requests"].as_array().ok_or("requests")?;
    let kinds: Vec<&str> = expected["kinds"]
        .as_array()
        .ok_or("kinds")?
        .iter()
        .map(|k| k.as_str().ok_or("kind"))
        .collect::<std::result::Result<_, _>>()?;
    let replies = expected["replies"].as_array().ok_or("replies")?;
    let held_ids: BTreeSet<String> = expected["held"]
        .as_array()
        .ok_or("held")?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or("held id"))
        .collect::<std::result::Result<_, _>>()?;
    // Admitted/held answers by id; a refused id is later admitted with its own answer.
    let mut scripted = BTreeMap::new();
    for (index, kind) in kinds.iter().enumerate() {
        if *kind != "refused" {
            scripted.insert(
                requests[index]["correlation_id"]
                    .as_str()
                    .ok_or("id")?
                    .to_owned(),
                replies[index].clone(),
            );
        }
    }
    let script = Arc::new(Script {
        replies: scripted.clone(),
        hold: held_ids.clone(),
        log: Mutex::default(),
        changed: tokio::sync::Notify::new(),
    });

    let router = Backend::start().await?;
    let device = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[3; 32]))
        .bind()
        .await?;
    router.kernel().open_window(Duration::from_secs(60)).await?;
    let token = "11".repeat(32);
    router
        .kernel()
        .test_invite(
            device.id(),
            token.clone(),
            Duration::from_secs(60),
            vec![Grant {
                method: "hub.health".into(),
                target: None,
                expires: u64::MAX,
                generation: 0,
            }],
        )
        .await?;
    let session = Session::new(
        device.connect(router.addr(), ALPN).await?,
        device.id(),
        Role::Device,
    )?;
    let serving = tokio::spawn(session.clone().serve(script.clone()));
    let enrolled = session
        .request(
            json!({"method":"hub.enroll","target":null,"timeout_ms":2000,
            "correlation_id":"ff".repeat(16),
            "params":{"offer":{"versions":["2.0"]},"invite":token}}),
        )
        .await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("real router enrollment failed".into());
    }
    let connection = router
        .connection(device.id())
        .await
        .ok_or("router lost accepted connection")?;
    eprintln!("COGLET_ROUTER_READY");

    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut held: BTreeMap<String, JoinHandle<Result<Value>>> = BTreeMap::new();
    let mut released: BTreeSet<String> = BTreeSet::new();
    let mut index = 0usize;
    for step in fixture["steps"].as_array().ok_or("steps")? {
        if step.get("send").is_none() {
            if step.get("match").is_none() {
                return Err("unsupported saturation schedule step".into());
            }
            continue;
        }
        let frame = wire::read_frame(&mut input).await?;
        same(&frame, &requests[index], "neutral input frame")?;
        let id = frame["correlation_id"].as_str().ok_or("id")?.to_owned();
        if let Some(ids) = expected["release"][index.to_string()].as_array() {
            let ids: Vec<String> = ids
                .iter()
                .map(|v| v.as_str().map(str::to_owned).ok_or("release id"))
                .collect::<std::result::Result<_, _>>()?;
            released.extend(ids.iter().cloned());
            settle(&script, &mut held, &ids, &scripted).await?;
        }
        match kinds[index] {
            "held" => {
                let c = connection.clone();
                held.insert(
                    id.clone(),
                    tokio::spawn(async move { unary(&c, frame).await }),
                );
                tokio::time::timeout(Duration::from_secs(5), async {
                    while script.count(&id) == 0 {
                        tokio::task::yield_now().await;
                    }
                })
                .await?;
            }
            kind => {
                let before = script.count(&id);
                let reply = unary(&connection, frame).await?;
                same(&reply, &replies[index], kind)?;
                if kind == "refused" {
                    // The refused stream's provisional classification slot is
                    // released when its server task retires, just after FIN;
                    // settle so the next control request tests slot sixteen,
                    // not a teardown race.
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                let verdict = {
                    let log = script.log();
                    let starts = log.started.iter().filter(|s| **s == id).count();
                    match kind {
                        // A refused frame never reaches the handler (no operation ID consumed).
                        "refused" if starts != before => {
                            Err("refused bulk stream reached the handler")
                        }
                        // A serviced control stream finished while every unreleased
                        // held stream was still unresolved.
                        "control"
                            if !log.done.contains(&id)
                                || held_ids
                                    .iter()
                                    .any(|h| !released.contains(h) && log.done.contains(h)) =>
                        {
                            Err("control was not serviced under saturation")
                        }
                        "admitted" if before != 0 || starts != 1 => {
                            Err("retry was not admitted exactly once")
                        }
                        _ => Ok(()),
                    }
                };
                verdict?;
                wire::write_frame(&mut output, &reply).await?;
                output.flush().await?;
            }
        }
        for (hid, task) in &held {
            if task.is_finished() {
                return Err(format!("held stream {hid} retired before its release").into());
            }
        }
        index += 1;
    }
    if index != requests.len() {
        return Err("fixture steps differ from independent request inventory".into());
    }
    let rest: Vec<String> = held.keys().cloned().collect();
    settle(&script, &mut held, &rest, &scripted).await?;
    let order: Vec<Value> = script.log().started.iter().map(|s| json!(s)).collect();
    same(
        &Value::Array(order),
        &expected["handler_order"],
        "handler order",
    )?;
    drop(serving);
    device.close().await;
    router.close().await?;
    Ok(())
}
