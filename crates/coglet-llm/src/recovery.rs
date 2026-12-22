//! Administrative recovery snapshots and exact, currently authorized admission.
//! These APIs do not authenticate committed provenance or implement a host driver.
use super::*;
use crate::delivery::Delivery;

/// Durable progress, not a promise that an external receiver has applied a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestState {
    Queued,
    /// Reconciliation only: never enqueue or dispatch this request again.
    Uncertain,
    Terminal {
        reply: Vec<u8>,
        cost: i64,
    },
    DeliveryIntent {
        reply: Vec<u8>,
        cost: i64,
        delivery: Delivery,
    },
    /// Exact line supplied after durable runtime allocation; never a predicted index.
    ConfirmedInbox {
        reply: Vec<u8>,
        cost: i64,
        delivery: Delivery,
        line: Vec<u8>,
    },
}

#[derive(Clone, Debug)]
pub struct RequestRecord {
    /// Full canonical request, target identity and admitted provider/ceiling.
    pub call: Call,
    pub state: RequestState,
}

#[derive(Clone, Debug)]
pub enum AdmissionOutcome {
    Inserted(RequestRecord),
    Existing(RequestRecord),
}

/// Typed duplicate refusals; callers must not interpret storage/policy error text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmissionError {
    PermissionDenied,
    TargetMismatch,
    RequestMismatch,
    RouteMismatch,
    /// Validation, operator policy, clock or storage failure. Never a duplicate success.
    Rejected(String),
}
impl From<String> for AdmissionError {
    fn from(error: String) -> Self {
        Self::Rejected(error)
    }
}
impl std::fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(error) => write!(f, "admission rejected: {error}"),
            other => write!(f, "{other:?}"),
        }
    }
}
impl std::error::Error for AdmissionError {}

