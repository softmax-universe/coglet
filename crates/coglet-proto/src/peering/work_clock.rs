//! Request-bound original-emission observations on opt-in peering 0.3.
//! This token authenticates a peer's observation, NOT local execution authority.
use super::*;

/// Never serializable or constructible from caller-supplied clock JSON. The
/// original native owner resolved this exact binding while the same encrypted
/// connection was mutually enrolled at 0.3. Executor bracketing and every later
/// effect/publication still need their own current native and Store custody.
#[derive(Clone)]
pub struct PeerWorkClockObservation {
    binding: PeeringBinding,
    request: String,
    binding_sha256: String,
    sample: PeerClockSample,
}
impl PeerWorkClockObservation {
    pub fn binding(&self) -> &PeeringBinding {
        &self.binding
    }
    pub fn request(&self) -> &str {
        &self.request
    }
    pub fn binding_sha256(&self) -> &str {
        &self.binding_sha256
    }
    pub fn sample(&self) -> &PeerClockSample {
        &self.sample
    }
    pub fn is_current_for(&self, session: &PeeringSession) -> bool {
        session.work_clock_negotiated() && self.binding.is_current_for(session)
    }
}

pub(super) fn validate(reply: bool, value: &Value) -> Result<(), String> {
    let mut clock = value.as_object().ok_or("expected map/object")?.clone();
    if clock.get("method").and_then(Value::as_str)
        != Some(if reply {
            "peer.work_clock_sample"
        } else {
            "peer.work_clock"
        })
    {
        return Err("invalid Work clock method".into());
    }
    let request = clock.remove("request").ok_or("missing request")?;
    validate_common("correlation-id", &request)?;
    let pin = clock
        .remove("binding_sha256")
        .ok_or("missing binding_sha256")?;
    let pin = pin.as_str().ok_or("invalid binding pin")?;
    if pin.len() != 64
        || !pin
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid binding pin".into());
    }
    clock.insert(
        "method".into(),
        json!(if reply {
            "peer.clock_sample"
        } else {
            "peer.clock"
        }),
    );
    clock::validate_clock(reply, &Value::Object(clock))
}
fn validate_reply(request: &Value, reply: &Value) -> Result<(), TransportError> {
    validate(true, reply).map_err(err)?;
    for field in ["correlation_id", "coglet", "request", "binding_sha256"] {
        if request[field] != reply[field] {
            return Err(err("original Work clock reply binding mismatch"));
        }
    }
    if reply["sender"] != request["receiver"] || reply["receiver"] != request["sender"] {
        return Err(err("original Work clock reply peer mismatch"));
    }
    Ok(())
}
impl PeeringSession {
    pub fn work_clock_negotiated(&self) -> bool {
        self.is_mutually_enrolled()
            && self.inbound_enrolled.load(Ordering::Acquire) == 3
            && self.outbound_enrolled.load(Ordering::Acquire) == 3
    }
    /// Bracket this ENTIRE future with samples of the actual executor runtime.
    /// A successful exchange is evidence only; no WorkRouter state is changed.
    pub async fn sample_work_clock(
        &self,
        correlation_id: &str,
        coglet: &str,
        request: &str,
        binding_sha256: &str,
    ) -> Result<PeerWorkClockObservation, TransportError> {
        if !self.work_clock_negotiated() {
            return Err(err("Work clock 0.3 not mutually negotiated"));
        }
        let query = json!({"method":"peer.work_clock", "correlation_id":correlation_id,
            "sender":format!("hub:{}",self.local()), "receiver":format!("hub:{}",self.peer()),
            "coglet":coglet,"request":request,"binding_sha256":binding_sha256});
        validate(false, &query).map_err(err)?;
        let binding = self.binding()?;
        let reply = self.exchange(&query).await?;
        if !binding.is_current_for(self) || !self.work_clock_negotiated() {
            return Err(err("original Work clock custody retired"));
        }
        validate_reply(&query, &reply)?;
        Ok(PeerWorkClockObservation {
            binding,
            request: request.into(),
            binding_sha256: binding_sha256.into(),
            sample: PeerClockSample {
                coglet: coglet.into(),
                anchor: reply["anchor"].as_str().unwrap().into(),
                instance: reply["instance"].as_str().unwrap().into(),
                logical_us: reply["logical_us"].as_u64().unwrap(),
                continuous_us: reply["continuous_us"].as_u64().unwrap(),
            },
        })
    }
    pub(super) async fn respond_work_clock(
        &self,
        request: &Value,
        handler: &Arc<dyn PeeringHandler>,
    ) -> Result<Value, TransportError> {
        let corr = request["correlation_id"].as_str().unwrap();
        if !self.work_clock_negotiated() || !handler.supports_work_clock() {
            return Ok(peer_failure(corr, "unsupported_version", false));
        }
        if request["sender"] != format!("hub:{}", self.peer())
            || request["receiver"] != format!("hub:{}", self.local())
        {
            return Ok(peer_failure(corr, "unauthenticated", false));
        }
        let binding = self.binding()?;
        let sample = match timeout(
            DEFAULT_STREAM_TIMEOUT,
            handler.handle_work_clock(
                binding.clone(),
                request["coglet"].as_str().unwrap(),
                request["request"].as_str().unwrap(),
                request["binding_sha256"].as_str().unwrap(),
            ),
        )
        .await
        {
            Ok(Ok(sample)) if sample.coglet == request["coglet"] => sample,
            _ => return Ok(peer_failure(corr, "unavailable", false)),
        };
        if !binding.is_current_for(self) || !self.work_clock_negotiated() {
            return Err(err("original Work clock custody retired"));
        }
        let reply = json!({"method":"peer.work_clock_sample","correlation_id":corr,
            "sender":format!("hub:{}",self.local()),"receiver":format!("hub:{}",self.peer()),
            "coglet":sample.coglet,"request":request["request"],"binding_sha256":request["binding_sha256"],
            "anchor":sample.anchor,"instance":sample.instance,"logical_us":sample.logical_us,"continuous_us":sample.continuous_us});
        validate(true, &reply).map_err(err)?;
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn work_clock_reply_requires_exact_request_pin_correlation_peer_and_closed_shape() {
        let query = json!({"method":"peer.work_clock","correlation_id":"1".repeat(32),
            "sender":format!("hub:{}","a".repeat(64)),"receiver":format!("hub:{}","b".repeat(64)),
            "coglet":format!("coglet:{}","c".repeat(64)),"request":"2".repeat(32),"binding_sha256":"d".repeat(64)});
        let reply = json!({"method":"peer.work_clock_sample","correlation_id":query["correlation_id"],
            "sender":query["receiver"],"receiver":query["sender"],"coglet":query["coglet"],"request":query["request"],
            "binding_sha256":query["binding_sha256"],"anchor":"e".repeat(64),"instance":"f".repeat(64),"logical_us":500,"continuous_us":600});
        validate(false, &query).unwrap();
        validate_reply(&query, &reply).unwrap();
        for (field, value) in [
            ("correlation_id", json!("3".repeat(32))),
            ("request", json!("3".repeat(32))),
            ("binding_sha256", json!("e".repeat(64))),
            ("sender", query["sender"].clone()),
            ("receiver", query["receiver"].clone()),
            ("coglet", json!(format!("coglet:{}", "d".repeat(64)))),
            ("instance", json!("F".repeat(64))),
            ("anchor", Value::Null),
            ("logical_us", json!(-1)),
            ("continuous_us", json!("600")),
            ("extra", json!(true)),
        ] {
            let mut changed = reply.clone();
            changed[field] = value;
            assert!(validate_reply(&query, &changed).is_err(), "{field}");
        }
        for field in query.as_object().unwrap().keys() {
            let mut changed = query.clone();
            changed.as_object_mut().unwrap().remove(field);
            assert!(validate(false, &changed).is_err(), "{field}");
        }
    }
}
