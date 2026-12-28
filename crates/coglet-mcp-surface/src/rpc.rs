//! JSON-RPC 2.0 shapes of MCP.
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
    /// HTTP 404 to a request in a session, or a local server that is gone. Drop
    /// the connection; a new one may be opened.
    Gone,
    /// The action was cancelled, revoked or killed.
    Stopped,
    Expired,
}

pub fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"id": id, "jsonrpc": "2.0", "method": method, "params": params})
}

/// The answer to a server's `ping`.
pub fn pong(id: Value) -> Value {
    json!({"id": id, "jsonrpc": "2.0", "result": {}})
}

pub enum Incoming {
    Response(Option<u64>, Result<Value, Error>),
    ListChanged,
    /// A `ping` to answer, with its id.
    Ping(Value),
    Other,
}

pub fn classify(mut message: Value) -> Incoming {
    match message.get("method").and_then(Value::as_str) {
        // Of a server's requests only `ping` is answered, which every receiver
        // must do: no client capability is offered.
        Some(method) => match (method, message.get("id")) {
            ("ping", Some(id @ (Value::String(_) | Value::Number(_)))) => {
                Incoming::Ping(id.clone())
            }
            ("notifications/tools/list_changed", None) => Incoming::ListChanged,
            _ => Incoming::Other,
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

/// One connection to a server, whatever its transport.
pub trait Wire: Send {
    /// Queue a request without blocking; this is where an effect starts.
    fn start(&mut self, method: &str, params: Value) -> Result<u64, Error>;
    fn wait(&mut self, id: u64, deadline: Instant, stop: &dyn Fn() -> bool)
    -> Result<Value, Error>;
    fn notify(
        &mut self,
        method: &str,
        deadline: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Result<(), Error>;
    /// True once per batch of `notifications/tools/list_changed`.
    fn take_list_changed(&mut self) -> bool;
    /// The connection is known to be over; an HTTP one never is in advance.
    fn closed(&self) -> bool {
        false
    }
}
