//! Recording-only consumer of the pinned Bridge. No live dispatch path exists.
use anyhow::{Context, Result, bail, ensure};
use coglet_llm::sfmd_view::{AdapterApi, Bridge, MAX_VIEW_BYTES};
use coglet_types::{Act, Capabilities, Grants, Read};
use serde::{Deserialize, Deserializer, de};
use serde_json::{Value, json};
use std::{fmt, marker::PhantomData, path::PathBuf};

const MAX_STEPS: usize = 128;

#[derive(clap::Args)]
pub struct Args {
    #[arg(long)]
    catalog: PathBuf,
    #[arg(long)]
    recording: PathBuf,
    #[arg(long)]
    expected_pin: String,
    #[arg(long)]
    capabilities: PathBuf,
    #[arg(long)]
    grants: PathBuf,
    #[arg(long)]
    coglet: String,
    #[arg(long)]
    epoch: u64,
    #[arg(long)]
    logical_time: u64,
}

// Local file framing, not a protocol: payloads are existing generated CBOR.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recording {
    #[serde(deserialize_with = "bounded")]
    steps: Vec<Step>,
    #[serde(deserialize_with = "bounded")]
    responses: Vec<Response>,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Step {
    Open { view: String, request: String },
    Act { request: String },
    Index { page: usize },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    kind: Direction,
    request: String,
    response: String,
}
#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Direction {
    Read,
    Act,
}

// Do not honor untrusted sequence size hints or allocate an unbounded list.
fn bounded<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    struct Limit<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Limit<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "at most {MAX_STEPS} entries")
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut a: A) -> Result<Vec<T>, A::Error> {
            let mut out = Vec::new();
            while let Some(item) = a.next_element()? {
                if out.len() == MAX_STEPS {
                    return Err(de::Error::custom("replay step/response limit"));
                }
                out.push(item);
            }
            Ok(out)
        }
    }
    d.deserialize_seq(Limit(PhantomData))
}
fn bytes(text: &str) -> Result<Vec<u8>> {
    ensure!(text.len() <= 2 * MAX_VIEW_BYTES, "record byte limit");
    hex::decode(text).context("invalid recorded hex bytes")
}

enum Request {
    Open(String, Read),
    Act(Act),
    Index(usize),
}
struct Reply {
    kind: Direction,
    request: Vec<u8>,
    response: Vec<u8>,
    rejected_read: bool,
}
struct Tape {
    replies: std::collections::VecDeque<Reply>,
    // A tape mismatch is a malformed recording, not a refused Bridge step.
    invalid: bool,
}
impl Tape {
    fn consume(
        &mut self,
        kind: Direction,
        request: Vec<u8>,
    ) -> coglet_llm::sfmd_view::Result<Vec<u8>> {
        let Some(reply) = self.replies.front() else {
            self.invalid = true;
            return Err("missing recorded response".into());
        };
        if reply.kind != kind || reply.request != request {
            self.invalid = true;
            return Err("recorded request/order mismatch".into());
        }
        let reply = self.replies.pop_front().expect("checked front");
        if reply.rejected_read {
            return Err("recorded read refusal".into());
        }
        Ok(reply.response)
    }
}
impl AdapterApi for Tape {
    fn observe(&mut self, read: &Read) -> coglet_llm::sfmd_view::Result<Vec<u8>> {
        self.consume(Direction::Read, read.to_cbor()?)
    }
    fn act(&mut self, act: &Act) -> coglet_llm::sfmd_view::Result<Vec<u8>> {
        self.consume(Direction::Act, act.to_cbor()?)
    }
}

