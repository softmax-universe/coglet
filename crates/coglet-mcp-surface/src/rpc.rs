//! JSON-RPC 2.0 shapes shared by both MCP transports.
use serde_json::{Value, json};
use std::time::Instant;

/// Largest single message accepted from a server.
pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub enum Error {
    /// The server answered with a JSON-RPC error; the connection is usable.
    Server(String),
    /// Protocol or transport failure; drop the connection.
    Broken(String),
    /// The action was cancelled, revoked or killed.
    Stopped,
    Expired,
}

pub trait Wire: Send {
    /// Queue a request without blocking; this is where an effect starts.
    fn start(&mut self, method: &str, params: Value) -> Result<u64, Error>;
    fn wait(&mut self, id: u64, deadline: Instant, stop: &dyn Fn() -> bool)
    -> Result<Value, Error>;
    fn notify(&mut self, method: &str, deadline: Instant) -> Result<(), Error>;
    /// Consume unsolicited messages; false once the server is gone.
    fn drain(&mut self) -> bool;
    /// True once per batch of `notifications/tools/list_changed`.
    fn take_list_changed(&mut self) -> bool;
}

pub fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"id": id, "jsonrpc": "2.0", "method": method, "params": params})
}

pub enum Incoming {
    Response(Option<u64>, Result<Value, Error>),
    /// A server request and the reply it gets: only `ping` is supported.
    Request(Value),
    ListChanged,
    Other,
}

pub fn classify(mut message: Value) -> Incoming {
    match message.get("method").and_then(Value::as_str) {
        Some(method) => match message.get("id") {
            Some(id) if method == "ping" => {
                Incoming::Request(json!({"id": id, "jsonrpc": "2.0", "result": {}}))
            }
            Some(id) => Incoming::Request(json!({"id": id, "jsonrpc": "2.0",
                "error": {"code": -32601, "message": "not supported"}})),
            None if method == "notifications/tools/list_changed" => Incoming::ListChanged,
            None => Incoming::Other,
        },
        None => {
            let id = message.get("id").and_then(Value::as_u64);
            let result = match message.get("error") {
                Some(error) => Err(Error::Server(
                    error["message"].as_str().unwrap_or("MCP error").to_owned(),
                )),
                None => message
                    .get_mut("result")
                    .map(Value::take)
                    .ok_or_else(|| Error::Broken("response without result".into())),
            };
            Incoming::Response(id, result)
        }
    }
}
