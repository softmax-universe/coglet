//! Opt-in local mock development session. No router/provider connection.
//! The supervisor selects the fixture and grant before starting MCP; tool arguments
//! cannot select files, replace the guest, change grants or attach to production.
use anyhow::{Context, Result, ensure};
use coglet_runtime::trace::{Limits, Store, ai_log::AiLogQuery};
use coglet_runtime::{Engine, EngineReport, MockEngine, Runtime, StepHost};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, Write};

mod checkpoint;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_CALLS: usize = 128;

/// A supervisor-owned mock program. Request IDs vary with the attempted step,
/// not with returned journal data; independent replay executes the same program.
struct ThinkEngine(Value);
impl Engine for ThinkEngine {
    fn execute(
        &mut self,
        inputs: &Value,
        host: &mut StepHost,
    ) -> coglet_runtime::Result<EngineReport> {
        let mut script = self.0.clone();
        let step = inputs["step"].as_u64().ok_or("step")?;
        let calls = script["calls"].as_array_mut().ok_or("missing mock calls")?;
        if calls.len() > 256 {
            return Err("too many mock calls".into());
        }
        // Distinct per (step, call) so multi-request plans never collide.
        for (index, call) in calls.iter_mut().enumerate() {
            if call["op"] == "llm" {
                call["argument"]["id"] = json!(format!("{:032x}", (step << 8) | index as u64));
            }
        }
        MockEngine::new(script).execute(inputs, host)
    }
}

