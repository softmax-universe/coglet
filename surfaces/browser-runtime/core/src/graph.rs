//! Commands for a `coglet_graph::Graph` in the browser: a fixed set of coglets that
//! work together in one Worker, without Cogora. `web/js/graph.js` sends them.
use crate::engine::{Browser, COMPUTE_MODE};
use crate::{Result, text, unhex};
use coglet_graph::{Failure, Graph, Host, Member, Reply, Turn};
use coglet_runtime::PortableEngine;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

/// Calls that JavaScript has yet to answer, by number.
#[derive(Default)]
struct Calls {
    last: u64,
    waiting: BTreeMap<u64, Reply>,
    /// Those that JavaScript has not been told about.
    new: Vec<Value>,
}

impl Host for Calls {
    fn call(&mut self, from: &str, capability: &str, request: Value, reply: Reply) {
        self.last += 1;
        self.new.push(
            json!({"call": self.last, "from": from, "capability": capability, "request": request}),
        );
        self.waiting.insert(self.last, reply);
    }
}

struct Open {
    graph: Graph<PortableEngine<Browser>>,
    calls: Calls,
}

thread_local! {
    // One for each Worker. A second task gets a Worker of its own.
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

fn names(value: &Value) -> Result<Vec<String>> {
    serde_json::from_value(value.clone()).map_err(|e| e.to_string())
}

/// `{"dir", "wasm", "members": [{"path", "files", "may", "knows"}]}`. They share the
/// Wasm, which is hex.
fn open(request: &Value) -> Result<Value> {
    let wasm = unhex(text(request, "wasm")?)?;
    crate::packaged::check(&wasm)?;
    let members = request["members"].as_array().ok_or("missing members")?;
    let members = members.iter().map(|member| {
        let files = member["files"].as_object().ok_or("missing files")?;
        Ok(Member {
            path: text(member, "path")?.into(),
            wasm: wasm.clone(),
            files: files.clone().into_iter().collect(),
            may: names(&member["may"])?,
            knows: names(&member["knows"])?,
            ready: false,
        })
    });
    let members = members.collect::<Result<_>>()?;
    let dir = Path::new(text(request, "dir")?);
    let browser = Browser::default();
    let graph = Graph::open_with(dir, COMPUTE_MODE, members, |code, budgets| {
        PortableEngine::new(browser.clone(), code, budgets)
    })?;
    let calls = Calls::default();
    OPEN.with_borrow_mut(|open| *open = Some(Open { graph, calls }));
    Ok(json!({}))
}

pub fn dispatch(op: &str, request: &Value) -> Result<Value> {
    if op == "graph.open" {
        return open(request);
    }
    OPEN.with_borrow_mut(|open| {
        let Open { graph, calls } = open.as_mut().ok_or("not_found: no graph is open")?;
        match op {
            "graph.send" => {
                let (to, kind) = (text(request, "to")?, text(request, "kind")?);
                graph.send(to, kind, request["body"].clone())?;
                Ok(json!({}))
            }
            // Gives one message from a member, if there is one, all new calls, and
            // after how many milliseconds to poll again even without an answer.
            "graph.poll" => {
                let turn = graph.poll(calls)?;
                let mut out = json!({"calls": std::mem::take(&mut calls.new)});
                match turn {
                    Turn::Message(m) => {
                        out["message"] = json!({"from": m.from, "kind": m.kind, "body": m.body});
                    }
                    Turn::Waiting(left) => {
                        out["wait_ms"] = json!(left.map(|left| left.as_millis() as u64 + 1));
                    }
                }
                Ok(out)
            }
            "graph.answer" => {
                let call = request["call"].as_u64().ok_or("missing call")?;
                let reply = calls
                    .waiting
                    .remove(&call)
                    .ok_or("not_found: no such call")?;
                let failure = &request["failure"];
                reply.send(if failure.is_null() {
                    Ok(request["result"].clone())
                } else {
                    let mut why = Failure::new(text(failure, "code")?, text(failure, "message")?);
                    why.retryable = failure["retryable"] == true;
                    Err(why)
                });
                Ok(json!({}))
            }
            _ => Err("invalid_argument: unknown op".into()),
        }
    })
}
