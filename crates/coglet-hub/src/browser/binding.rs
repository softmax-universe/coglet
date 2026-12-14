//! Browser-only immutable installation pins. No grants, transport or activation.
//! Historical WorkLinks and intent catalogs are never rewritten by this module.
use super::*;
#[path = "agreement.rs"]
pub(in crate::work_router) mod agreement;
#[cfg(test)]
#[path = "join_tests.rs"]
mod join_tests;
#[path = "join.rs"]
mod joined;
pub use agreement::BrowserRequestPin;
pub(in crate::work_router) use agreement::local_retain_origin_pin;
pub(in crate::work_router) use binding as local_binding;
use coglet_runtime::browser_work::BrowserRegistration;
use coglet_types_current::browser_work::{BrowserBinding, INTENT_PIN};
pub(in crate::work_router) use joined::{
    Readiness, check_joined, check_readiness, check_work_readiness, dispatch_preflight,
    retained_pin,
};

pub(in crate::work_router) fn initialize(db: &Connection) -> Result<()> {
    joined::initialize_join(db)?;
    agreement::initialize(db)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_browser_bindings(
            link TEXT NOT NULL, generation TEXT NOT NULL, body TEXT NOT NULL,
            registration TEXT NOT NULL, PRIMARY KEY(link,generation));
         CREATE TABLE IF NOT EXISTS work_browser_heads(
            link TEXT PRIMARY KEY NOT NULL, generation TEXT NOT NULL, active INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS work_browser_items(
            role TEXT NOT NULL, request TEXT NOT NULL, link TEXT NOT NULL,
            generation TEXT NOT NULL, request_digest TEXT NOT NULL,
            PRIMARY KEY(role,request));
         CREATE TRIGGER IF NOT EXISTS work_browser_bindings_u BEFORE UPDATE ON work_browser_bindings
            BEGIN SELECT RAISE(ABORT,'browser registration is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_browser_bindings_d BEFORE DELETE ON work_browser_bindings
            BEGIN SELECT RAISE(ABORT,'browser registration is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_browser_items_u BEFORE UPDATE ON work_browser_items
            BEGIN SELECT RAISE(ABORT,'browser work join is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_browser_items_d BEFORE DELETE ON work_browser_items
            BEGIN SELECT RAISE(ABORT,'browser work join is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_browser_heads_d BEFORE DELETE ON work_browser_heads
            BEGIN SELECT RAISE(ABORT,'browser generation tombstone is permanent'); END;",
    )?;
    Ok(())
}
pub(in crate::work_router) fn registration_value(registration: &BrowserRegistration) -> Value {
    json!({"revision":registration.revision(),"code_generation":registration.code_generation(),
        "delegation_generation":registration.delegation_generation(),
        "router":registration.router(),"device":registration.device()})
}
pub(in crate::work_router) fn binding(tx: &Connection, link: &str) -> Result<BrowserBinding> {
    let body: String = tx
        .query_row(
            "SELECT b.body FROM work_browser_bindings b JOIN work_browser_heads h
         ON b.link=h.link AND b.generation=h.generation WHERE h.link=?1 AND h.active=1",
            [link],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Unavailable)?;
    let binding: BrowserBinding = serde_json::from_str(&body)?;
    if !binding.valid() {
        return Err(Error::Unavailable);
    }
    Ok(binding)
}
/// Select a catalog only from an exact active WorkLink and its authenticated
/// installation. Generic peering routes and historical links remain v1. This
/// validates shape, not execution or disclosure authority; ordinary peering and
/// WorkRouter guards still run independently under the same writer.
pub(crate) fn validate_peering_intent(
    tx: &Transaction<'_>,
    route: &Value,
    outbound: bool,
) -> Result<()> {
    let operation = field(route, "capability")?;
    let report = operation == "intent.report";
    let local = field(route, if outbound { "sender" } else { "receiver" })?;
    let remote = field(route, if outbound { "receiver" } else { "sender" })?;
    let origin = field(route, if report { "target" } else { "origin" })?;
    let executor = field(route, if report { "origin" } else { "target" })?;
    let role = if outbound == report {
        WorkRole::Executor
    } else {
        WorkRole::Origin
    };
    let mut q = tx.prepare(
        "SELECT link FROM work_router_links
        WHERE role=?1 AND household=?2 AND local_router=?3 AND remote_router=?4
          AND origin=?5 AND executor=?6 AND owner=?7 AND active=1",
    )?;
    let ids: Vec<String> = q
        .query_map(
            params![
                role.as_str(),
                field(route, "household")?,
                local,
                remote,
                origin,
                executor,
                field(&route["payload"], "owner")?
            ],
            |r| r.get(0),
        )?
        .collect::<std::result::Result<_, _>>()?;
    // A route cannot choose between differently pinned owners or registrations.
    let id = match ids.as_slice() {
        [] => return intent_contract::validate_payload(operation, &route["payload"]),
        [id] => id,
        _ => return Err(Error::Denied),
    };
    validate(tx, id, operation, &route["payload"])
}
/// Resolve only an explicitly installed per-link catalog, never the payload.
/// Reports/cancels retain the historical common shape under either catalog.
pub(in crate::work_router) fn validate(
    tx: &Connection,
    link: &str,
    operation: &str,
    payload: &Value,
) -> Result<()> {
    if catalog::validate_opt(tx, link, operation, payload)? {
        return Ok(());
    }
    let pin: Option<String> = tx
        .query_row(
            "SELECT b.body FROM work_browser_bindings b JOIN work_browser_heads h
         ON b.link=h.link AND b.generation=h.generation WHERE h.link=?1 AND h.active=1",
            [link],
            |r| r.get(0),
        )
        .optional()?;
    let pin = if let Some(body) = pin {
        let b: BrowserBinding = serde_json::from_str(&body)?;
        if !b.valid() {
            return Err(Error::Unavailable);
        }
        INTENT_PIN
    } else {
        if payload["kind"] == "do" {
            // Preserve structural error classification before missing-install refusal.
            intent_contract::validate_payload_at_pin(INTENT_PIN, operation, payload)?;
            return Err(Error::Unavailable);
        }
        intent_contract::LEGACY_PIN
    };
    intent_contract::validate_payload_at_pin(pin, operation, payload)
}
pub(in crate::work_router) fn retain(
    tx: &Transaction<'_>,
    role: WorkRole,
    link: &str,
    request: &Value,
) -> Result<()> {
    if request["kind"] != "do" {
        return Ok(());
    }
    let b = binding(tx, link)?;
    if request["executor"] != b.browser_executor {
        return Err(Error::Denied);
    }
    if role == WorkRole::Executor {
        agreement::check(tx, link, request, &b)?;
    }
    let changed = tx.execute(
        "INSERT INTO work_browser_items(role,request,link,generation,request_digest) VALUES(?1,?2,?3,?4,?5)",
        params![role.as_str(),field(request,"request")?,link,b.generation.to_string(),digest(request)?],
    )?;
    if changed != 1 {
        return Err(Error::Unavailable);
    }
    Ok(())
}
pub(in crate::work_router) fn contains(
    tx: &Connection,
    role: WorkRole,
    request: &str,
) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_browser_items WHERE role=?1 AND request=?2)",
        params![role.as_str(), request],
        |r| r.get(0),
    )?)
}
/// Checks the immutable retained generation. Replacement never retargets work.
pub(in crate::work_router) fn guard(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
) -> Result<bool> {
    let saved: Option<(String,String,String)> = tx.query_row(
        "SELECT link,generation,request_digest FROM work_browser_items WHERE role=?1 AND request=?2",
        params![role.as_str(),request], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).optional()?;
    let Some((link, generation, request_digest)) = saved else {
        return Ok(false);
    };
    let b = binding(tx, &link)?;
    let item = load_item(tx, role, request)?.ok_or(Error::Denied)?;
    if b.generation.to_string() != generation
        || item.link != link
        || item.digest != request_digest
        || item.cancel
    {
        return Err(Error::Denied);
    }
    if role == WorkRole::Executor {
        agreement::check_retained(tx, &link, &skeleton(&item)?, &item.digest, &b)?;
    }
    Ok(true)
}
impl Store {
    /// Explicit trusted-local registration. The opaque runtime observation must
    /// have been authenticated by DeviceHandler, never parsed from guest JSON.
    /// This pins metadata only: it does not enable browser assignment/effects.
    pub fn work_browser_pin_registration(
        &mut self,
        link: &WorkLink,
        w: &Witness,
        registration: &BrowserRegistration,
        now: &WorkClock,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::work_browser_pin_registration_in(&tx, link, w, registration, now)?;
        tx.commit()?;
        Ok(())
    }
    pub(in crate::work_router) fn work_browser_pin_registration_in(
        tx: &Transaction<'_>,
        link: &WorkLink,
        w: &Witness,
        registration: &BrowserRegistration,
        now: &WorkClock,
    ) -> Result<()> {
        Self::work_browser_pin_registration_record(
            tx,
            link,
            w,
            registration.binding(),
            &registration_value(registration),
            now,
        )
    }

