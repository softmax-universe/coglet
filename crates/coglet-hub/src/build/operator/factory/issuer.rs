//! Protected local completion issuer. A JSON result or worker success cannot
//! enter this API: it reads the exact committed ticket through the live DB/WAL.
use super::*;
use serde_json::json;

/// Operator-provisioned Factory identity, never decoded from guest output.
/// Includes the complete approved /code map, manifest, and authenticated source.
pub struct FactoryDeployment {
    pub manifest: Value,
    pub code: BTreeMap<String, String>,
    pub source: String,
}

/// One admitted request and its protected ticket ceilings. Does not promote,
/// approve, rebuild an authority, or renew either clock domain's deadline.
pub struct FactoryCompletionIssuer {
    key: SigningKey,
    calls: std::sync::atomic::AtomicUsize,
    deployment: FactoryDeployment,
    ticket: TicketLink,
    request: Request,
    required: Vec<GateRequirement>,
    human_approval: bool,
}
#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Request {
    target: String,
    base: String,
    goal: String,
    expires_at: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    owner: String,
    request: Request,
    state: String,
    completion: Option<Completion>,
    failure: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    candidate: String,
    proposal_sha256: String,
    reports_sha256: String,
}
impl FactoryCompletionIssuer {
    /// Trusted embedding provisioning, not a remote certificate import. Pin the
    /// request at submission, before build/trial; never learn it from completion.
    pub fn new(
        key: SigningKey,
        deployment: FactoryDeployment,
        ticket: TicketLink,
        request: &Value,
        required: Vec<GateRequirement>,
        human_approval: bool,
    ) -> Result<Self> {
        let request: Request = serde_json::from_value(request.clone())?;
        super::super::super::checked("correlation-id", &json!(ticket.ticket_id))?;
        if deployment.source.is_empty()
            || deployment.source.len() > 1024
            || deployment.code.is_empty()
            || request.expires_at == 0
            || request.expires_at > i64::MAX as u64
            || request.goal.is_empty()
            || request.goal.len() > 1024
            || request.goal.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            key,
            calls: std::sync::atomic::AtomicUsize::new(0),
            deployment,
            ticket,
            request,
            required,
            human_approval,
        })
    }

    /// Non-resettable observation of this protected issuer's actual sign path.
    pub fn signing_invocations(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Consume the ORIGINAL pending evaluation only after committed completion.
    /// No caller-supplied record, report, status, scope, epoch or signing callback.
    pub fn complete(
        &self,
        pending: PendingFactoryEvaluation,
        proposal: &Value,
        runtime: &coglet_runtime::RuntimeService,
        db: &coglet_db::Database,
    ) -> Result<(OperatorAuthority, Vec<u8>)> {
        let a = &pending.authority;
        a.current()?;
        if self.key.verifying_key() != pending.factory
            || a.pin.ticket.as_ref() != Some(&self.ticket)
            || self.request.target != a.build.scope.coglet
            || Some(&self.request.base) != a.build.scope.base.as_ref()
        {
            return Err(Error::Denied);
        }
        let now = runtime
            .verify_database_application(db, &self.deployment.manifest, &self.deployment.code)
            .map_err(|_| Error::Denied)?;
        if now >= self.request.expires_at {
            return Err(Error::Denied);
        }
        let (raw, policy) = db
            .factory_ticket_snapshot(&self.deployment.source, &self.ticket.ticket_id)
            .map_err(|_| Error::Denied)?;
        let sources: Vec<String> = serde_json::from_str(&policy)?;
        let record: Record = serde_json::from_str(&raw)?;
        let c = record.completion.ok_or(Error::Denied)?;
        if !sources.contains(&self.deployment.source)
            || record.owner != self.deployment.source
            || record.request != self.request
            || record.state != "done"
            || record.failure.is_some()
            || c.candidate != a.build.scope.candidate
            || c.proposal_sha256
                != hash(&coglet_proto::wire::encode(proposal).map_err(|_| Error::Invalid)?)
            || c.reports_sha256
                != hash(
                    &coglet_proto::wire::encode(&proposal["gates"]).map_err(|_| Error::Invalid)?,
                )
        {
            return Err(Error::Denied);
        }
        let result = FactoryResult {
            ticket: self.ticket.clone(),
            scope: a.build.scope.clone(),
            proposal_sha256: c.proposal_sha256,
            epoch: a.pin.epoch,
            status: "done".into(),
            required: self.required.clone(),
            human_approval: self.human_approval,
        };
        // Validate exact original reports/request AND current epoch/clock before
        // the real key invocation, not only after a signature has been produced.
        pending.validate_result(proposal, &result)?;
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let certificate = sign_factory_result(&self.key, result)?;
        let authority = pending.with_factory_result(proposal, &certificate)?;
        Ok((authority, certificate))
    }
}