impl Args {
    pub fn execute(self) -> Result<Value> {
        // Four regular local inputs, each <= 1 MiB: <= 4 MiB cumulative input.
        // All parsing (including tails), typed decoding and replay precede output.
        let mut bridge = Bridge::new(super::views(&self.catalog)?, &self.expected_pin)
            .map_err(anyhow::Error::msg)?;
        let caps: Capabilities = super::load(&self.capabilities)?;
        let grants: Grants = super::load(&self.grants)?;
        caps.to_cbor().map_err(anyhow::Error::msg)?;
        grants.to_cbor().map_err(anyhow::Error::msg)?;
        crate::checked("coglet-id", &json!(self.coglet))?;
        let recording: Recording = super::load(&self.recording)?;
        let requests = recording
            .steps
            .into_iter()
            .map(|s| -> Result<Request> {
                Ok(match s {
                    Step::Index { page } => Request::Index(page),
                    Step::Open { view, request } => {
                        ensure!(view.len() <= 80, "view name limit");
                        let raw = bytes(&request)?;
                        let read = Read::from_cbor(&raw).map_err(anyhow::Error::msg)?;
                        ensure!(
                            read.to_cbor().map_err(anyhow::Error::msg)? == raw,
                            "noncanonical Read"
                        );
                        Request::Open(view, read)
                    }
                    Step::Act { request } => {
                        let raw = bytes(&request)?;
                        let act = Act::from_cbor(&raw).map_err(anyhow::Error::msg)?;
                        ensure!(
                            act.to_cbor().map_err(anyhow::Error::msg)? == raw,
                            "noncanonical Act"
                        );
                        Request::Act(act)
                    }
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut replies = std::collections::VecDeque::new();
        for r in recording.responses {
            let request = bytes(&r.request)?;
            let response = bytes(&r.response)?;
            let rejected_read = match r.kind {
                Direction::Read => {
                    let read = Read::from_cbor(&request).map_err(anyhow::Error::msg)?;
                    let v: Value = coglet_types::decode_typed("read-reply", &response)
                        .map_err(anyhow::Error::msg)?;
                    ensure!(
                        v["correlation_id"] == read.correlation_id,
                        "read reply binding mismatch"
                    );
                    v["ok"] == false
                }
                Direction::Act => {
                    let act = Act::from_cbor(&request).map_err(anyhow::Error::msg)?;
                    let v: Value = coglet_types::decode_typed("action-outcome", &response)
                        .map_err(anyhow::Error::msg)?;
                    ensure!(
                        v["id"] == act.action.id
                            && v["correlation_id"] == act.action.correlation_id,
                        "outcome binding mismatch"
                    );
                    false
                }
            };
            replies.push_back(Reply {
                kind: r.kind,
                request,
                response,
                rejected_read,
            });
        }
        let mut tape = Tape {
            replies,
            invalid: false,
        };
        let root = bridge.root();
        let index = bridge
            .index(
                0,
                &caps,
                &grants,
                &self.coglet,
                self.epoch,
                self.logical_time,
            )
            .map_err(anyhow::Error::msg)?;
        let mut results = Vec::new();
        for request in requests {
            let result = match request {
                Request::Index(page) => bridge
                    .index(
                        page,
                        &caps,
                        &grants,
                        &self.coglet,
                        self.epoch,
                        self.logical_time,
                    )
                    .map(|text| json!({"index": text})),
                Request::Open(view, read) => {
                    if read.grant_epoch != self.epoch {
                        Err("snapshot epoch mismatch".into())
                    } else {
                        bridge.open(&view, &read, &caps, &grants, &self.coglet, self.logical_time, &mut tape)
                            .map(|(text, response)| json!({"view":text,"response":hex::encode(response)}))
                    }
                }
                Request::Act(act) => {
                    if act.grant_epoch != self.epoch {
                        Err("snapshot epoch mismatch".into())
                    } else {
                        bridge
                            .act(
                                &act,
                                &caps,
                                &grants,
                                &self.coglet,
                                self.logical_time,
                                &mut tape,
                            )
                            .map(|response| json!({"response":hex::encode(response)}))
                    }
                }
            };
            if tape.invalid {
                bail!("missing or mismatched recorded response/order");
            }
            results.push(match result {
                Ok(value) => json!({"accepted":true,"result":value}),
                Err(error) => json!({"accepted":false,"refusal":error}),
            });
        }
        ensure!(
            tape.replies.is_empty(),
            "extra unconsumed recorded responses"
        );
        Ok(
            json!({"offline":true,"authority":"caller-supplied historical snapshots only; no actual execution or current authority",
            "document_pin":bridge.document_pin(),"root":root,"index":index,"steps":results}),
        )
    }
}