    pub(in crate::work_router) fn work_browser_pin_registration_record(
        tx: &Transaction<'_>,
        link: &WorkLink,
        w: &Witness,
        b: &BrowserBinding,
        registration: &Value,
        now: &WorkClock,
    ) -> Result<()> {
        let expected_router = match link.role {
            WorkRole::Origin => &link.remote_router,
            WorkRole::Executor => &link.local_router,
        };
        if !b.valid()
            || b.browser_executor != link.executor
            || registration["router"]
                != expected_router
                    .strip_prefix("hub:")
                    .unwrap_or(expected_router)
            || (link.role == WorkRole::Executor
                && (registration["device"] != link.witness.device
                    || registration["delegation_generation"] != link.witness.delegation_generation))
            // Until a separate runtime clock projection is qualified, refuse
            // incompatible domains before installing or admitting browser work.
            || link.clock_offset != 0
            || link.private.is_some()
        {
            return Err(Error::Denied);
        }
        let id = link.id()?;
        if catalog::contains(tx, &id)? {
            return Err(Error::Denied);
        }
        if load_link(tx, &id)? != *link {
            return Err(Error::Denied);
        }
        check_witness(tx, &link.witness, Some(w), now.unix_s)?;
        let body = serde_json::to_string(b)?;
        let reg = serde_json::to_string(registration)?;
        let old: Option<(String,String)> = tx.query_row(
            "SELECT body,registration FROM work_browser_bindings WHERE link=?1 AND generation=?2",
            params![id,b.generation.to_string()], |r| Ok((r.get(0)?,r.get(1)?)),
        ).optional()?;
        if let Some((old_body, old_reg)) = old {
            // Removal is a tombstone; identical registration cannot reactivate it.
            if old_body != body || old_reg != reg || binding(tx, &id)? != *b {
                return Err(Error::Denied);
            }
            return Ok(());
        }
        let head: Option<String> = tx
            .query_row(
                "SELECT generation FROM work_browser_heads WHERE link=?1",
                [&id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(head) = head {
            if head.parse::<u64>().map_err(|_| Error::Denied)? >= b.generation {
                return Err(Error::Denied);
            }
            fence(tx, &id)?;
        } else {
            // Never reinterpret historical v1 custody as a newly selected v2 session.
            let n: i64 = tx.query_row(
                "SELECT COUNT(*) FROM work_router_items WHERE link=?1",
                [&id],
                |r| r.get(0),
            )?;
            if n != 0 {
                return Err(Error::Denied);
            }
        }
        let n: i64 = tx.query_row("SELECT COUNT(*) FROM work_browser_bindings", [], |r| {
            r.get(0)
        })?;
        if n >= MAX_ITEMS {
            return Err(Error::Full);
        }
        if tx.execute(
            "INSERT INTO work_browser_bindings VALUES(?1,?2,?3,?4)",
            params![id, b.generation.to_string(), body, reg],
        )? != 1
        {
            return Err(Error::Unavailable);
        }
        tx.execute("INSERT INTO work_browser_heads VALUES(?1,?2,1) ON CONFLICT(link) DO UPDATE SET generation=excluded.generation,active=1",params![id,b.generation.to_string()])?;
        audit(
            tx,
            json!({"method":"work_browser.registration","link":id,"generation":b.generation,"outcome":"pinned_not_activated"}),
        )?;
        Ok(())
    }
    /// Fence pending tuples before removal; never wait for guest cancellation.
    pub fn work_browser_remove_registration(
        &mut self,
        link: &WorkLink,
        w: &Witness,
        now: &WorkClock,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = link.id()?;
        if catalog::contains(&tx, &id)? {
            return Err(Error::Denied);
        }
        if load_link(&tx, &id)? != *link {
            return Err(Error::Denied);
        }
        check_witness(&tx, &link.witness, Some(w), now.unix_s)?;
        binding(&tx, &id)?;
        fence(&tx, &id)?;
        tx.execute(
            "UPDATE work_browser_heads SET active=0 WHERE link=?1",
            [&id],
        )?;
        audit(
            &tx,
            json!({"method":"work_browser.registration","link":id,"outcome":"removed_fenced"}),
        )?;
        tx.commit()?;
        Ok(())
    }
}
fn fence(tx: &Transaction<'_>, link: &str) -> Result<()> {
    // Metadata-only fence in the same sole writer as binding replacement/removal.
    // Cancellation delivery can follow; it cannot make the tuple publishable again.
    tx.execute("UPDATE work_router_items SET cancel=1 WHERE link=?1 AND EXISTS(
        SELECT 1 FROM work_browser_items b WHERE b.role=work_router_items.role AND b.request=work_router_items.request)
        AND terminal IS NULL",[link])?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(in crate::work_router) fn provider_preflight(
    tx: &Transaction<'_>,
    owner: &Witness,
    original: &Value,
    owner_generation: u64,
    executor_generation: u64,
    ready: &dyn Readiness,
    initial: (Option<u64>, u64, u64),
) -> Result<(WorkLink, WorkLink, (u64, u64))> {
    let request = field(original, "request")?;
    let (origin_item, origin_link) = guard_item(tx, WorkRole::Origin, request)?;
    let (executor_item, executor_link) = guard_item(tx, WorkRole::Executor, request)?;
    let (o, e) = browser_local::pair(tx, &origin_link)?.ok_or(Error::Denied)?;
    if origin_item.link != o.id()?
        || executor_item.link != e.id()?
        || executor_link.id()? != e.id()?
        || origin_link.owner != owner.target
        || original["owner"] != origin_link.owner
        || original["executor"] != executor_link.executor
        || origin_link.witness.delegation_generation != owner_generation
        || executor_link.witness.delegation_generation != executor_generation
        || ready.registration()["delegation_generation"] != executor_generation
        || origin_item.digest != digest(original)?
        || executor_item.digest != origin_item.digest
        || tuple(&skeleton(&origin_item)?)? != tuple(original)?
        || tuple(&skeleton(&executor_item)?)? != tuple(original)?
        || origin_item.cancel
        || executor_item.cancel
        || origin_item.state != "reported"
        || executor_item.state != "terminal"
        || origin_item.terminal.is_none()
        || executor_item.terminal != origin_item.terminal
    {
        return Err(Error::Denied);
    }
    let (unix, origin_now, executor_now) = initial;
    if origin_now >= origin_item.local_deadline
        || executor_now >= executor_item.local_deadline
        || executor_now < ready.sampled_at()
    {
        return Err(Error::DeadlineExceeded);
    }
    check_link_witness(tx, &origin_link, Some(owner), unix)?;
    check_link_witness(tx, &executor_link, None, unix)?;
    // Terminal compaction scrubbed item.body; revalidate the actual original
    // request against BOTH selected current catalog bindings explicitly.
    catalog::validate_opt(tx, &origin_item.link, "intent.request", original)?;
    catalog::validate_opt(tx, &executor_item.link, "intent.request", original)?;
    let sampled = WorkClock {
        unix_s: unix,
        logical_us: Some(ready.sampled_at()),
    };
    check_work_readiness(tx, WorkRole::Origin, request, ready, &sampled)?;
    check_work_readiness(tx, WorkRole::Executor, request, ready, &sampled)?;
    let report = origin_item.terminal.as_ref().ok_or(Error::Denied)?;
    if report["status"] == "succeeded" {
        check_joined(tx, WorkRole::Origin, request, report)?;
        check_joined(tx, WorkRole::Executor, request, report)?;
    }
    Ok((
        o,
        e,
        (origin_item.local_deadline, executor_item.local_deadline),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_pin_tables_are_additive_immutable_and_old_sessions_refuse_do() {
        let db = Connection::open_in_memory().unwrap();
        initialize(&db).unwrap();
        let p = json!({"request":"1".repeat(32),"owner":format!("coglet:{}","a".repeat(64)),
            "executor":format!("coglet:{}","b".repeat(64)),"turn":"2".repeat(32),"call":"3".repeat(32),
            "epoch":1,"deadline":100,"kind":"do","app":"browser","text":"open https://example.com/"});
        assert!(validate(&db, "missing", "intent.request", &p).is_err());
        assert!(matches!(binding(&db, "missing"), Err(Error::Unavailable)));
        db.execute(
            "INSERT INTO work_browser_bindings VALUES('x','1','{}','{}')",
            [],
        )
        .unwrap();
        assert!(db.execute("DELETE FROM work_browser_bindings", []).is_err());
        assert!(
            db.execute("UPDATE work_browser_bindings SET body='new'", [])
                .is_err()
        );
        db.execute(
            "INSERT INTO work_browser_items VALUES('origin','r','x','1','digest')",
            [],
        )
        .unwrap();
        assert!(
            db.execute("UPDATE work_browser_items SET generation='2'", [])
                .is_err()
        );
        assert!(db.execute("DELETE FROM work_browser_items", []).is_err());
    }
    #[test]
    fn browser_generation_metadata_fences_original_work_without_rebinding() {
        // Trusted-local SQL fixture, not enrollment or execution proof.
        let mut db = Connection::open_in_memory().unwrap();
        crate::work_router::initialize(&db).unwrap();
        let mut b = BrowserBinding {
            role: "browser-work/v1".into(),
            browser_executor: format!("coglet:{}", "b".repeat(64)),
            wasm_sha256: "c".repeat(64),
            browser_adapter: format!("surface:{}", "d".repeat(64)),
            intent_catalog_sha256: INTENT_PIN.into(),
            browser_catalog_sha256: coglet_types_current::browser_work::BROWSER_PIN.into(),
            generation: 1,
        };
        let p = json!({"request":"1".repeat(32),"owner":format!("coglet:{}","a".repeat(64)),
            "executor":b.browser_executor,"turn":"2".repeat(32),"call":"3".repeat(32),
            "epoch":1,"deadline":100,"kind":"do","app":"browser","text":"open https://example.com/"});
        db.execute(
            "INSERT INTO work_browser_bindings VALUES('x','1',?1,'{}')",
            [serde_json::to_string(&b).unwrap()],
        )
        .unwrap();
        db.execute("INSERT INTO work_browser_heads VALUES('x','1',1)", [])
            .unwrap();
        validate(&db, "x", "intent.request", &p).unwrap();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(
            retain(&tx, WorkRole::Executor, "x", &p).is_err(),
            "missing request-associated origin pin"
        );
        tx.execute("INSERT INTO work_browser_origin_pins VALUES('x',?1,?2)",params![p["request"].as_str().unwrap(),serde_json::to_string(&json!({"tuple":tuple(&p).unwrap(),"digest":digest(&p).unwrap(),"binding":b,"registration":{}})).unwrap()]).unwrap();
        retain(&tx, WorkRole::Executor, "x", &p).unwrap();
        tx.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline)
            VALUES('executor',?1,'x',?2,?3,'assigned','fixture','100','100')",
            params![p["request"].as_str().unwrap(),digest(&p).unwrap(),serde_json::to_string(&p).unwrap()]).unwrap();
        assert!(guard(&tx, WorkRole::Executor, p["request"].as_str().unwrap()).unwrap());
        tx.commit().unwrap();
        b.generation = 2;
        db.execute(
            "INSERT INTO work_browser_bindings VALUES('x','2',?1,'{}')",
            [serde_json::to_string(&b).unwrap()],
        )
        .unwrap();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        fence(&tx, "x").unwrap();
        tx.execute(
            "UPDATE work_browser_heads SET generation='2' WHERE link='x'",
            [],
        )
        .unwrap();
        assert!(guard(&tx, WorkRole::Executor, p["request"].as_str().unwrap()).is_err());
        let original: String = tx
            .query_row("SELECT generation FROM work_browser_items", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(original, "1");
        let cancelled: i64 = tx
            .query_row("SELECT cancel FROM work_router_items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cancelled, 1);
        tx.execute("UPDATE work_browser_heads SET active=0 WHERE link='x'", [])
            .unwrap();
        assert!(matches!(
            validate(&tx, "x", "intent.request", &p),
            Err(Error::Unavailable)
        ));
        tx.commit().unwrap();
    }
}
