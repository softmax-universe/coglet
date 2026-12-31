//! The site coglet of a first-party page: it lets another coglet read what the page shows
//! and ask it to act, through the page's own adapter. No model takes part.
//!
//! A `router.message` with `{"op": "describe"}` or `{"op": "act", "payload_json": TEXT}` in its
//! payload is answered with a `page.reply`: `{"status": "succeeded", "result": ...}`, or
//! `{"status": ..., "error": {"code", "message", "retryable"}}`. Other messages are ignored.
use crate::{act, manifest};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

// A file of its own here, so that no line of `lib.rs` moves in other guests' Wasm.
#[path = "inbox.rs"]
mod inbox;

/// The page actions that are open, oldest first.
const PENDING: &str = "/data/pending.json";
const MOST_PENDING: usize = 16;
/// As `page.act` in `core/src/page.catalog.json`. More than that would stop this coglet.
const MOST_ACT: usize = 16 * 1024;

#[derive(Deserialize, Serialize)]
struct Pending {
    id: String,
    sender: String,
    correlation_id: String,
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let manifest = manifest(ctx)?;
    let mut pending: Vec<Pending> = inbox::json_file(ctx, PENDING)?;
    let mut inbox_read = false;
    for event in events {
        match event.kind.as_str() {
            "router.message" => {
                let payload = serde_json::to_value(&event.payload).unwrap_or_default();
                let text = |name: &str| payload[name].as_str().unwrap_or_default();
                let said: Value = serde_json::from_str(text("payload_json")).unwrap_or_default();
                let mut from = Pending {
                    id: String::new(),
                    sender: text("sender_path").to_owned(),
                    correlation_id: event.correlation_id.clone(),
                };
                let (capability, args) = match said["op"].as_str() {
                    Some("describe") => ("page.describe", json!({})),
                    Some("act") => match said["payload_json"].as_str() {
                        Some(wanted) if wanted.len() <= MOST_ACT => {
                            ("page.act", json!({ "payload_json": wanted }))
                        }
                        _ => {
                            let why = "act needs a payload_json of at most 16 KiB";
                            let body = failed("invalid_argument", why);
                            reply(ctx, &manifest, &from, body, event)?;
                            continue;
                        }
                    },
                    _ => continue,
                };
                from.id = act(ctx, &manifest, capability, args, event)?;
                if pending.len() >= MOST_PENDING {
                    let oldest = pending.remove(0);
                    let body = failed("resource_exhausted", "the page did not answer in time");
                    reply(ctx, &manifest, &oldest, body, event)?;
                }
                pending.push(from);
            }
            // What became of an action. The first one finds all that is new. What became of
            // a reply is not wanted.
            "runtime.inbox" if !inbox_read => {
                inbox_read = true;
                let wanted: Vec<_> = pending.iter().map(|p| p.id.clone()).collect();
                for mut outcome in inbox::news(ctx, &wanted)? {
                    let open = pending.iter().position(|p| outcome["id"] == *p.id);
                    let Some(open) = open else { continue };
                    if let Some(fields) = outcome.as_object_mut() {
                        fields.remove("id");
                        fields.remove("correlation_id");
                    }
                    let to = pending.remove(open);
                    reply(ctx, &manifest, &to, outcome, event)?;
                }
            }
            _ => {}
        }
    }
    let bytes = serde_json::to_vec(&pending).map_err(|_| HostError::InvalidArgument)?;
    ctx.write_file(PENDING, &bytes)
}

fn failed(code: &str, message: &str) -> Value {
    json!({"status": "failed", "error": {"code": code, "message": message, "retryable": false}})
}

