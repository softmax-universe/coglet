//! Trusted-local fixed origin. No RPC or guest input can set or replace it.
use super::*;

/// Immutable local receiver policy. Hashes use the current ABI hash helpers:
/// decoded executable SHA-256, deterministic-CBOR manifest SHA-256, and the
/// Git tree hash of the complete `/code/` projection (including auxiliary files).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayOriginPin {
    /// Trusted local name-validation profile, immutable alongside the code pins.
    /// Omission is the historical Surface01 policy; keep its serialized bytes
    /// unchanged so existing WAL and gateway host-policy pins remain valid.
    #[serde(default, skip_serializing_if = "is_surface01")]
    pub contract_profile: crate::ContractProfile,
    pub trace_id: String,
    pub coglet: String,
    pub code_hash: String,
    pub manifest_hash: String,
    pub code_tree_hash: String,
}

fn is_surface01(profile: &crate::ContractProfile) -> bool {
    *profile == crate::ContractProfile::Surface01
}

impl GatewayOriginPin {
    /// Derive pins from trusted admitted setup, not from remote status metadata.
    pub fn from_setup(setup: &Value, trace_id: String) -> Result<Self> {
        validate("correlation-id", &json!(trace_id))?;
        let runtime = Runtime::from_fixture(setup)?;
        Self::from_runtime(&runtime, trace_id)
    }

    fn from_runtime(runtime: &Runtime, trace_id: String) -> Result<Self> {
        let code = runtime
            .files
            .files()
            .get("/code/bin/step.wasm")
            .ok_or("gateway origin missing executable")?;
        let projection = runtime
            .files
            .files()
            .iter()
            .filter(|(path, _)| path.starts_with("/code/"))
            .map(|(path, bytes)| (path.clone(), bytes.clone()))
            .collect();
        Ok(Self {
            contract_profile: runtime.contract_profile,
            trace_id,
            coglet: runtime.manifest["id"]
                .as_str()
                .ok_or("missing coglet")?
                .into(),
            code_hash: digest(&hex::decode(code).map_err(|e| e.to_string())?),
            manifest_hash: digest(&cbor(&runtime.manifest)?),
            code_tree_hash: Snapshot::new(projection)?.tree_hash()?,
        })
    }

    fn validate_runtime(&self, runtime: &Runtime) -> Result<()> {
        if runtime.manifest["version"] != "1.0" {
            return Err("gateway origin requires current ABI 1.0 profile".into());
        }
        if runtime.contract_profile != self.contract_profile {
            return Err("gateway origin contract profile mismatch".into());
        }
        validate("correlation-id", &json!(self.trace_id))?;
        if Self::from_runtime(runtime, self.trace_id.clone())? != *self {
            return Err("gateway origin code/manifest/target pin mismatch".into());
        }
        if runtime
            .trace_id
            .as_ref()
            .is_some_and(|id| id != &self.trace_id)
        {
            return Err("gateway origin live trace mismatch".into());
        }
        if runtime.trace_id.is_none()
            && (runtime.step != 0 || !runtime.records.is_empty() || runtime.sealed)
        {
            return Err("gateway origin missing nonpristine trace".into());
        }
        if let Some(attempt) = &runtime.unresolved_attempt
            && (attempt["trace_id"] != self.trace_id || attempt["coglet"] != self.coglet)
        {
            return Err("gateway origin attempted trace/target mismatch".into());
        }
        Ok(())
    }
}

impl RuntimeService {
    pub fn gateway_origin(&self) -> Option<&GatewayOriginPin> {
        self.gateway_origin.as_ref()
    }

    pub(super) fn validate_gateway_origin(
        state: &ServiceState,
        records: impl Iterator<Item = Value>,
        policy: Option<&GatewayOriginPin>,
    ) -> Result<()> {
        if state
            .gateway_origin
            .as_ref()
            .is_some_and(|saved| Some(saved) != policy)
        {
            return Err("gateway origin durable policy cannot be disabled or rebound".into());
        }
        let Some(pin) = policy else {
            return Ok(());
        };
        if !state.completed_segments.is_empty() {
            return Err("gateway origin forbids completed segments".into());
        }
        pin.validate_runtime(&state.runtime)?;
        if let Some(staged) = &state.staged_boundary {
            pin.validate_runtime(&staged.runtime)?;
        }
        for record in records {
            if record["trace_id"] != pin.trace_id
                || record["coglet"] != pin.coglet
                || (record.get("code_hash").is_some() && record["code_hash"] != pin.code_hash)
                || (record.get("manifest_hash").is_some()
                    && record["manifest_hash"] != pin.manifest_hash)
            {
                return Err("gateway origin retained record mismatch".into());
            }
        }
        Ok(())
    }

    pub(super) fn guard_gateway_trace(&self, trace: &Value) -> Result<()> {
        if self
            .gateway_origin
            .as_ref()
            .is_some_and(|pin| trace != &pin.trace_id)
        {
            return Err("gateway origin trace mismatch".into());
        }
        Ok(())
    }

    pub(super) fn guard_gateway_successor(&self) -> Result<()> {
        if self.gateway_origin.is_some() {
            return Err("permission_denied: gateway origin forbids successor creation".into());
        }
        Ok(())
    }

    pub(super) fn guard_gateway_recovery(&self, record: &Value) -> Result<()> {
        self.guard_gateway_trace(&record["trace_id"])?;
        if let Some(inputs) = &self.state.runtime.unresolved_attempt {
            self.guard_gateway_trace(&inputs["trace_id"])?;
        }
        Ok(())
    }
}