type Stored = (
    Vec<u8>,
    String,
    i64,
    String,
    Option<Vec<u8>>,
    Option<i64>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
);
pub(super) fn lookup(conn: &Connection, coglet: &str, id: &str) -> Result<Option<RequestRecord>> {
    let row: Option<Stored> = conn
        .query_row(
            "SELECT r.request,r.provider,r.ceiling,r.state,r.reply,r.cost,r.inbox,d.message
         FROM requests r LEFT JOIN delivery_intents d USING(coglet,id)
         WHERE r.coglet=? AND r.id=?",
            params![coglet, id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()
        .map_err(db)?;
    row.map(
        |(raw, provider, ceiling, state, reply, cost, inbox, intent)| {
            let request = decode_json("llm-request", &raw)?;
            if request["id"] != id
                || !request["capability"]
                    .as_str()
                    .is_some_and(crate::is_llm_capability)
            {
                return Err("stored request binding mismatch".into());
            }
            if provider.is_empty() || ceiling <= 0 {
                return Err("invalid stored route/ceiling".into());
            }
            let state = match (state.as_str(), reply, cost, inbox, intent) {
                ("queued", None, None, None, None) => RequestState::Queued,
                ("uncertain", None, None, None, None) => RequestState::Uncertain,
                ("terminal", Some(reply), Some(cost), inbox, intent) => {
                    let decoded_reply = decode_json("llm-reply", &reply)?;
                    if decoded_reply["request_id"] != id || cost < 0 || cost > ceiling {
                        return Err("stored terminal binding/cost mismatch".into());
                    }
                    match (intent, inbox) {
                        (None, None) => RequestState::Terminal { reply, cost },
                        (Some(message), line) => {
                            let delivery = Delivery {
                                message: serde_json::from_slice(&message)
                                    .map_err(|e| e.to_string())?,
                            };
                            validate_intent(&delivery.message, &request, &decoded_reply)?;
                            match line {
                                None => RequestState::DeliveryIntent {
                                    reply,
                                    cost,
                                    delivery,
                                },
                                Some(line) => {
                                    validate_line(&line, &delivery.message)?;
                                    RequestState::ConfirmedInbox {
                                        reply,
                                        cost,
                                        delivery,
                                        line,
                                    }
                                }
                            }
                        }
                        (None, Some(_)) => return Err("legacy inbox lacks delivery intent".into()),
                    }
                }
                _ => return Err("inconsistent request recovery state".into()),
            };
            Ok(RequestRecord {
                call: Call {
                    coglet: coglet.into(),
                    request,
                    provider,
                    ceiling,
                },
                state,
            })
        },
    )
    .transpose()
}

// Pure validation: the temporary index never leaves this clone and is neither
// persisted nor returned as a prediction of the receiving runtime's allocation.
fn validate_intent(message: &Value, request: &Value, reply: &Value) -> Result<()> {
    let object = message.as_object().ok_or("invalid delivery intent")?;
    if object.contains_key("index") {
        return Err("delivery intent contains index".into());
    }
    let mut indexed = message.clone();
    indexed["index"] = json!(0);
    encode_json("inbox-message", &indexed)?;
    if message["event"]["kind"] != "llm.reply"
        || message["event"]["payload"] != *reply
        || message["event"]["correlation_id"] != request["correlation_id"]
        || message["sender"] != message["event"]["source"]
    {
        return Err("stored delivery binding mismatch".into());
    }
    Ok(())
}

fn validate_line(line: &[u8], intent: &Value) -> Result<()> {
    let mut message: Value = serde_json::from_slice(line).map_err(|e| e.to_string())?;
    encode_json("inbox-message", &message)?;
    let mut canonical = serde_json::to_vec(&message).map_err(|e| e.to_string())?;
    canonical.push(b'\n');
    if canonical != line {
        return Err("noncanonical stored inbox JSONL".into());
    }
    message
        .as_object_mut()
        .ok_or("invalid inbox")?
        .remove("index");
    if message != *intent {
        return Err("stored inbox differs from delivery intent".into());
    }
    Ok(())
}

impl Gateway {
    /// One SQLite snapshot, no provider/cache/ledger writes. Missing is distinct
    /// from queued/uncertain/terminal/delivery/confirmed. This is administrative
    /// custody lookup, NOT current authority or permission to resend.
    pub fn request_state(&self, coglet: &str, id: &str) -> Result<Option<RequestRecord>> {
        encode_typed("coglet-id", &coglet)?;
        encode_typed("correlation-id", &id)?;
        lookup(&self.conn, coglet, id)
    }

    /// Exact-request admission using a trusted host Unix-millisecond clock.
    /// `expected` binds the host's target, whole request and immutable route identity
    /// (provider plus ceiling). Both first admission AND retries require current
    /// Admission authority and a matching currently configured route. Hosts must
    /// version provider identities when provider configuration changes.
    /// Existing rows return a snapshot without reserving, recounting, rebinding
    /// cache policy, or changing queue order/state. In particular uncertain is
    /// reconciliation-only. IDs are scoped per coglet, as in enqueue.
    /// Dispatch still requires dispatch_next_checked and host revocation fencing.
    pub fn enqueue_exact_at(
        &mut self,
        auth: Admission<'_>,
        expected: &Call,
        now_ms: u64,
    ) -> std::result::Result<AdmissionOutcome, AdmissionError> {
        let cap = expected.request["capability"].as_str().unwrap_or("");
        if !auth.allows(cap) {
            return Err(AdmissionError::PermissionDenied);
        }
        if auth.coglet != expected.coglet {
            return Err(AdmissionError::TargetMismatch);
        }
        encode_typed("coglet-id", &auth.coglet)?;
        let raw = encode_json("llm-request", &expected.request)?;
        if !crate::is_llm_capability(cap) {
            return Err(AdmissionError::PermissionDenied);
        }
        let route = self
            .routes
            .get(
                expected.request["model"]
                    .as_str()
                    .ok_or_else(|| AdmissionError::Rejected("model".into()))?,
            )
            .ok_or(AdmissionError::RouteMismatch)?;
        if route.provider != expected.provider || route.ceiling != expected.ceiling {
            return Err(AdmissionError::RouteMismatch);
        }
        let id = expected.request["id"]
            .as_str()
            .ok_or_else(|| AdmissionError::Rejected("id".into()))?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        if let Some(old) = lookup(&tx, auth.coglet, id)? {
            if encode_json("llm-request", &old.call.request)? != raw {
                return Err(AdmissionError::RequestMismatch);
            }
            if old.call.provider != expected.provider || old.call.ceiling != expected.ceiling {
                return Err(AdmissionError::RouteMismatch);
            }
            return Ok(AdmissionOutcome::Existing(old));
        }
        let now =
            i64::try_from(now_ms).map_err(|_| AdmissionError::Rejected("clock overflow".into()))?;
        admit_new(&tx, auth.coglet, id, &expected.request, &raw, route, now)?;
        let record = lookup(&tx, auth.coglet, id)?
            .ok_or_else(|| AdmissionError::Rejected("missing inserted request".into()))?;
        tx.commit().map_err(db)?;
        Ok(AdmissionOutcome::Inserted(record))
    }
}
