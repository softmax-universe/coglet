//! Outbox-worker LLM gateway. Never call from inside guest `handle`.
//!
//! The authenticated adapter supplies identity/grants and only committed requests.
//! SQLite FULL transactions journal request, reservation, terminal reply and spend.
//! A claimed request is never automatically resent, including after process death.
pub use coglet_common::sqlite;
use coglet_types::{Value as Cbor, encode_typed};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

pub mod adapter_switch;
#[cfg(unix)]
pub mod broker_secrets;
pub mod chat;
pub mod computer;
pub mod decide;
pub mod delivery;
pub mod driver;
pub mod early_exit;
pub mod http;
pub mod inference_lease;
pub mod pcm_synthesizer;
mod policies;
pub mod pool_http;
pub mod realtime_token;
pub mod recovery;
#[cfg(feature = "runtime-authority")]
pub mod runtime_authority;
pub mod sfmd_view;
pub mod stdio;
pub mod think_dispatch;
pub mod think_queue;
pub use coglet_types::task_scope;
pub mod transaction;
pub mod transcript_cleaner;
pub mod wav_transcriber;

pub type Result<T> = std::result::Result<T, String>;
fn db(e: rusqlite::Error) -> String {
    e.to_string()
}

// Convert explicitly: serde_json's workspace-unified arbitrary_precision feature
// serializes Number as a private map through generic serde-to-CBOR bridges.
fn profile(value: &Value, depth: usize) -> Result<Cbor> {
    if depth > coglet_types::MAX_DEPTH {
        return Err("nesting too deep".into());
    }
    Ok(match value {
        Value::Null => Cbor::Null,
        Value::Bool(b) => Cbor::Bool(*b),
        Value::String(s) => Cbor::Text(s.clone()),
        Value::Number(n) => {
            if let Some(n) = n.as_u64() {
                Cbor::Integer(n.into())
            } else if let Some(n) = n.as_i64() {
                Cbor::Integer(n.into())
            } else {
                return Err("non-profile integer/float".into());
            }
        }
        Value::Array(a) => Cbor::Array(
            a.iter()
                .map(|v| profile(v, depth + 1))
                .collect::<Result<_>>()?,
        ),
        Value::Object(m) => Cbor::Map(
            m.iter()
                .map(|(k, v)| Ok((Cbor::Text(k.clone()), profile(v, depth + 1)?)))
                .collect::<Result<_>>()?,
        ),
    })
}
fn encode_json(rule: &str, value: &Value) -> Result<Vec<u8>> {
    coglet_types::encode(rule, &profile(value, 0)?)
}
fn json_profile(value: Cbor) -> Result<Value> {
    Ok(match value {
        Cbor::Null => Value::Null,
        Cbor::Bool(b) => Value::Bool(b),
        Cbor::Text(s) => Value::String(s),
        Cbor::Integer(n) => {
            let n = i128::from(n);
            if n >= 0 {
                json!(u64::try_from(n).map_err(|e| e.to_string())?)
            } else {
                json!(i64::try_from(n).map_err(|e| e.to_string())?)
            }
        }
        Cbor::Array(a) => Value::Array(a.into_iter().map(json_profile).collect::<Result<_>>()?),
        Cbor::Map(m) => Value::Object(
            m.into_iter()
                .map(|(k, v)| {
                    let Cbor::Text(k) = k else {
                        return Err("non-text map key".into());
                    };
                    Ok((k, json_profile(v)?))
                })
                .collect::<Result<_>>()?,
        ),
        _ => return Err("non-profile CBOR".into()),
    })
}
fn decode_json(rule: &str, raw: &[u8]) -> Result<Value> {
    json_profile(coglet_types::decode(rule, raw)?)
}

/// Trusted route configuration, NOT fields taken from provider input.
#[derive(Clone, Debug)]
pub struct Route {
    pub provider: String,
    /// Integer micro-units of a single deployment-defined currency.
    /// The adapter must enforce this upper bound at the provider boundary.
    pub ceiling: i64,
}

/// Return true iff `capability` is a built-in ABI `llm` capability (ADR-0055).
pub fn is_llm_capability(capability: &str) -> bool {
    matches!(capability, "llm.complete" | "llm.chat")
}