pub struct Session {
    fixture: Value,
    checkpoint_out: Option<std::path::PathBuf>,
    runtime: Option<Runtime>,
    grant: bool,
    // Control journal is separate from the frozen ABI journal. Query calls must
    // not create model invocations or alter the trace being queried.
    journal: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Load {
    #[serde(default)]
    replay: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scrub {
    steps: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    name: Option<String>,
    after: Option<u64>,
    #[serde(default = "default_limit")]
    limit: usize,
    pattern: Option<String>,
}
fn default_limit() -> usize {
    50
}
impl Session {
    /// `dev_grant` is trusted supervisor configuration, never a tool argument.
    /// Fixture contents are private local mock inputs, not authority to connect.
    pub fn new(fixture: Value, dev_grant: bool) -> Result<Self> {
        ensure!(dev_grant, "dev grant required");
        ensure!(
            serde_json::to_vec(&fixture)?.len() <= MAX_BYTES,
            "dev fixture too large"
        );
        Runtime::from_fixture(&fixture).map_err(anyhow::Error::msg)?;
        ensure!(
            fixture["inputs"]["engine"]["build"] == "fixture-v1",
            "mock engine required"
        );
        ensure!(
            fixture["guest_script"]["calls"]
                .as_array()
                .is_some_and(|calls| !calls.is_empty()
                    && calls.len() <= 256
                    && calls
                        .iter()
                        .all(|c| c["op"] == "llm" && c.get("argument_hex").is_none())),
            "mock think calls required"
        );
        Ok(Self {
            fixture,
            checkpoint_out: None,
            runtime: None,
            grant: dev_grant,
            journal: Vec::new(),
        })
    }
    pub fn control_journal(&self) -> &[Value] {
        &self.journal
    }
    pub fn trace(&self) -> Result<Value> {
        self.runtime
            .as_ref()
            .context("load required")?
            .export_trace(&self.fixture["inputs"]["trace_id"])
            .map_err(anyhow::Error::msg)
    }
    // Replay verifies on a clone; rebuilding separately is necessary to obtain
    // a resumable runtime rather than merely a verified/exported archive.
    fn verified_prefix(&self, records: &[Value]) -> Result<Runtime> {
        ensure!(records.len() <= 32, "dev step budget exhausted");
        ensure!(
            records.iter().all(|r| r["status"] == "committed"),
            "scrub requires committed dev steps"
        );
        let mut verifier = Runtime::from_fixture(&self.fixture).map_err(anyhow::Error::msg)?;
        let hashes = verifier
            .replay(
                records,
                &mut ThinkEngine(self.fixture["guest_script"].clone()),
            )
            .map_err(anyhow::Error::msg)?;
        let mut candidate = Runtime::from_fixture(&self.fixture).map_err(anyhow::Error::msg)?;
        for (step, expected) in records.iter().enumerate() {
            let input = self.think_input(candidate.records(), step as u64)?;
            let result = candidate
                .step(
                    &input,
                    &mut ThinkEngine(self.fixture["guest_script"].clone()),
                )
                .map_err(anyhow::Error::msg)?;
            ensure!(
                result["journal"]["status"] == "committed"
                    && result["state_hash"] == hashes[step]
                    && result["journal"] == *expected,
                "dev prefix reconstruction mismatch"
            );
        }
        let archive = candidate
            .export_trace(&self.fixture["inputs"]["trace_id"])
            .map_err(anyhow::Error::msg)?;
        ensure!(
            serde_json::to_vec(&archive)?.len() <= MAX_BYTES,
            "dev archive too large"
        );
        Ok(candidate)
    }
    fn think_input(&self, records: &[Value], step: u64) -> Result<Value> {
        let mut input = self.fixture["inputs"].clone();
        input["step"] = json!(step);
        input["logical_time"] = json!(
            input["logical_time"]
                .as_u64()
                .context("time")?
                .checked_add(step)
                .context("time overflow")?
        );
        input["previous"] = records
            .last()
            .map(|r| r["record_hash"].clone())
            .unwrap_or(Value::Null);
        input["events"] = json!([{"kind":"dev.force_think","source":input["coglet"],
            "seq":step,"logical_time":input["logical_time"],"payload":{"dev":true},
            "correlation_id":format!("{step:032x}")}]);
        Ok(input)
    }
    pub fn call(&mut self, name: &str, arguments: Value) -> Result<Value> {
        ensure!(self.grant, "dev grant required");
        ensure!(self.journal.len() < MAX_CALLS, "dev call budget exhausted");
        ensure!(
            serde_json::to_vec(&arguments)?.len() <= 4096,
            "dev arguments too large"
        );
        self.journal
            .push(json!({"dev":true,"sequence":self.journal.len()+1,"tool":name}));
        match name {
            "load" => {
                let args: Load = serde_json::from_value(arguments)?;
                let candidate = if args.replay {
                    let trace = self.trace()?;
                    let mut replay =
                        Runtime::from_fixture(&self.fixture).map_err(anyhow::Error::msg)?;
                    replay
                        .replay(
                            trace["records"].as_array().context("records")?,
                            &mut ThinkEngine(self.fixture["guest_script"].clone()),
                        )
                        .map_err(anyhow::Error::msg)?;
                    // replay verifies on a clone; import the verified archive as
                    // the current head, without dispatching retained requests.
                    Runtime::import_trace(&trace).map_err(anyhow::Error::msg)?
                } else {
                    Runtime::from_fixture(&self.fixture).map_err(anyhow::Error::msg)?
                };
                self.publish_checkpoint(&candidate)?;
                self.runtime = Some(candidate);
                Ok(json!({"dev":true,"loaded":true,"replayed":args.replay}))
            }
            "scrub" => {
                let args: Scrub = serde_json::from_value(arguments)?;
                let trace = self.trace()?;
                let records = trace["records"].as_array().context("records")?;
                ensure!(args.steps <= records.len(), "scrub steps out of range");
                let candidate = self.verified_prefix(&records[..args.steps])?;
                self.publish_checkpoint(&candidate)?;
                self.runtime = Some(candidate);
                Ok(json!({"dev":true,"steps":args.steps}))
            }
            "force_think" => {
                ensure!(arguments == json!({}), "force_think takes no arguments");
                let trace = self.trace()?;
                let records = trace["records"].as_array().context("records")?;
                ensure!(records.len() < 32, "dev step budget exhausted");
                let step = records.len() as u64;
                let input = self.think_input(records, step)?;
                let mut candidate = self.runtime.as_ref().context("load required")?.clone();
                let result = candidate
                    .step(
                        &input,
                        &mut ThinkEngine(self.fixture["guest_script"].clone()),
                    )
                    .map_err(anyhow::Error::msg)?;
                let archive = candidate
                    .export_trace(&input["trace_id"])
                    .map_err(anyhow::Error::msg)?;
                ensure!(
                    serde_json::to_vec(&archive)?.len() <= MAX_BYTES,
                    "dev archive too large"
                );
                self.publish_checkpoint(&candidate)?;
                self.runtime = Some(candidate);
                Ok(
                    json!({"dev":true,"step":step,"status":result["journal"]["status"],
                    "state_hash":result["journal"]["output_hash"]}),
                )
            }
            "read_ai_log" => {
                let q: Query = serde_json::from_value(arguments)?;
                let bytes = serde_json::to_vec(&self.trace()?)?;
                // Reuse the authorized archive query, including its bounds,
                // privacy projection, literal filters and exclusive cursor.
                let mut store = Store::open(":memory:", Limits::default())
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let id = store
                    .ingest("dev", 0, &bytes)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                store
                    .read_ai_log(
                        &id,
                        AiLogQuery {
                            coglet: q.name.as_deref(),
                            after: q.after,
                            limit: q.limit,
                            pattern: q.pattern.as_deref(),
                        },
                    )
                    .map_err(|e| anyhow::anyhow!("{e}"))
            }
            _ => anyhow::bail!("unknown dev tool"),
        }
    }
}

/// Bounded line-delimited MCP JSON-RPC. EOF ends the session; there is no hub,
/// socket, reconnect loop, shell tool, provider or external effect dispatcher.
/// Invalid requests never echo fixture data or parser fragments to the client.
pub fn serve(reader: impl BufRead, mut writer: impl Write, session: &mut Session) -> Result<()> {
    let mut reader = reader;
    loop {
        let mut raw = Vec::new();
        let read = std::io::Read::take(&mut reader, 65537).read_until(b'\n', &mut raw)?;
        if read == 0 {
            return Ok(());
        }
        ensure!(
            raw.len() <= 65536 && raw.last() == Some(&b'\n'),
            "invalid MCP frame"
        );
        let request: Value = serde_json::from_slice(&raw).context("invalid MCP JSON")?;
        let id = request.get("id").cloned();
        if id.is_none() && request["method"] == "notifications/initialized" {
            continue;
        }
        let id = id.unwrap_or(Value::Null);
        let result = match request["method"].as_str() {
            Some("initialize") => Ok(
                json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{}},
                "serverInfo":{"name":"coglet-dev-mock","version":"1"}}),
            ),
            Some("tools/list") => Ok(json!({"tools":[
                {"name":"load","description":"Reset mock session, or independently replay current recording",
                 "inputSchema":{"type":"object","properties":{"replay":{"type":"boolean"}},"additionalProperties":false}},
                {"name":"scrub","description":"Retain a verified prefix of committed local mock dev steps",
                 "inputSchema":{"type":"object","properties":{"steps":{"type":"integer","minimum":0,"maximum":32}},
                    "required":["steps"],"additionalProperties":false}},
                {"name":"force_think","description":"Stage one dev-marked mock plan request",
                 "inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
                {"name":"read_ai_log","description":"Read bounded private AI metadata; never prompts/replies",
                 "inputSchema":{"type":"object","properties":{"name":{"type":"string"},"after":{"type":"integer","minimum":0},
                    "limit":{"type":"integer","minimum":1,"maximum":100},"pattern":{"type":"string"}},"additionalProperties":false}}
            ]})),
            Some("tools/call") => {
                match session.call(
                    request["params"]["name"].as_str().unwrap_or(""),
                    request["params"]
                        .get("arguments")
                        .cloned()
                        .unwrap_or(json!({})),
                ) {
                    Ok(value) => Ok(
                        json!({"content":[{"type":"text","text":value.to_string()}],"isError":false}),
                    ),
                    Err(_) => Ok(
                        json!({"content":[{"type":"text","text":"dev tool refused"}],"isError":true}),
                    ),
                }
            }
            _ => Err(()),
        };
        let response = match result {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(()) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"unknown method"}})
            }
        };
        serde_json::to_writer(&mut writer, &response)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
}
