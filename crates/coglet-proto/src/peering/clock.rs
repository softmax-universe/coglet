//! Opt-in peering 0.2 runtime observations. Evidence, never Work authority.
use super::*;

/// A trusted native handler's projection. Public fields are deliberate: proto
/// cannot sample a RuntimeService (the dependency points the other way). Only
/// the enrolled remote native owner may supply this projection; wire/config
/// parsing cannot construct a PeerClockObservation on the receiving side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerClockSample {
    pub coglet: String,
    pub anchor: String,
    pub instance: String,
    pub logical_us: u64,
    pub continuous_us: u64,
}

/// Snapshot returned on the exact encrypted, mutually 0.2-enrolled connection.
/// Not serializable or recoverable. It establishes neither current remote
/// liveness nor permission to execute: a native supervisor must join the actual
/// executor bracket, original tuple/epoch, freshness and writer authority.
#[derive(Clone)]
pub struct PeerClockObservation {
    binding: PeeringBinding,
    sample: PeerClockSample,
}
impl PeerClockObservation {
    pub fn binding(&self) -> &PeeringBinding {
        &self.binding
    }
    pub fn sample(&self) -> &PeerClockSample {
        &self.sample
    }
    pub fn is_current_for(&self, session: &PeeringSession) -> bool {
        session.clock_negotiated() && self.binding.is_current_for(session)
    }
}

pub(super) fn pin_version(state: &AtomicU8, version: u8) -> Result<(), TransportError> {
    match state.compare_exchange(0, version, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => Ok(()),
        Err(old) if old == version => Ok(()),
        _ => Err(err(
            "peering selection cannot change on an enrolled connection",
        )),
    }
}
pub(super) fn selected_version(request: &Value, reply: &Value) -> Result<u8, TransportError> {
    let version = reply["selection"]["version"]
        .as_str()
        .ok_or_else(|| err("missing version"))?;
    if !request["offer"]["versions"]
        .as_array()
        .is_some_and(|v| v.iter().any(|v| v == version))
    {
        return Err(err("unoffered peering version selected"));
    }
    match version {
        "0.1" => Ok(1),
        "0.2" => Ok(2),
        "0.3" => Ok(3),
        _ => Err(err("unsupported peering version selected")),
    }
}

pub(super) fn validate_clock(reply: bool, value: &Value) -> Result<(), String> {
    let fields = if reply {
        &[
            "method",
            "correlation_id",
            "sender",
            "receiver",
            "coglet",
            "anchor",
            "instance",
            "logical_us",
            "continuous_us",
        ][..]
    } else {
        &["method", "correlation_id", "sender", "receiver", "coglet"][..]
    };
    let obj = closed_object(value, fields, &[])?;
    require_const(
        obj,
        "method",
        if reply {
            "peer.clock_sample"
        } else {
            "peer.clock"
        },
    )?;
    for (key, rule) in [
        ("correlation_id", "correlation-id"),
        ("sender", "hub-id"),
        ("receiver", "hub-id"),
        ("coglet", "coglet-id"),
    ] {
        validate_common(rule, &obj[key])?;
    }
    if reply {
        for field in ["anchor", "instance"] {
            let hex = obj[field].as_str().ok_or("invalid clock identity")?;
            if hex.len() != 64
                || !hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("invalid clock identity".into());
            }
        }
        for field in ["logical_us", "continuous_us"] {
            validate_common("uint64", &obj[field])?;
        }
    }
    Ok(())
}
fn validate_reply(request: &Value, reply: &Value) -> Result<(), TransportError> {
    validate_clock(true, reply).map_err(err)?;
    if reply["correlation_id"] != request["correlation_id"]
        || reply["sender"] != request["receiver"]
        || reply["receiver"] != request["sender"]
        || reply["coglet"] != request["coglet"]
    {
        return Err(err("peering clock reply binding mismatch"));
    }
    Ok(())
}
impl PeeringSession {
    pub fn clock_negotiated(&self) -> bool {
        self.is_mutually_enrolled()
            && self.inbound_enrolled.load(Ordering::Acquire) >= 2
            && self.outbound_enrolled.load(Ordering::Acquire) >= 2
    }