fn reply<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    to: &Pending,
    body: Value,
    cause: &Event,
) -> Result<(), HostError> {
    let args = json!({
        "target_path": to.sender, "kind": "page.reply", "correlation_id": to.correlation_id,
        "payload_json": body.to_string(),
    });
    act(ctx, manifest, "router.send", args, cause).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use coglet_guest_rust::{Action, Operation};
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Fake {
        files: BTreeMap<String, Vec<u8>>,
        actions: Vec<Action>,
        step: u64,
    }

    impl Host for Fake {
        fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
            if matches!(op, Operation::Emit) {
                self.actions.push(Action::from_cbor(bytes).unwrap());
            }
            0
        }
        fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
            Ok(self.files.get(path).cloned())
        }
        fn read_file_range(
            &mut self,
            path: &str,
            offset: u64,
            limit: usize,
        ) -> Result<Option<Vec<u8>>, HostError> {
            Ok(self.files.get(path).map(|bytes| {
                let from = bytes.len().min(offset as usize);
                bytes[from..bytes.len().min(from + limit)].to_vec()
            }))
        }
        fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
            self.files.insert(path.into(), bytes.into());
            Ok(())
        }
    }

    impl Fake {
        fn new() -> Self {
            let mut fake = Self::default();
            let manifest = json!({"id": format!("coglet:{}", "1".repeat(64))});
            let bytes = manifest.to_string().into_bytes();
            fake.files.insert("/code/manifest.json".into(), bytes);
            fake
        }
        /// One step for one event. Returns what it asked for.
        fn wake(&mut self, kind: &str, payload: Value) -> Vec<(String, Value)> {
            self.step += 1;
            let event: Event = serde_json::from_value(json!({
                "source": format!("coglet:{}", "1".repeat(64)), "kind": kind, "seq": self.step,
                "logical_time": 0, "payload": payload, "correlation_id": "2".repeat(32),
            }))
            .unwrap();
            let step = self.step;
            wake(&mut Context::new(self, step, 0, 7), &[event]).unwrap();
            let asked = |a: Action| (a.capability, serde_json::to_value(a.args).unwrap());
            std::mem::take(&mut self.actions)
                .into_iter()
                .map(asked)
                .collect()
        }
        fn hears(&mut self, said: Value) -> Vec<(String, Value)> {
            let payload = json!({"sender_path": "/user/alex/asker", "kind": "page.ask",
                "payload_json": said.to_string()});
            self.wake("router.message", payload)
        }
        /// The inbox gets the outcome of the oldest open action.
        fn came_back(&mut self, mut outcome: Value) -> Vec<(String, Value)> {
            let pending: Vec<Pending> = serde_json::from_slice(&self.files[PENDING]).unwrap();
            outcome["id"] = pending.first().map_or("other", |p| &p.id).into();
            let row = json!({"id": format!("row-{}", self.step), "event": {"payload": outcome}});
            let inbox = self.files.entry("/data/inbox.jsonl".into()).or_default();
            inbox.extend(format!("{row}\n").bytes());
            self.wake("runtime.inbox", json!({}))
        }
    }

    fn replied(actions: &[(String, Value)]) -> Value {
        let [(capability, args)] = actions else {
            panic!("one reply, not {actions:?}");
        };
        assert_eq!(capability, "router.send");
        assert_eq!(args["target_path"], "/user/alex/asker");
        assert_eq!(args["kind"], "page.reply");
        assert_eq!(args["correlation_id"], "2".repeat(32));
        serde_json::from_str(args["payload_json"].as_str().unwrap()).unwrap()
    }

    // Opt-in local browser harness. Only synthetic requests/outcomes cross stdin/stdout.
    #[test]
    #[ignore = "requires the local browser integration harness"]
    fn browser_roundtrip_fixture() {
        use std::io::{BufRead, Write};
        let mut fake = Fake::new();
        for line in std::io::stdin().lock().lines() {
            let command: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let actions = if command["op"] == "outcome" {
                fake.came_back(command["outcome"].clone())
            } else {
                fake.hears(command)
            };
            println!("BRIDGE:{}", serde_json::to_string(&actions).unwrap());
            std::io::stdout().flush().unwrap();
        }
    }

    #[test]
    fn describe_and_act_are_asked_of_the_page_and_answered_once() {
        let mut fake = Fake::new();
        for (said, capability, args, result) in [
            (
                json!({"op": "describe"}),
                "page.describe",
                json!({}),
                json!({"text": "a page"}),
            ),
            (
                json!({"op": "act", "payload_json": "{}"}),
                "page.act",
                json!({"payload_json": "{}"}),
                json!({"payload_json": "{\"did\":1}"}),
            ),
        ] {
            assert_eq!(fake.hears(said), [(capability.to_owned(), args)]);
            let done = json!({"status": "succeeded", "result": result});
            assert_eq!(replied(&fake.came_back(done.clone())), done);
            // What became of the reply asks for nothing.
            assert!(fake.came_back(json!({"status": "succeeded"})).is_empty());
        }
    }

    #[test]
    fn errors_are_passed_on_and_other_messages_are_ignored() {
        let mut fake = Fake::new();
        fake.hears(json!({"op": "describe"}));
        let why = failed("unavailable", "the page is hidden");
        assert_eq!(replied(&fake.came_back(why.clone())), why);
        for said in [
            json!({"op": "act"}),
            json!({"op": "act", "payload_json": "é".repeat(MOST_ACT / 2 + 1)}),
        ] {
            let body = replied(&fake.hears(said));
            assert_eq!(body["error"]["code"], "invalid_argument");
        }
        assert!(fake.hears(json!({"line": "hello"})).is_empty());
        assert!(fake.hears(json!({"status": "succeeded"})).is_empty());
    }

    #[test]
    fn the_oldest_of_too_many_open_actions_is_answered_and_forgotten() {
        let mut fake = Fake::new();
        for _ in 0..MOST_PENDING {
            assert_eq!(fake.hears(json!({"op": "describe"})).len(), 1);
        }
        let actions = fake.hears(json!({"op": "describe"}));
        assert_eq!(actions[0].0, "page.describe");
        assert_eq!(
            replied(&actions[1..])["error"]["code"],
            "resource_exhausted"
        );
    }
}
