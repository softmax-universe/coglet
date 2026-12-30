//! Guest for the runtime tests: a Worker, an Aggregator and a Judge in one, told by
//! `/code/worker.json` what to do. Two revisions differ in that file only.
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use coglet_kinds::contract::{Aggregator, Condensed, Judge, Score, Worker};
use coglet_kinds::step::{ReadCode, code_json};
use coglet_kinds::{Coglet, Cx, Files, Input, Outcome, Split, run_split};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Behaviour {
    /// What it answers a job with.
    reply: String,
    #[serde(default)]
    split: bool,
    #[serde(default)]
    fail_save: bool,
    #[serde(default)]
    crash_save: bool,
    /// A job with this spec, or an item like it, traps.
    crash_on: Value,
    /// As a judge: the score of an answer, by the `reply` that made it.
    #[serde(default)]
    scores: BTreeMap<String, u32>,
}

/// Lasts for the life of the coglet, whatever code it has.
#[derive(Default, Serialize, Deserialize)]
struct State {
    done: u64,
    streams: BTreeMap<String, Vec<Value>>,
}

impl Coglet for Behaviour {
    type State = State;
    fn open(read: &mut ReadCode<'_>) -> Result<Self, HostError> {
        code_json(read, "/code/worker.json")
    }
    fn handle(&self, state: &mut State, input: Input, cx: &mut Cx) -> Result<(), HostError> {
        let Input::Message(m) = input else {
            return Ok(());
        };
        let message = json!({"kind": m.kind, "body": m.body});
        if let Ok(Worker::Job { id, spec }) = serde_json::from_value(message.clone()) {
            state.done += 1;
            assert!(spec != self.crash_on, "told to crash");
            let answer = json!({"by": self.reply, "done": state.done, "spec": spec});
            let result = Outcome::Ok(answer);
            return cx.tell(&m.from, &Worker::Done { id, result });
        }
        if let Ok(Judge::Evidence { id, evidence }) = serde_json::from_value(message.clone()) {
            let by = evidence["result"]["ok"]["by"].as_str().unwrap_or_default();
            let score = self.scores.get(by).copied().unwrap_or(0);
            let reason = format!("made by {by}");
            let result = Outcome::Ok(Score { score, reason });
            return cx.tell(&m.from, &Judge::Score { id, result });
        }
        match serde_json::from_value(message) {
            Ok(Aggregator::Item { id, stream, item }) => {
                let items = state.streams.entry(stream.clone()).or_default();
                items.push(item.clone());
                assert!(item != self.crash_on, "told to crash");
                // Every third item closes a window.
                if items.len() == 3 {
                    let summary = condense(&std::mem::take(items));
                    let message = Aggregator::Summary {
                        id,
                        stream,
                        summary,
                    };
                    return cx.tell(&m.from, &message);
                }
                Ok(())
            }
            Ok(Aggregator::Ask { id, stream }) => {
                let items = state.streams.get(&stream).map_or(&[][..], Vec::as_slice);
                let result = Outcome::Ok(condense(items));
                cx.tell(&m.from, &Aggregator::Answer { id, result })
            }
            _ => Ok(()),
        }
    }
}

fn condense(items: &[Value]) -> Condensed {
    Condensed {
        items: items.len() as u64,
        content: items.iter().filter_map(Value::as_u64).sum::<u64>().into(),
    }
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    run_split::<Behaviour, H>(ctx, events)
}

impl Split for Behaviour {
    type Index = Vec<String>;
    fn splits(&self) -> bool {
        self.split
    }
    fn save(&self, state: &State, files: &mut Files) -> Result<Self::Index, HostError> {
        files.put("done", state.done.to_string().as_bytes())?;
        // Exercise WASI unlink in the same transaction, including a missing file.
        files.put("retired", b"old")?;
        files.remove("retired")?;
        files.remove("retired")?;
        for (stream, items) in &state.streams {
            let bytes =
                serde_json::to_vec(items).map_err(|e| HostError::Encoding(e.to_string()))?;
            files.put(&format!("streams/{stream}"), &bytes)?;
        }
        assert!(!self.crash_save, "told to crash in save");
        if self.fail_save {
            return Err(HostError::Conflict);
        }
        Ok(state.streams.keys().cloned().collect())
    }
    fn load(&self, index: Self::Index, files: &mut Files) -> Result<State, HostError> {
        let done = files.get("done")?.ok_or(HostError::InvalidArgument)?;
        let done = serde_json::from_slice(&done).map_err(|e| HostError::Encoding(e.to_string()))?;
        let mut streams = BTreeMap::new();
        for stream in index {
            let bytes = files
                .get(&format!("streams/{stream}"))?
                .ok_or(HostError::InvalidArgument)?;
            let items =
                serde_json::from_slice(&bytes).map_err(|e| HostError::Encoding(e.to_string()))?;
            streams.insert(stream, items);
        }
        Ok(State { done, streams })
    }
}
