//! One original Work owner using the existing LLM transaction ledger in kernel.db.
#![cfg_attr(not(feature = "installed-work-host"), allow(dead_code))]
use super::*;
use coglet_llm::{
    Call,
    http::{Api, HttpConfig, SecretStore, pool::Prepared},
    pool_http::{self, Control, Gate, Phase},
    transaction,
};
use std::{
    sync::{TryLockError, atomic::AtomicBool},
    time::{Duration, Instant},
};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskPolicy {
    pub route: String,
    pub sender: String,
    pub provider: String,
    pub endpoint: String,
    pub model: String,
    pub secret_name: String,
    pub max_output_tokens: u32,
    pub max_prompt_bytes: u32,
    pub input_micro_per_token: i64,
    pub output_micro_per_token: i64,
    pub timeout_ms: u64,
    pub budget: i64,
}
impl AskPolicy {
    fn http(&self) -> HttpConfig {
        HttpConfig {
            api: Api::OpenAi,
            endpoint: self.endpoint.clone(),
            model: self.model.clone(),
            secret_name: self.secret_name.clone(),
            max_output_tokens: self.max_output_tokens,
            max_prompt_bytes: self.max_prompt_bytes,
            input_micro_per_token: self.input_micro_per_token,
            output_micro_per_token: self.output_micro_per_token,
            timeout: Duration::from_millis(self.timeout_ms),
            chat: Default::default(),
        }
    }
    fn bytes(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(self)?)
    }
    pub fn validate(&self) -> Result<i64> {
        coglet_runtime::validate("hub-id", &json!(self.sender)).map_err(|_| Error::Invalid)?;
        let ceiling = self
            .http()
            .validate_loopback()
            .map_err(|_| Error::Invalid)?;
        if self.route.is_empty()
            || self.route.len() > 128
            || self.provider.is_empty()
            || self.timeout_ms == 0
            || self.timeout_ms > 30_000
            || ceiling <= 0
            || self.budget < ceiling
        {
            return Err(Error::Invalid);
        }
        Ok(ceiling)
    }
    pub(crate) fn check(&self, tx: &Transaction<'_>, target: &str) -> Result<()> {
        let pin: Vec<u8> = tx.query_row(
            "SELECT policy FROM work_ask_policy WHERE target=?",
            [target],
            |r| r.get(0),
        )?;
        if pin != self.bytes()? {
            return Err(Error::Denied);
        }
        Ok(())
    }
}
impl Store {
    /// Trusted startup provisioning. Reopen requires the exact immutable policy;
    /// never resets budgets, exposure or original request bindings.
    pub fn work_ask_provision(&mut self, target: &str, policy: &AskPolicy) -> Result<()> {
        self.work_ask_provision_all(&[(target, policy)])
    }
    /// Validate and commit the complete startup policy set atomically.
    pub(crate) fn work_ask_provision_all(&mut self, policies: &[(&str, &AskPolicy)]) -> Result<()> {
        for (_, policy) in policies {
            policy.validate()?;
        }
        crate::sqlite::busy_timeout(&self.db, Duration::ZERO)?;
        let mut tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction::initialize(&mut tx).map_err(|_| Error::Unavailable)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS work_ask_policy(target TEXT PRIMARY KEY,policy BLOB NOT NULL);
            CREATE TRIGGER IF NOT EXISTS work_ask_policy_no_replace BEFORE INSERT ON work_ask_policy WHEN EXISTS(SELECT 1 FROM work_ask_policy WHERE target=NEW.target OR rowid=NEW.rowid) BEGIN SELECT RAISE(ABORT,'immutable ask policy'); END;
            CREATE TRIGGER IF NOT EXISTS work_ask_policy_no_update BEFORE UPDATE ON work_ask_policy BEGIN SELECT RAISE(ABORT,'immutable ask policy'); END;
            CREATE TRIGGER IF NOT EXISTS work_ask_policy_no_delete BEFORE DELETE ON work_ask_policy BEGIN SELECT RAISE(ABORT,'immutable ask policy'); END;
            CREATE TABLE IF NOT EXISTS work_ask_binding(work TEXT PRIMARY KEY,coglet TEXT NOT NULL,llm TEXT NOT NULL,configuration BLOB NOT NULL,UNIQUE(coglet,llm));
            CREATE TRIGGER IF NOT EXISTS work_ask_binding_no_replace BEFORE INSERT ON work_ask_binding WHEN EXISTS(SELECT 1 FROM work_ask_binding WHERE work=NEW.work OR rowid=NEW.rowid OR (coglet=NEW.coglet AND llm=NEW.llm)) BEGIN SELECT RAISE(ABORT,'immutable ask binding'); END;
            CREATE TRIGGER IF NOT EXISTS work_ask_binding_no_update BEFORE UPDATE ON work_ask_binding BEGIN SELECT RAISE(ABORT,'immutable ask binding'); END;
            CREATE TRIGGER IF NOT EXISTS work_ask_binding_no_delete BEFORE DELETE ON work_ask_binding BEGIN SELECT RAISE(ABORT,'immutable ask binding'); END;")?;
        for &(target, policy) in policies {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM work_ask_policy WHERE target=?)",
                [target],
                |r| r.get(0),
            )?;
            if !exists {
                if tx.execute(
                    "INSERT INTO work_ask_policy VALUES(?,?)",
                    params![target, policy.bytes()?],
                )? != 1
                {
                    return Err(Error::Unavailable);
                }
                transaction::set_budget(&mut tx, target, policy.budget)
                    .map_err(|_| Error::Unavailable)?;
            }
            policy.check(&tx, target)?;
        }
        tx.commit()?;
        Ok(())
    }
}
fn current(
    tx: &Transaction<'_>,
    witness: &Witness,
    runtime: &RuntimeService,
    peer: &PeeringSession,
    work: &str,
    policy: &AskPolicy,
    call: Option<&Call>,
) -> Result<(Value, Value)> {
    policy.check(tx, &witness.target)?;
    runtime
        .check_calibrated_work_peer(work, peer)
        .map_err(|_| Error::Denied)?;
    let pin = retained(tx, work)?.ok_or(Error::Denied)?;
    check_custody(runtime, work, &pin)?;
    let deadline = pin["execution"]["local_deadline"]
        .as_u64()
        .ok_or(Error::Denied)?;
    let window = execution_window(tx, witness, &witness.target, &pin["event"], deadline, now())?;
    let cfg = runtime
        .calibrated_work_configuration(work)
        .map_err(|_| Error::Denied)?;
    let request = runtime
        .calibrated_work_llm(work)
        .map_err(|_| Error::Denied)?;
    if pin["event"]["payload"]["kind"] != "ask"
        || cfg["route"] != policy.route
        || cfg["llm_sender"] != policy.sender
        || request["model"] != policy.route
        || call.is_some_and(|c| {
            c.request != request || c.coglet != witness.target || c.provider != policy.provider
        })
    {
        return Err(Error::Denied);
    }
    window.check_at(now()).map_err(|_| Error::Denied)?;
    Ok((request, cfg))
}
fn lock<'a, T>(
    mutex: &'a Mutex<T>,
    control: &Control<'_>,
) -> pool_http::Result<std::sync::MutexGuard<'a, T>> {
    loop {
        control.check()?;
        match mutex.try_lock() {
            Ok(g) => return Ok(g),
            Err(TryLockError::Poisoned(_)) => return Err(pool_http::Error::Denied),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}
#[cfg(test)]
type PhaseHook = Option<Box<dyn FnMut(Phase)>>;
#[cfg(test)]
thread_local! { pub(crate) static PHASE_HOOK: std::cell::RefCell<PhaseHook> = const { std::cell::RefCell::new(None) }; }
struct ProviderGate {
    store: Arc<Mutex<Store>>,
    runtime: Arc<Mutex<RuntimeService>>,
    witness: Witness,
    peer: PeeringSession,
    work: String,
    policy: AskPolicy,
    call: Call,
    configuration: Value,
}
impl Gate for ProviderGate {
    type Writer<'a>
        = Transaction<'a>
    where
        Self: 'a;
    fn with_writer<T>(
        &mut self,
        phase: Phase,
        control: &Control<'_>,
        callback: impl FnOnce(&mut Transaction<'_>) -> pool_http::Result<T>,
    ) -> pool_http::Result<T> {
        #[cfg(test)]
        PHASE_HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook(phase);
            }
        });
        let mut store = lock(&self.store, control)?;
        crate::sqlite::busy_timeout(&store.db, Duration::ZERO)
            .map_err(|_| pool_http::Error::Denied)?;
        // SQLite acquisition never inherits Store::open's five-second busy wait.
        let mut tx = loop {
            control.check()?;
            match store
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
            {
                Ok(tx) => break tx,
                Err(rusqlite::Error::SqliteFailure(e, _))
                    if e.code == rusqlite::ErrorCode::DatabaseBusy =>
                {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(_) => return Err(pool_http::Error::Denied),
            }
        };
        let runtime = lock(&self.runtime, control)?;
        let (_, cfg) = current(
            &tx,
            &self.witness,
            &runtime,
            &self.peer,
            &self.work,
            &self.policy,
            Some(&self.call),
        )
        .map_err(|_| pool_http::Error::Denied)?;
        let binding: (String, String, Vec<u8>) = tx
            .query_row(
                "SELECT coglet,llm,configuration FROM work_ask_binding WHERE work=?",
                [&self.work],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|_| pool_http::Error::Denied)?;
        if cfg != self.configuration
            || binding
                != (
                    self.call.coglet.clone(),
                    self.call.request["id"]
                        .as_str()
                        .ok_or(pool_http::Error::Denied)?
                        .into(),
                    serde_json::to_vec(&cfg).map_err(|_| pool_http::Error::Denied)?,
                )
        {
            return Err(pool_http::Error::Denied);
        }
        // Fresh SQL-free checks immediately precede the actual synchronous poll.
        let pin = retained(&tx, &self.work)
            .map_err(|_| pool_http::Error::Denied)?
            .ok_or(pool_http::Error::Denied)?;
        let window = execution_window(
            &tx,
            &self.witness,
            &self.witness.target,
            &pin["event"],
            pin["execution"]["local_deadline"]
                .as_u64()
                .ok_or(pool_http::Error::Denied)?,
            now(),
        )
        .map_err(|_| pool_http::Error::Denied)?;
        window
            .check_at(now())
            .map_err(|_| pool_http::Error::Denied)?;
        runtime
            .check_calibrated_work_peer(&self.work, &self.peer)
            .map_err(|_| pool_http::Error::Denied)?;
        control.check()?;
        let result = callback(&mut tx)?;
        if phase == Phase::Retain {
            // Settlement is still tentative: expiry during receipt parsing or
            // accounting rolls it back, preserving the full uncertain exposure.
            let pin = retained(&tx, &self.work)
                .map_err(|_| pool_http::Error::Denied)?
                .ok_or(pool_http::Error::Denied)?;
            let window = execution_window(
                &tx,
                &self.witness,
                &self.witness.target,
                &pin["event"],
                pin["execution"]["local_deadline"]
                    .as_u64()
                    .ok_or(pool_http::Error::Denied)?,
                now(),
            )
            .map_err(|_| pool_http::Error::Denied)?;
            window
                .check_at(now())
                .map_err(|_| pool_http::Error::Denied)?;
            control.check()?;
            runtime
                .check_calibrated_work(&self.work)
                .map_err(|_| pool_http::Error::Denied)?;
            tx.commit().map_err(|_| pool_http::Error::Denied)?;
        }
        Ok(result)
    }
}
/// Run exactly once on the executor's bounded blocking worker, with the original
/// SurfaceSession kept alive by its owner. Secrets are resolved before the writer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run(
    store: &Arc<Mutex<Store>>,
    runtime: &Arc<Mutex<RuntimeService>>,
    witness: &Witness,
    peer: &PeeringSession,
    work: &str,
    policy: &AskPolicy,
    secrets: &mut impl SecretStore,
    cancelled: &AtomicBool,
) -> Result<()> {
    let initial_deadline = Instant::now()
        .checked_add(Duration::from_millis(policy.timeout_ms))
        .ok_or(Error::Invalid)?;
    let initial = Control {
        deadline: initial_deadline,
        cancelled,
    };
    let (request, configuration, cutoff) = {
        let mut store = lock(store, &initial).map_err(|_| Error::Unavailable)?;
        crate::sqlite::busy_timeout(&store.db, Duration::ZERO)?;
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let runtime = lock(runtime, &initial).map_err(|_| Error::Unavailable)?;
        let sampled = Instant::now();
        let (request, cfg) = current(&tx, witness, &runtime, peer, work, policy, None)?;
        let pin = retained(&tx, work)?.ok_or(Error::Denied)?;
        let remaining = pin["execution"]["local_deadline"]
            .as_u64()
            .ok_or(Error::Denied)?
            .checked_sub(
                runtime
                    .check_calibrated_work(work)
                    .map_err(|_| Error::Denied)?,
            )
            .filter(|n| *n > 0)
            .ok_or(Error::DeadlineExceeded)?;
        (
            request,
            cfg,
            sampled
                .checked_add(Duration::from_micros(remaining))
                .ok_or(Error::Invalid)?,
        )
    };
    let control = Control {
        deadline: initial_deadline.min(cutoff),
        cancelled,
    };
    let call = Call {
        coglet: witness.target.clone(),
        request,
        provider: policy.provider.clone(),
        ceiling: policy.validate()?,
    };
    let prepared = Prepared::new(policy.http(), &call, secrets).map_err(|_| Error::Denied)?;
    {
        let mut store = lock(store, &control).map_err(|_| Error::Unavailable)?;
        let mut tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let runtime = lock(runtime, &control).map_err(|_| Error::Unavailable)?;
        let (_, cfg) = current(&tx, witness, &runtime, peer, work, policy, Some(&call))?;
        if cfg != configuration {
            return Err(Error::Denied);
        }
        control.check().map_err(|_| Error::DeadlineExceeded)?;
        let claim = transaction::claim(
            &mut tx,
            &call,
            now()
                .ok_or(Error::Unavailable)?
                .checked_mul(1000)
                .ok_or(Error::Invalid)?,
            |db| {
                if db
                    .execute(
                        "INSERT INTO work_ask_binding VALUES(?,?,?,?)",
                        params![
                            work,
                            call.coglet,
                            call.request["id"].as_str().ok_or("LLM id")?,
                            serde_json::to_vec(&cfg).map_err(|_| "configuration")?
                        ],
                    )
                    .map_err(|_| "binding storage")?
                    != 1
                {
                    return Err("binding not retained".into());
                }
                Ok(())
            },
        )
        .map_err(|_| Error::Denied)?;
        tx.commit()?; // exposure committed BEFORE even Connect
        if claim != transaction::Claim::NewlyClaimed {
            return Err(Error::Denied);
        }
    }
    let mut gate = ProviderGate {
        store: store.clone(),
        runtime: runtime.clone(),
        witness: Witness {
            hub: witness.hub,
            device: witness.device,
            target: witness.target.clone(),
            scope: witness.scope.clone(),
            grant: witness.grant.clone(),
            delegation_generation: witness.delegation_generation,
        },
        peer: peer.clone(),
        work: work.into(),
        policy: policy.clone(),
        call: call.clone(),
        configuration: configuration.clone(),
    };
    prepared
        .dispatch(&mut gate, &control, |tx, completion| {
            transaction::settle(tx, &call, completion, |_| Ok(()))
                .map_err(|_| pool_http::Error::Denied)
        })
        .map_err(|_| Error::Denied)?;
    // Retention COMMIT has succeeded. Fresh current authority for the WAL, and
    // this read-only SQL writer is dropped afterward, never committed after WAL.
    let mut store = lock(store, &control).map_err(|_| Error::Unavailable)?;
    let tx = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut runtime = lock(runtime, &control).map_err(|_| Error::Unavailable)?;
    current(&tx, witness, &runtime, peer, work, policy, Some(&call))?;
    let raw: Vec<u8> = tx.query_row(
        "SELECT reply FROM requests WHERE coglet=? AND id=? AND state='terminal'",
        params![
            call.coglet,
            call.request["id"].as_str().ok_or(Error::Denied)?
        ],
        |r| r.get(0),
    )?;
    let reply: Value = coglet_proto::wire::decode(&raw).map_err(|_| Error::Denied)?;
    let pin = retained(&tx, work)?.ok_or(Error::Denied)?;
    let window = execution_window(
        &tx,
        witness,
        &witness.target,
        &pin["event"],
        pin["execution"]["local_deadline"]
            .as_u64()
            .ok_or(Error::Denied)?,
        now(),
    )?;
    runtime
        .stage_calibrated_work_reply(work, &policy.sender, &reply, &|| {
            control
                .check()
                .map_err(|_| "Work provider cancelled or expired".to_owned())?;
            window
                .check_at(now())
                .map_err(|_| "permission_denied".into())
        })
        .map_err(|_| Error::Denied)
}