    /// Obtain one read-only observation. The caller must bracket this whole
    /// future with actual executor-runtime samples and enforce its own bounded
    /// freshness. Refusal/timeout supplies no evidence and no effect receipt.
    pub async fn sample_runtime_clock(
        &self,
        correlation_id: &str,
        coglet: &str,
    ) -> Result<PeerClockObservation, TransportError> {
        if !self.clock_negotiated() {
            return Err(err("peering clock 0.2 not mutually negotiated"));
        }
        let request = json!({"method":"peer.clock", "correlation_id":correlation_id,
            "sender":format!("hub:{}",self.local()), "receiver":format!("hub:{}",self.peer()), "coglet":coglet});
        validate_clock(false, &request).map_err(err)?;
        let binding = self.binding()?;
        let reply = self.exchange(&request).await?;
        if !binding.is_current_for(self) || !self.clock_negotiated() {
            return Err(err("peering clock custody retired"));
        }
        validate_reply(&request, &reply)?;
        Ok(PeerClockObservation {
            binding,
            sample: PeerClockSample {
                coglet: coglet.into(),
                anchor: reply["anchor"].as_str().unwrap().into(),
                instance: reply["instance"].as_str().unwrap().into(),
                logical_us: reply["logical_us"].as_u64().unwrap(),
                continuous_us: reply["continuous_us"].as_u64().unwrap(),
            },
        })
    }

    pub(super) async fn respond_clock(
        &self,
        request: &Value,
        handler: &Arc<dyn PeeringHandler>,
    ) -> Result<Value, TransportError> {
        let corr = request["correlation_id"].as_str().unwrap();
        if !self.clock_negotiated() || !handler.supports_clock() {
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
            handler.handle_clock(binding.clone(), request["coglet"].as_str().unwrap()),
        )
        .await
        {
            Ok(Ok(sample)) if sample.coglet == request["coglet"] => sample,
            _ => return Ok(peer_failure(corr, "unavailable", false)),
        };
        if !binding.is_current_for(self) || !self.clock_negotiated() {
            return Err(err("peering clock custody retired"));
        }
        let reply = json!({"method":"peer.clock_sample", "correlation_id":corr,
            "sender":format!("hub:{}",self.local()), "receiver":format!("hub:{}",self.peer()),
            "coglet":sample.coglet, "anchor":sample.anchor, "instance":sample.instance,
            "logical_us":sample.logical_us, "continuous_us":sample.continuous_us});
        validate_clock(true, &reply).map_err(err)?;
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clock_reply_binding_rejects_each_foreign_identity_and_malformed_sample() {
        let request = json!({"method":"peer.clock", "correlation_id":"1".repeat(32),
            "sender":format!("hub:{}","a".repeat(64)),"receiver":format!("hub:{}","b".repeat(64)),
            "coglet":format!("coglet:{}","c".repeat(64))});
        let reply = json!({"method":"peer.clock_sample","correlation_id":request["correlation_id"],
            "sender":request["receiver"],"receiver":request["sender"],"coglet":request["coglet"],
            "anchor":"d".repeat(64),"instance":"e".repeat(64),"logical_us":u64::MAX,"continuous_us":0});
        assert!(validate_reply(&request, &reply).is_ok());
        for (field, value) in [
            ("sender", json!(format!("hub:{}", "f".repeat(64)))),
            ("receiver", json!(format!("hub:{}", "f".repeat(64)))),
            ("coglet", json!(format!("coglet:{}", "f".repeat(64)))),
            ("correlation_id", json!("2".repeat(32))),
            ("anchor", json!("D".repeat(64))),
            ("instance", json!("e".repeat(63))),
            ("logical_us", json!(-1)),
            ("continuous_us", json!(true)),
            ("logical_us", json!("1")),
            ("continuous_us", Value::Null),
        ] {
            let mut changed = reply.clone();
            changed[field] = value;
            assert!(validate_reply(&request, &changed).is_err(), "{field}");
        }
        let mut changed = reply.clone();
        changed["unknown"] = json!(1);
        assert!(validate_reply(&request, &changed).is_err());
    }
}
