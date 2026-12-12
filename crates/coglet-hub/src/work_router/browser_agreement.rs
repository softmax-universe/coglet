//! Request-associated local binding agreement. Not transport/disclosure authority.
//! No constructor, Clone or serde implementation: a peer/guest cannot manufacture
//! an origin pin. Remote transfer remains unavailable without its own reviewed
//! authenticated custody mechanism.
use super::*;
use coglet_runtime::browser_work::BrowserCompletionEvidence;

pub struct BrowserRequestPin {
    request: String,
    tuple: Value,
    digest: String,
    correlation: Option<String>,
    origin: WorkLink,
    binding: BrowserBinding,
    registration: Value,
}
pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS work_browser_origin_pins(
        link TEXT NOT NULL, request TEXT NOT NULL, body TEXT NOT NULL,
        PRIMARY KEY(link,request));
        CREATE TRIGGER IF NOT EXISTS work_browser_origin_pins_u BEFORE UPDATE ON work_browser_origin_pins
        BEGIN SELECT RAISE(ABORT,'original browser request pin is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_origin_pins_d BEFORE DELETE ON work_browser_origin_pins
        BEGIN SELECT RAISE(ABORT,'original browser request pin is immutable'); END;")?;
    Ok(())
}
pub(in crate::work_router) fn retained_pin(
    tx: &Connection,
    role: WorkRole,
    request: &str,
) -> Result<(BrowserBinding, Value)> {
    let (body, registration): (String, String) = tx
        .query_row(
            "SELECT b.body,b.registration FROM work_browser_bindings b JOIN work_browser_items i
        ON i.link=b.link AND i.generation=b.generation WHERE i.role=?1 AND i.request=?2",
            params![role.as_str(), request],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(Error::Unavailable)?;
    Ok((
        serde_json::from_str(&body)?,
        serde_json::from_str(&registration)?,
    ))
}
/// Validate the closed receipt projection against the already admitted action.
pub(in crate::work_router) fn check_completion_evidence(
    original: &Value,
    correlation: &str,
    binding: &BrowserBinding,
    registration: &Value,
    evidence: &BrowserCompletionEvidence,
) -> Result<()> {
    use coglet_types_current::browser_work::{TASK_LABEL, command_url, hex};
    let url = field(original, "text")
        .ok()
        .and_then(command_url)
        .ok_or(Error::Denied)?;
    if !binding.valid()
        || original["kind"] != "do"
        || original["app"] != "browser"
        || original["executor"] != binding.browser_executor
        || evidence.binding != *binding
        || evidence.request_digest != digest(original)?
        || !hex(correlation, 32)
        || evidence.correlation_id != correlation
        || !hex(&evidence.revision, 64)
        || evidence.revision != registration["revision"]
        || evidence.code_generation != registration["code_generation"]
        || evidence.delegation_generation == 0
        || evidence.delegation_generation != registration["delegation_generation"]
        || !hex(&evidence.open.action_id, 32)
        || !hex(&evidence.keep.action_id, 32)
        || evidence.open.action_id == evidence.keep.action_id
        || evidence.open.grant_epoch == 0
        || evidence.open.grant_epoch != evidence.keep.grant_epoch
        || evidence.open_arguments_sha256 != digest(&json!({"url":url,"task_label":TASK_LABEL}))?
    {
        return Err(Error::Denied);
    }
    Ok(())
}

fn registration(tx: &Connection, link: &str, b: &BrowserBinding) -> Result<Value> {
    let body: String = tx.query_row(
        "SELECT registration FROM work_browser_bindings WHERE link=?1 AND generation=?2",
        params![link, b.generation.to_string()],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&body)?)
}
pub(super) fn check(
    tx: &Transaction<'_>,
    link: &str,
    request: &Value,
    b: &BrowserBinding,
) -> Result<()> {
    check_retained(tx, link, request, &digest(request)?, b)
}
pub(super) fn check_retained(
    tx: &Transaction<'_>,
    link: &str,
    request: &Value,
    request_digest: &str,
    b: &BrowserBinding,
) -> Result<()> {
    let body: Option<String> = tx
        .query_row(
            "SELECT body FROM work_browser_origin_pins WHERE link=?1 AND request=?2",
            params![link, field(request, "request")?],
            |r| r.get(0),
        )
        .optional()?;
    let body: Value = serde_json::from_str(&body.ok_or(Error::Denied)?)?;
    if body["tuple"] != tuple(request)?
        || body["digest"] != request_digest
        || body["binding"] != serde_json::to_value(b)?
        || body["registration"] != registration(tx, link, b)?
    {
        return Err(Error::Denied);
    }
    Ok(())
}
// Only the same-Store composition can call this, while it owns both the
// original admitted adapter record and the executor reservation writer.
pub(in crate::work_router) fn local_retain_origin_pin(
    tx: &Transaction<'_>,
    origin: &WorkLink,
    executor: &WorkLink,
    request: &Value,
    request_digest: &str,
    correlation: &str,
) -> Result<()> {
    let o = origin.id()?;
    let e = executor.id()?;
    let b = binding(tx, &o)?;
    let reg = registration(tx, &o, &b)?;
    if binding(tx, &e)? != b
        || registration(tx, &e, &b)? != reg
        || request_digest != digest(request)?
        || request["kind"] != "do"
        || request["owner"] != origin.owner
        || request["executor"] != executor.executor
    {
        return Err(Error::Denied);
    }
    let n: i64 = tx.query_row("SELECT COUNT(*) FROM work_browser_origin_pins", [], |r| {
        r.get(0)
    })?;
    if n >= MAX_ITEMS {
        return Err(Error::Full);
    }
    let body = json!({"tuple":tuple(request)?,"digest":request_digest,
        "binding":b,"registration":reg,"correlation":correlation});
    if tx.execute(
        "INSERT INTO work_browser_origin_pins VALUES(?1,?2,?3)",
        params![e, field(request, "request")?, serde_json::to_string(&body)?],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    Ok(())
}

impl Store {
    /// Observe the actual admitted origin generation/artifact under its current
    /// Witness and writer. This immutable metadata is not a current effect lease.
    pub fn work_browser_request_pin(
        &mut self,
        w: &Witness,
        request: &str,
        now: &WorkClock,
    ) -> Result<BrowserRequestPin> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, origin) = guard_item(&tx, WorkRole::Origin, request)?;
        check_link_witness(&tx, &origin, Some(w), now.unix_s)?;
        if !guard(&tx, WorkRole::Origin, request)?
            || !item.live()
            || item.cancel
            || now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
        {
            return Err(Error::Denied);
        }
        let binding = binding(&tx, &item.link)?;
        let registration = registration(&tx, &item.link, &binding)?;
        // Only the accepted original adapter action supplies correlation. A
        // direct legacy request has no such provenance and remains usable only
        // by its historical trusted-local fixture path, not the native receiver.
        let correlation = tx.query_row(
            "SELECT correlation FROM work_adapter_actions WHERE coglet=?1 AND id=?2 AND request=?2 AND accepted=1 AND capability='intent.request'",
            params![origin.owner, request], |r| r.get(0),
        ).optional()?;
        Ok(BrowserRequestPin {
            request: request.into(),
            tuple: tuple(&skeleton(&item)?)?,
            digest: item.digest,
            correlation,
            origin,
            binding,
            registration,
        })
    }
    /// Import only an opaque pin from the original Store, BEFORE admitting the
    /// corresponding executor request. Neither a current local registration nor
    /// the payload executor alone establishes agreement with a delayed origin.
    pub fn work_browser_pin_origin_request(
        &mut self,
        link: &WorkLink,
        w: &Witness,
        pin: &BrowserRequestPin,
        now: &WorkClock,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = link.id()?;
        check_link_witness(&tx, link, Some(w), now.unix_s)?;
        if link.role != WorkRole::Executor
            || load_link(&tx, &id)? != *link
            || link.household != pin.origin.household
            || link.origin != pin.origin.origin
            || link.owner != pin.origin.owner
            || link.executor != pin.origin.executor
            || link.local_router != pin.origin.remote_router
            || link.remote_router != pin.origin.local_router
            || link.clock_offset != 0
            || link.private.is_some()
            || binding(&tx, &id)? != pin.binding
            || registration(&tx, &id, &pin.binding)? != pin.registration
            || now.logical_us.ok_or(Error::DeadlineExceeded)? >= num(&pin.tuple, "deadline")?
        {
            return Err(Error::Denied);
        }
        let mut body = json!({"tuple":pin.tuple,"digest":pin.digest,"binding":pin.binding,"registration":pin.registration});
        if let Some(correlation) = &pin.correlation {
            body["correlation"] = json!(correlation);
        }
        let body = serde_json::to_string(&body)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT body FROM work_browser_origin_pins WHERE link=?1 AND request=?2",
                params![id, pin.request],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(existing) = existing {
            return if existing == body {
                Ok(())
            } else {
                Err(Error::Denied)
            };
        }
        let n: i64 = tx.query_row("SELECT COUNT(*) FROM work_browser_origin_pins", [], |r| {
            r.get(0)
        })?;
        if n >= MAX_ITEMS {
            return Err(Error::Full);
        }
        if tx.execute(
            "INSERT INTO work_browser_origin_pins VALUES(?1,?2,?3)",
            params![id, pin.request, body],
        )? != 1
        {
            return Err(Error::Unavailable);
        }
        tx.commit()?;
        Ok(())
    }
}