/// Adapter-authenticated context. Construction is the embedding host's trust boundary.
pub struct Admission<'a> {
    pub coglet: &'a str,
    pub llm_complete_granted: bool,
    pub llm_chat_granted: bool,
}
impl<'a> Admission<'a> {
    pub fn allows(&self, capability: &str) -> bool {
        match capability {
            "llm.complete" => self.llm_complete_granted,
            "llm.chat" => self.llm_chat_granted,
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Call {
    pub coglet: String,
    pub request: Value,
    pub provider: String,
    pub ceiling: i64,
}

/// A definitive provider receipt. Timeout/cancellation with known billing is a
/// failed ABI reply; an ambiguous network error must instead return Err.
pub struct Completion {
    pub reply: Value,
    pub cost: i64,
}

pub trait Provider {
    /// Err means uncertain delivery: leave the full reservation held for reconciliation.
    fn complete(&mut self, call: &Call) -> Result<Completion>;
    /// Blocking adapters must override this to run `check` after secret lookup
    /// and immediately before I/O. A definitive receipt must still be retained.
    fn complete_scoped(
        &mut self,
        call: &Call,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Completion> {
        check()?;
        self.complete(call)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Ledger {
    pub budget: i64,
    pub spent: i64,
    pub reserved: i64,
}

pub struct Gateway {
    conn: Connection,
    routes: BTreeMap<String, Route>,
    // Explicit trusted host attachments; never populated from a request or WAL.
    task_scopes: BTreeMap<String, (task_scope::TaskScope, u64)>,
    think_dispatch: Option<think_dispatch::Dispatch>,
}

impl Gateway {
    pub fn open(path: impl AsRef<Path>, routes: BTreeMap<String, Route>) -> Result<Self> {
        if routes
            .values()
            .any(|r| r.provider.is_empty() || r.ceiling <= 0)
        {
            return Err("invalid route/ceiling".into());
        }
        let conn = Connection::open(path).map_err(db)?;
        crate::sqlite::busy_timeout(&conn, std::time::Duration::from_secs(5)).map_err(db)?;
        crate::sqlite::wal_full(&conn).map_err(db)?;
        transaction::initialize_schema(&conn)?;
        Ok(Self {
            conn,
            routes,
            task_scopes: BTreeMap::new(),
            think_dispatch: None,
        })
    }

    /// Attach a host-created scope to this live gateway instance. The per-call
    /// reservation must upper-bound input and output tokens and is charged once
    /// at the provider boundary. Attachments are process-local and must be
    /// re-established by the trusted owner after reopening the gateway.
    pub fn attach_task_scope(
        &mut self,
        coglet: impl Into<String>,
        scope: task_scope::TaskScope,
        max_call_tokens: u64,
    ) -> Result<()> {
        let coglet = coglet.into();
        encode_typed("coglet-id", &coglet)?;
        if !(scope.envelope().scopes.contains("llm.complete")
            || scope.envelope().scopes.contains("llm.chat"))
            || max_call_tokens == 0
        {
            return Err("invalid task scope attachment".into());
        }
        scope
            .check_active()
            .map_err(|e| format!("task scope: {e:?}"))?;
        if self.task_scopes.contains_key(&coglet) {
            return Err("task scope already attached".into());
        }
        self.task_scopes.insert(coglet, (scope, max_call_tokens));
        Ok(())
    }

    /// Budget changes are operator policy, never derived from an LLM request.
    pub fn set_budget(&mut self, coglet: &str, budget: i64) -> Result<()> {
        encode_typed("coglet-id", &coglet)?;
        if budget < 0 {
            return Err("negative budget".into());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        let used: Option<(i64, i64)> = tx
            .query_row(
                "SELECT spent,reserved FROM accounts WHERE coglet=?",
                [coglet],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db)?;
        if let Some((s, r)) = used
            && s.checked_add(r).ok_or("ledger overflow")? > budget
        {
            return Err("budget below committed exposure".into());
        }
        tx.execute("INSERT INTO accounts(coglet,budget) VALUES(?,?) ON CONFLICT(coglet) DO UPDATE SET budget=excluded.budget", params![coglet,budget]).map_err(db)?;
        tx.commit().map_err(db)
    }

    /// Persist one committed outbox request; duplicates conflict even if identical.
    /// Refusals never call a provider. Adapter maps them to recorded failure replies
    /// in its runtime delivery journal; ABI staging is not gateway admission.
    pub fn enqueue(&mut self, auth: Admission<'_>, request: &Value) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "clock unavailable")?
            .as_millis();
        self.enqueue_at(
            auth,
            request,
            u64::try_from(now).map_err(|_| "clock overflow")?,
        )
    }

    /// As enqueue, using a trusted host clock, never a guest-supplied timestamp.
    pub fn enqueue_at(&mut self, auth: Admission<'_>, request: &Value, now_ms: u64) -> Result<()> {
        let now = i64::try_from(now_ms).map_err(|_| "clock overflow")?;
        let raw = encode_json("llm-request", request)?;
        encode_typed("coglet-id", &auth.coglet)?;
        let cap = request["capability"].as_str().unwrap_or("");
        if !auth.allows(cap) {
            return Err("permission_denied".into());
        }
        let route = self
            .routes
            .get(request["model"].as_str().ok_or("model")?)
            .ok_or("unsupported route")?;
        let id = request["id"].as_str().ok_or("id")?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        let duplicate: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM requests WHERE coglet=? AND id=?)",
                params![auth.coglet, id],
                |r| r.get(0),
            )
            .map_err(db)?;
        if duplicate {
            return Err("conflict".into());
        }
        admit_new(&tx, auth.coglet, id, request, &raw, route, now)?;
        tx.commit().map_err(db)
    }

    pub fn ledger(&self, coglet: &str) -> Result<Ledger> {
        self.conn
            .query_row(
                "SELECT budget,spent,reserved FROM accounts WHERE coglet=?",
                [coglet],
                |r| {
                    Ok(Ledger {
                        budget: r.get(0)?,
                        spent: r.get(1)?,
                        reserved: r.get(2)?,
                    })
                },
            )
            .map_err(db)
    }

    /// Worker claims in committed insertion order. The claim is durable BEFORE
    /// network I/O. The closure selects the configured provider, not guest input.
    /// The adapter must recheck current grants before calling this method.
    pub fn dispatch_next(
        &mut self,
        select: impl FnMut(&Call) -> Result<Completion>,
    ) -> Result<bool> {
        self.dispatch_next_checked(|_| Ok(()), select)
    }

    /// Recheck current host authorization for both cache hits and real dispatch.
    /// The caller must serialize revocation with its dispatch boundary. Failure
    /// leaves a conservative uncertain claim; it never calls the provider.
    pub fn dispatch_next_checked(
        &mut self,
        authorize: impl FnMut(&Call) -> Result<()>,
        select: impl FnMut(&Call) -> Result<Completion>,
    ) -> Result<bool> {
        self.dispatch_queued(None, authorize, select)
    }

    /// Claim and dispatch only the named request, and only from `queued`. Other
    /// queued rows (any coglet) are never touched. `Ok(false)`: not queued.
    pub(crate) fn dispatch_exact_checked(
        &mut self,
        coglet: &str,
        id: &str,
        authorize: impl FnMut(&Call) -> Result<()>,
        select: impl FnMut(&Call) -> Result<Completion>,
    ) -> Result<bool> {
        self.dispatch_queued(Some((coglet, id)), authorize, select)
    }

    fn refresh_task_service(&self) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT coglet FROM requests WHERE state='queued'")
            .map_err(db)?;
        let owners = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(db)?;
        let mut runnable = Vec::new();
        for owner in owners {
            if let Some((scope, _)) = self.task_scopes.get(&owner.map_err(db)?) {
                runnable.push(scope.clone());
            }
        }
        let all: Vec<_> = self.task_scopes.values().map(|(s, _)| s.clone()).collect();
        task_scope::TaskScope::refresh_service(&all, &runnable)
            .map_err(|e| format!("task scope: {e:?}"))
    }

    fn dispatch_queued(
        &mut self,
        only: Option<(&str, &str)>,
        mut authorize: impl FnMut(&Call) -> Result<()>,
        mut select: impl FnMut(&Call) -> Result<Completion>,
    ) -> Result<bool> {
        self.refresh_task_service()?;
        // Choose by shared root service; preserve ordinal order for ties and
        // legacy unscoped callers. The transaction still claims exactly one row.
        let chosen = if only.is_none() && !self.task_scopes.is_empty() {
            let mut stmt = self
                .conn
                .prepare("SELECT coglet,id FROM requests WHERE state='queued' ORDER BY ordinal")
                .map_err(db)?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(db)?;
            let mut best: Option<(String, String, u64, u32)> = None;
            for row in rows {
                let (owner, id) = row.map_err(db)?;
                let (calls, weight) = match self.task_scopes.get(&owner) {
                    Some((scope, _)) => scope
                        .virtual_service()
                        .map_err(|e| format!("task scope: {e:?}"))?,
                    None => (0, 1),
                };
                if best.as_ref().is_none_or(|(_, _, c, w)| {
                    u128::from(calls) * u128::from(*w) < u128::from(*c) * u128::from(weight)
                }) {
                    best = Some((owner, id, calls, weight));
                }
            }
            best.map(|(owner, id, _, _)| (owner, id))
        } else {
            None
        };
        let only = only.or_else(|| {
            chosen
                .as_ref()
                .map(|(owner, id)| (owner.as_str(), id.as_str()))
        });
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        let row: Option<(String, Vec<u8>, String, i64)> = match only {
            None => tx.query_row("SELECT coglet,request,provider,ceiling FROM requests WHERE state='queued' ORDER BY ordinal LIMIT 1", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().map_err(db)?,
            Some((coglet, id)) => tx.query_row("SELECT coglet,request,provider,ceiling FROM requests WHERE state='queued' AND coglet=? AND id=?", params![coglet, id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().map_err(db)?,
        };
        let Some((coglet, raw, provider, ceiling)) = row else {
            return Ok(false);
        };
        let request: Value = decode_json("llm-request", &raw)?;
        let id = request["id"].as_str().ok_or("id")?.to_owned();
        tx.execute(
            "UPDATE requests SET state='uncertain' WHERE coglet=? AND id=?",
            params![coglet, id],
        )
        .map_err(db)?;
        tx.commit().map_err(db)?;
        let call = Call {
            coglet: coglet.clone(),
            request,
            provider,
            ceiling,
        };
        authorize(&call)?;
        let completion = if let Some(completion) = policies::cached(&self.conn, &coglet, &id)? {
            completion
        } else {
            if let Some((scope, tokens)) = self.task_scopes.get(&coglet) {
                let cap = call.request["capability"]
                    .as_str()
                    .unwrap_or("llm.complete");
                scope
                    .admit_outbound(cap, *tokens)
                    .map_err(|e| format!("task scope: {e:?}"))?;
            }
            select(&call)?
        };
        self.reconcile(&coglet, &id, completion)?;
        Ok(true)
    }

    /// Administrative/provider receipt reconciliation. No retry or invented result.
    /// Terminal reply and debit are one immutable transaction. Repeated/conflicting
    /// receipts fail closed, so they cannot double-charge or replace journal bytes.
    pub fn reconcile(&mut self, coglet: &str, id: &str, completion: Completion) -> Result<()> {
        let raw = encode_json("llm-reply", &completion.reply)?;
        if completion.reply["request_id"] != id {
            return Err("request_id mismatch".into());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        let (ceiling, state): (i64, String) = tx
            .query_row(
                "SELECT ceiling,state FROM requests WHERE coglet=? AND id=?",
                params![coglet, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db)?;
        if state != "uncertain" {
            return Err("not awaiting receipt".into());
        }
        if completion.cost < 0 || completion.cost > ceiling {
            return Err("cost outside reservation; reconciliation required".into());
        }
        policies::save_cache(&tx, coglet, id, &completion, &raw)?;
        tx.execute(
            "UPDATE accounts SET reserved=reserved-?,spent=spent+? WHERE coglet=?",
            params![ceiling, completion.cost, coglet],
        )
        .map_err(db)?;
        tx.execute(
            "UPDATE requests SET state='terminal',reply=?,cost=? WHERE coglet=? AND id=?",
            params![raw, completion.cost, coglet, id],
        )
        .map_err(db)?;
        tx.commit().map_err(db)
    }

    /// Offline journal lookup has no provider argument and cannot dispatch.
    pub fn replay(&self, coglet: &str, id: &str) -> Result<Vec<u8>> {
        let raw: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT reply FROM requests WHERE coglet=? AND id=?",
                params![coglet, id],
                |r| r.get(0),
            )
            .map_err(db)?;
        raw.ok_or_else(|| "missing recording".into())
    }

    /// Record exact canonical inbox bytes allocated by the runtime/hub adapter.
    /// Call only after the receiving runtime durably assigns its actual index.
    /// When delivery intent exists the complete unindexed message must match it;
    /// the confirmed exact line is retained separately from pre-I/O retry intent.
    pub fn record_inbox(&mut self, coglet: &str, id: &str, line: &[u8]) -> Result<()> {
        let msg: Value = serde_json::from_slice(line).map_err(|e| e.to_string())?;
        encode_json("inbox-message", &msg)?;
        let mut canonical = serde_json::to_vec(&msg).map_err(|e| e.to_string())?;
        canonical.push(b'\n');
        if canonical != line {
            return Err("noncanonical inbox JSONL".into());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        let (request, reply, inbox): (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>) = tx
            .query_row(
                "SELECT request,reply,inbox FROM requests WHERE coglet=? AND id=?",
                params![coglet, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(db)?;
        let req: Value = decode_json("llm-request", &request)?;
        let reply: Value = decode_json("llm-reply", &reply.ok_or("missing recording")?)?;
        if msg["event"]["kind"] != "llm.reply"
            || msg["event"]["payload"] != reply
            || msg["event"]["correlation_id"] != req["correlation_id"]
            || msg["sender"] != msg["event"]["source"]
        {
            return Err("inbox binding mismatch".into());
        }
        let intent: Option<Vec<u8>> = tx
            .query_row(
                "SELECT message FROM delivery_intents WHERE coglet=? AND id=?",
                params![coglet, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?;
        if let Some(intent) = intent {
            let expected: Value = serde_json::from_slice(&intent).map_err(|e| e.to_string())?;
            let mut actual = msg.clone();
            actual
                .as_object_mut()
                .ok_or("invalid inbox")?
                .remove("index");
            if actual != expected {
                return Err("delivery intent mismatch".into());
            }
        }
        if let Some(old) = inbox {
            return if old == line {
                Ok(())
            } else {
                Err("inbox conflict".into())
            };
        }
        tx.execute(
            "UPDATE requests SET inbox=? WHERE coglet=? AND id=?",
            params![line, coglet, id],
        )
        .map_err(db)?;
        tx.commit().map_err(db)
    }

    pub fn replay_inbox(&self, coglet: &str, id: &str) -> Result<Vec<u8>> {
        let line: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT inbox FROM requests WHERE coglet=? AND id=?",
                params![coglet, id],
                |r| r.get(0),
            )
            .map_err(db)?;
        line.ok_or_else(|| "missing inbox recording".into())
    }
}

fn admit_new(
    tx: &Connection,
    coglet: &str,
    id: &str,
    request: &Value,
    raw: &[u8],
    route: &Route,
    now: i64,
) -> Result<()> {
    let (budget, spent, reserved): (i64, i64, i64) = tx
        .query_row(
            "SELECT budget,spent,reserved FROM accounts WHERE coglet=?",
            [coglet],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(db)?;
    let exposure = spent
        .checked_add(reserved)
        .and_then(|x| x.checked_add(route.ceiling))
        .ok_or("ledger overflow")?;
    if exposure > budget {
        return Err("resource_exhausted".into());
    }
    policies::admit(tx, coglet, id, &route.provider, request, now)?;
    transaction::one(tx.execute(
        "UPDATE accounts SET reserved=reserved+? WHERE coglet=?",
        params![route.ceiling, coglet],
    ))?;
    transaction::one(tx.execute(
        "INSERT INTO requests(coglet,id,request,provider,ceiling,state) VALUES(?,?,?,?,?,'queued')",
        params![coglet, id, raw, route.provider, route.ceiling],
    ))?;
    Ok(())
}

/// Helper for definitive provider failures (including timeout/cancellation).
pub fn failure(id: &str, code: &str, message: &str, cost: i64) -> Completion {
    Completion {
        reply: json!({"request_id":id,"status":"failed","error":{"code":code,"message":message,"retryable":false}}),
        cost,
    }
}
