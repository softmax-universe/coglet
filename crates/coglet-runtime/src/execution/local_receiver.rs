//! Trusted local host composition, not a wire endpoint or a source of grants.
use crate::{Result, RuntimeService};
use serde_json::{Value, json};

/// Borrowed access to the existing runtime receiver on its owner thread.
///
/// The embedding implements its gateway's Receiver trait by delegating here.
/// `current` must check the current grant, Stop state and immutable binding
/// generation for the exact coglet and pinned sender, on every invocation. It
/// must be bounded, must not reenter the runtime, and must not use cached grants.
/// No second runtime, inbox, index or delivery ledger is created.
pub struct LocalReceiver<'a> {
    service: &'a mut RuntimeService,
    sender: &'a str,
    current: &'a dyn Fn(&str) -> Result<()>,
}

impl RuntimeService {
    /// The caller is the trusted local authority; never expose this to a guest.
    pub fn local_receiver<'a>(
        &'a mut self,
        sender: &'a str,
        current: &'a dyn Fn(&str) -> Result<()>,
    ) -> LocalReceiver<'a> {
        LocalReceiver {
            service: self,
            sender,
            current,
        }
    }
}

impl LocalReceiver<'_> {
    /// Check the exact runtime target and current host authority.
    pub fn authorize(&self, coglet: &str) -> Result<()> {
        if self.service.receiver_snapshot().manifest["id"] != coglet {
            return Err("permission_denied".into());
        }
        (self.current)(coglet)
    }

    /// Append the original message through ordinary durable receiver custody.
    /// Success means applied, not merely admitted. An identical retry is safe.
    pub fn deliver(&mut self, message: &Value) -> Result<()> {
        let coglet = self.service.receiver_snapshot().manifest["id"]
            .as_str()
            .ok_or("invalid_argument")?
            .to_owned();
        self.authorize(&coglet)?;
        if message["sender"] != self.sender || message["event"]["source"] != self.sender {
            return Err("permission_denied".into());
        }
        let id = message["id"].as_str().ok_or("invalid_argument")?;
        let request = json!({"method":"hub.inbox", "target":coglet,
            "correlation_id":id, "timeout_ms":5000,
            "params":{"actor":self.sender,"message":message}});
        let mut receipt = self.service.receiver_admit(&request)?;
        if receipt["state"] == "queued" {
            let current = self.current;
            self.service.receiver_apply(id, &|| current(&coglet))?;
            receipt = self.service.receiver_admit(&request)?;
        }
        if receipt["state"] != "applied" {
            return Err(receipt["error"]["code"]
                .as_str()
                .unwrap_or("unavailable")
                .into());
        }
        self.authorize(&coglet)
    }

    /// Exact retained JSONL bytes, including the allocated index and newline.
    /// Reads the committed materialized snapshot, including staged boundaries.
    pub fn inbox_line(&self, id: &str) -> Result<Option<Vec<u8>>> {
        let runtime = self.service.receiver_snapshot();
        let coglet = runtime.manifest["id"].as_str().ok_or("invalid_argument")?;
        self.authorize(coglet)?;
        let Some(encoded) = runtime.files.files().get("/data/inbox.jsonl") else {
            return Ok(None);
        };
        let bytes = hex::decode(encoded).map_err(|_| "invalid inbox encoding")?;
        let mut found = None;
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            let message: Value = serde_json::from_slice(line).map_err(|_| "invalid inbox line")?;
            if message["id"] == id {
                if message["sender"] != self.sender || message["event"]["source"] != self.sender {
                    return Err("permission_denied".into());
                }
                found = Some(line.to_vec());
                break;
            }
        }
        self.authorize(coglet)?;
        Ok(found)
    }
}
