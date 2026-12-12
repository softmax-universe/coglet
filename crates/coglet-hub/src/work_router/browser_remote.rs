//! Finite device-attested browser custody on the canonical Hub Store.
use super::*;
use coglet_proto::{authority::AuthorityError, transport::Session};
use coglet_runtime::browser_work::BrowserCompletionEvidence;
use coglet_types_current::browser_work::BrowserBinding;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserRemoteSettings {
    household: String,
    origin: WitnessPin,
    executor: WitnessPin,
    binding: BrowserBinding,
    origin_surface: String,
    executor_surface: String,
    origin_wasm_sha256: String,
}

pub(crate) struct BrowserRemote {
    settings: BrowserRemoteSettings,
    lease: Option<Lease>,
}
pub(super) struct Lease {
    pub(super) id: String,
    pub(super) channel_binding: [u8; 32],
    pub(super) until: Instant,
    pub(super) anchor: (Instant, u64),
    pub(super) epoch: [u64; 2],
    registration: Value,
}

struct DeviceReadiness {
    binding: BrowserBinding,
    registration: Value,
    request: String,
    now: u64,
}
impl browser::Readiness for DeviceReadiness {
    fn request(&self) -> Option<&str> {
        Some(&self.request)
    }
    fn sampled_at(&self) -> u64 {
        self.now
    }
    fn binding(&self) -> &BrowserBinding {
        &self.binding
    }
    fn registration(&self) -> Value {
        self.registration.clone()
    }
}

pub(super) fn exact(value: &Value, keys: &[&str]) -> Result<()> {
    value
        .as_object()
        .filter(|map| map.len() == keys.len() && keys.iter().all(|key| map.contains_key(*key)))
        .map(|_| ())
        .ok_or(Error::Invalid)
}

/// The only failure the compiled browser-work principal may publish: the fixed
/// redacted message, non-retryable, optional unknown-effect detail, no extras.
pub(crate) fn fixed_failure(report: &Value) -> bool {
    let error = &report["error"];
    let code_ok = error["code"].as_str().is_some_and(|c| {
        matches!(
            c,
            "invalid_argument"
                | "unsupported_version"
                | "unauthenticated"
                | "permission_denied"
                | "not_found"
                | "conflict"
                | "resource_exhausted"
                | "unavailable"
                | "deadline_exceeded"
                | "cancelled"
                | "internal"
        )
    });
    report["status"] == "failed"
        && report["summary"] == ""
        && code_ok
        && error["message"] == "Browser work did not complete."
        && error["retryable"] == false
        && error.as_object().is_some_and(|m| {
            m.keys()
                .all(|k| matches!(k.as_str(), "code" | "message" | "retryable" | "details"))
        })
        && error
            .get("details")
            .is_none_or(|d| *d == json!({"effect":"unknown"}))
}

/// Closed completion payload: the seven original tuple fields plus status,
/// summary and (failure only) the fixed error. Nothing else is admitted.
fn closed_completion(args: &Value) -> bool {
    let n = args.as_object().map_or(0, serde_json::Map::len);
    match args["status"].as_str() {
        Some("succeeded") => {
            n == 9 && args["summary"] == coglet_types_current::browser_work::SUMMARY
        }
        Some("failed") => n == 10 && fixed_failure(args),
        _ => false,
    }
}

impl BrowserRemote {
    pub(crate) fn new(settings: BrowserRemoteSettings) -> Result<Self> {
        let o = settings.origin.witness()?;
        let e = settings.executor.witness()?;
        if !settings.binding.valid()
            || o.hub != e.hub
            || o.device != e.device
            || o.target == e.target
            || e.target != settings.binding.browser_executor
            || settings.origin.method != "hub.inbox"
            || settings.executor.method != "hub.inbox"
            || !valid_common("correlation-id", &settings.household)
            || !valid_common("surface-id", &settings.origin_surface)
            || !valid_common("surface-id", &settings.executor_surface)
            || settings.origin_surface == settings.executor_surface
            || !coglet_types_current::browser_work::hex(&settings.origin_wasm_sha256, 64)
        {
            return Err(Error::Denied);
        }
        Ok(Self {
            settings,
            lease: None,
        })
    }

    fn settle_lapsed(
        s: &BrowserRemoteSettings,
        lease: &mut Option<Lease>,
        store: &mut Store,
    ) -> Result<()> {
        let (o, e) = (s.origin.witness()?, s.executor.witness()?);
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        retire_browser_local_in(&tx, &o.target, &e.target, &s.household)?;
        tx.commit()?;
        *lease = None;
        Ok(())
    }

    /// A receipt/request outside the current owner lifetime is audit-only: it is
    /// checked against a retained original and recorded, never applied.
    fn audit_late(store: &mut Store, household: &str, role: WorkRole, body: &Value, op: &str) {
        let claimed = [&body["act"]["action"]["args"], &body["receipt"]["tuple"]]
            .into_iter()
            .find(|v| v["request"].is_string());
        let Some(claimed) = claimed else { return };
        let Some(request) = claimed["request"].as_str() else {
            return;
        };
        let Ok(tx) = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
        else {
            return;
        };
        // Bind to the retained original: the full immutable tuple must match.
        let bound = matches!(load_item(&tx, role, request), Ok(Some(item))
            if skeleton(&item).and_then(|s| tuple(&s)).ok() == tuple(claimed).ok()
                && tuple(claimed).is_ok()
                && (body["receipt"].is_null()
                    || (body["receipt"]["request_digest"] == item.digest
                        && super::browser_delivery::check_ack_in(
                            &tx,
                            role,
                            request,
                            &body["receipt"],
                            true,
                        )
                        .is_ok())));
        if bound {
            let _ = crate::audit(
                &tx,
                json!({"method":"browser_remote.late","household":household,
                       "operation":op,"request":request,"outcome":"audit_only"}),
            );
            let _ = tx.commit();
        }
    }

    pub(crate) fn operation(
        &mut self,
        store: &mut Store,
        session: &Session,
        wire: &Value,
        unix: Option<u64>,
    ) -> Result<Value> {
        let entered = Instant::now();
        // Conservatively advance the trusted Unix sample through writer waits.
        // Rounding up avoids extending Authority expiry by a partial second.
        let unix_now = || {
            unix.and_then(|t| {
                t.checked_add(
                    entered
                        .elapsed()
                        .as_secs()
                        .checked_add(u64::from(entered.elapsed().subsec_nanos() != 0))?,
                )
            })
        };
        let s = &self.settings;
        let origin = s.origin.witness()?;
        let executor = s.executor.witness()?;
        if session.peer() != origin.device || session.local() != origin.hub {
            return Err(Error::Denied);
        }
        let channel_binding = session.channel_binding().map_err(|_| Error::Unavailable)?;
        let params = &wire["params"];
        let operation = field(params, "operation")?;
        let body = &params["body"];
        let (role, w, surface, index) = match operation {
            "intent.complete" | "intent.assign.ack" => {
                (WorkRole::Executor, &executor, &s.executor_surface, 1)
            }
            _ => (WorkRole::Origin, &origin, &s.origin_surface, 0),
        };
        if wire["target"] != w.target {
            return Err(Error::Denied);
        }
        if operation == "open" {
            exact(body, &["clock", "registration", "binding", "sources"])?;
            let clock = num(body, "clock")?;
            let registration = &body["registration"];
            exact(
                registration,
                &[
                    "revision",
                    "code_generation",
                    "delegation_generation",
                    "router",
                    "device",
                ],
            )?;
            if self
                .lease
                .as_ref()
                .is_some_and(|old| Instant::now() < old.until)
            {
                return Err(Error::Denied);
            }
            // The previous owner lifetime lapsed: its unfinished originals can
            // never be completed. Settle them failed/effect-unknown BEFORE the
            // replacement lease so late receipts are audit-only. A live poll hold
            // refuses this open; the lapsed lease is kept and retried.
            Self::settle_lapsed(s, &mut self.lease, store)?;
            if clock == 0
                || registration["code_generation"]
                    .as_u64()
                    .is_none_or(|n| n == 0)
                || !registration["revision"]
                    .as_str()
                    .is_some_and(|r| coglet_types_current::browser_work::hex(r, 64))
                || registration["delegation_generation"] != s.executor.delegation_generation
                || body["binding"] != serde_json::to_value(&s.binding)?
                || body["sources"] != json!([s.origin_surface, s.executor_surface])
            {
                return Err(Error::Denied);
            }
            store.work_browser_pin_device_pair(
                &s.household,
                &origin,
                &executor,
                &s.binding,
                registration,
                || {
                    Ok(WorkClock {
                        unix_s: unix_now(),
                        logical_us: Some(clock),
                    })
                },
            )?;
            let mut epochs = [0; 2];
            for (i, role, w, surface) in [
                (0, WorkRole::Origin, &origin, &s.origin_surface),
                (1, WorkRole::Executor, &executor, &s.executor_surface),
            ] {
                let epoch = store
                    .work_adapter_surface_state(surface)?
                    .map_or(0, |v| v.0)
                    .checked_add(1)
                    .ok_or(Error::Full)?;
                store.work_adapter_pin_epoch(&AdapterEpoch {
                    surface: surface.clone(),
                    role,
                    coglet: w.target.clone(),
                    grant_epoch: epoch,
                    expires_us: clock.checked_add(30_000_000).ok_or(Error::Full)?,
                    witness: WitnessPin::of(w),
                })?;
                epochs[i] = epoch;
            }
            let started = Instant::now();
            let id = field(wire, "correlation_id")?.to_owned();
            self.lease = Some(Lease {
                id,
                channel_binding,
                until: started + Duration::from_secs(30),
                anchor: (started, clock),
                epoch: epochs,
                registration: registration.clone(),
            });
            return Ok(json!({"epochs":epochs}));
        }
        if operation == "poll.resolve" {
            // Lease validity and the logical clock are sampled inside the
            // canonical writer, after any lock wait.
            let lease = self.lease.as_ref();
            // Caller clock ahead of the lease projection stays ahead after the
            // writer wait (same skew as every other in-writer sample).
            let skew = lease
                .and_then(|l| {
                    let t = l
                        .anchor
                        .1
                        .checked_add(u64::try_from(l.anchor.0.elapsed().as_micros()).ok()?)?;
                    Some(num(body, "clock").ok()?.saturating_sub(t))
                })
                .unwrap_or(0);
            let now = || {
                lease.and_then(|lease| {
                    (channel_binding == lease.channel_binding
                        && Instant::now() < lease.until
                        && body["owner_lifetime"] == lease.id)
                        .then(|| {
                            let elapsed =
                                u64::try_from(lease.anchor.0.elapsed().as_micros()).ok()?;
                            lease.anchor.1.checked_add(elapsed)?.checked_add(skew)
                        })
                        .flatten()
                })
            };
            return super::browser_poll::resolve(store, body, &channel_binding, now);
        }
        if self
            .lease
            .as_ref()
            .is_some_and(|old| Instant::now() >= old.until)
        {
            // Best effort: a live poll hold defers settlement to the next call.
            let _ = Self::settle_lapsed(s, &mut self.lease, store);
        }
        let Some(lease) = self.lease.as_ref().filter(|lease| {
            channel_binding == lease.channel_binding
                && Instant::now() < lease.until
                && body["owner_lifetime"] == lease.id
        }) else {
            if operation != "poll.begin" {
                Self::audit_late(store, &s.household, role, body, operation);
            }
            return if operation == "poll.begin" {
                Ok(json!({"refused":body["poll"]}))
            } else {
                Err(Error::Unavailable)
            };
        };
        let projected = lease
            .anchor
            .1
            .checked_add(
                u64::try_from(lease.anchor.0.elapsed().as_micros()).map_err(|_| Error::Full)?,
            )
            .ok_or(Error::Full)?;
        let logical = projected.max(num(body, "clock")?);
        // Caller clock ahead of the lease projection stays ahead: every later
        // in-writer sample adds the same skew to the advancing lease anchor.
        let skew = logical - projected;
        let ready = |request: &str| DeviceReadiness {
            binding: s.binding.clone(),
            registration: lease.registration.clone(),
            request: request.into(),
            now: logical,
        };
        if operation == "poll.begin" {
            let request = field(&body["poll"], "request")?;
            // These application errors prove that begin returned before commit.
            return match super::browser_poll::begin(
                store,
                body,
                lease,
                [&origin, &executor],
                [&s.origin_surface, &s.executor_surface],
                || WorkClock {
                    unix_s: unix_now(),
                    logical_us: Some(logical),
                },
                skew,
                &ready(request),
            ) {
                Err(
                    Error::Denied
                    | Error::Invalid
                    | Error::DeadlineExceeded
                    | Error::Unavailable
                    | Error::Authority(
                        AuthorityError::PermissionDenied | AuthorityError::InvalidArgument,
                    ),
                ) => Ok(json!({"refused":body["poll"]})),
                Ok(mut reply) => {
                    // `unix_now()` rounds UP for conservative expiry checks;
                    // that future bound is not an observed rollback floor.
                    reply["unix"] = json!(unix.ok_or(Error::Denied)?);
                    Ok(reply)
                }
                other => other,
            };
        }
        let act = &body["act"];
        let action = &act["action"];
        let receipt = &body["receipt"];
        let request = field(
            if operation.ends_with(".ack") {
                &receipt["tuple"]
            } else {
                &action["args"]
            },
            "request",
        )?;
        if operation.ends_with(".ack") {
            exact(body, &["owner_lifetime", "clock", "receipt"])?;
            // Resampled inside each canonical ACK writer, after any lock wait.
            let ack_now = || -> Result<WorkClock> {
                let t = lease
                    .anchor
                    .1
                    .checked_add(
                        u64::try_from(lease.anchor.0.elapsed().as_micros())
                            .map_err(|_| Error::Full)?,
                    )
                    .ok_or(Error::Full)?
                    .checked_add(skew)
                    .ok_or(Error::Full)?;
                // An expired owner lease is no clock: the ACK writer then keeps a
                // late receipt audit-only instead of persisting it.
                Ok(WorkClock {
                    unix_s: unix_now(),
                    logical_us: (Instant::now() < lease.until).then_some(t),
                })
            };
            if receipt["grant_epoch"] != lease.epoch[index] {
                return Err(Error::Denied);
            }
            match role {
                WorkRole::Origin => {
                    exact(
                        receipt,
                        &[
                            "tuple",
                            "request_digest",
                            "request_action",
                            "correlation",
                            "report_sha256",
                            "event_sha256",
                            "source",
                            "grant_epoch",
                            "receiver",
                            "receiver_revision",
                            "receiver_code_generation",
                            "receiver_wasm_sha256",
                            "binding",
                        ],
                    )?;
                    if receipt["receiver_wasm_sha256"] != s.origin_wasm_sha256
                        || receipt["receiver_code_generation"]
                            .as_u64()
                            .is_none_or(|n| n == 0)
                        || !receipt["receiver_revision"]
                            .as_str()
                            .is_some_and(|r| coglet_types_current::browser_work::hex(r, 64))
                    {
                        return Err(Error::Denied);
                    }
                    store.work_browser_ack_report_data(w, receipt, ack_now, true)?;
                }
                WorkRole::Executor => {
                    exact(
                        receipt,
                        &[
                            "tuple",
                            "request_digest",
                            "correlation",
                            "event_sha256",
                            "source",
                            "grant_epoch",
                            "registration",
                        ],
                    )?;
                    exact(
                        &receipt["registration"],
                        &[
                            "binding",
                            "revision",
                            "code_generation",
                            "delegation_generation",
                            "history_digest",
                            "router",
                            "device",
                        ],
                    )?;
                    if !receipt["registration"]["history_digest"]
                        .as_str()
                        .is_some_and(|d| coglet_types_current::browser_work::hex(d, 64))
                    {
                        return Err(Error::Denied);
                    }
                    store.work_browser_ack_assignment_data(w, receipt, ack_now, true)?;
                }
            };
            return Ok(json!({"ack":digest(receipt)?}));
        }

        if action["capability"] != operation
            || action["coglet"] != w.target
            || act["grant_epoch"] != lease.epoch[index]
        {
            return Err(Error::Denied);
        }
        let sample = || -> Result<(AdapterNow, u64)> {
            // Judged inside each canonical writer: an expired owner lease is
            // no clock, so nothing durable is admitted after it lapses.
            if Instant::now() >= lease.until {
                return Err(Error::Unavailable);
            }
            let t = lease
                .anchor
                .1
                .checked_add(
                    u64::try_from(lease.anchor.0.elapsed().as_micros()).map_err(|_| Error::Full)?,
                )
                .ok_or(Error::Full)?
                .checked_add(skew)
                .ok_or(Error::Full)?;
            Ok((
                AdapterNow {
                    adapter_us: Some(t),
                    work: WorkClock {
                        unix_s: unix_now(),
                        logical_us: Some(t),
                    },
                },
                t,
            ))
        };
        let (outcome, event) = match operation {
            "intent.request" => {
                exact(body, &["owner_lifetime", "clock", "act"])?;
                if action["args"]["kind"] != "do"
                    || action["args"]["app"] != "browser"
                    || action["args"]["executor"] != executor.target
                {
                    return Err(Error::Denied);
                }
                // Admission is metadata-only; assignment below resamples under
                // its canonical writer after any admission lock wait.
                let result = store.work_adapter_act_inner(
                    surface,
                    w,
                    act,
                    Some(&mut || Ok(sample()?.0)),
                    None,
                )?;
                let event = if result.accepted && !result.replayed {
                    store.work_browser_local_admit_clock(w, request, || {
                        let (fresh, t) = sample()?;
                        if t >= num(action, "deadline")? {
                            return Err(Error::DeadlineExceeded);
                        }
                        Ok(fresh.work)
                    })?;
                    let observed = std::cell::Cell::new(logical);
                    store.work_router_assign_inner_browser(
                        Some(&executor),
                        request,
                        true,
                        |_| {
                            let (fresh, t) = sample()?;
                            if t >= num(action, "deadline")? {
                                return Err(Error::DeadlineExceeded);
                            }
                            observed.set(t);
                            Ok(fresh.work)
                        },
                        Some(&mut || {
                            Ok(Box::new(DeviceReadiness {
                                now: observed.get(),
                                ..ready(request)
                            }))
                        }),
                    )?;
                    Some(store.work_browser_retain_delivery_for(
                        WorkRole::Executor,
                        &executor,
                        request,
                        &s.executor_surface,
                        lease.epoch[1],
                        || {
                            let (fresh, t) = sample()?;
                            if t >= num(action, "deadline")? {
                                return Err(Error::DeadlineExceeded);
                            }
                            Ok(fresh)
                        },
                    )?)
                } else {
                    None
                };
                (result, event)
            }
            "intent.complete" => {
                exact(body, &["owner_lifetime", "clock", "act", "evidence"])?;
                super::browser_poll::require_ack_epoch(&store.db, request, false, lease.epoch[1])?;
                let original = store
                    .work_adapter_action(&origin.target, request)?
                    .filter(|a| a.accepted)
                    .ok_or(Error::Denied)?;
                let first = &original.envelope["act"]["action"];
                // The immutable tuple includes the original Work deadline.
                // The OUTER action deadline is adapter-clock translated and is
                // checked separately by work_adapter_precheck below.
                if tuple(&action["args"])? != tuple(&first["args"])?
                    || action["correlation_id"] != first["correlation_id"]
                    || !closed_completion(&action["args"])
                {
                    return Err(Error::Denied);
                }
                // Join/Deliver: the identical accepted completion already committed
                // but its origin join or report delivery did not (transient writer
                // failure): finish it without any new executor write or evidence.
                let resume = store.remote_completion_live(
                    &executor,
                    request,
                    &origin,
                    &action["args"],
                    action["id"].as_str().unwrap_or_default(),
                    &sample()?.0.work,
                )?;
                if !action["id"].as_str().is_some_and(|i| {
                    i.len() == 32 && i.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                }) {
                    return Err(Error::Invalid);
                }
                store.work_adapter_precheck(surface, act, sample()?.1)?;
                if resume != Resume::No {
                } else if action["args"]["status"] == "succeeded" {
                    store.retain_remote_browser_evidence(
                        &origin,
                        &executor,
                        request,
                        &body["evidence"],
                        &|| Ok(sample()?.0.work),
                    )?;
                } else if !body["evidence"].is_null() || !fixed_failure(&action["args"]) {
                    return Err(Error::Denied);
                } else if action["args"]["error"].get("details").is_none() {
                    // Once an effect poll began the effect is uncertain: the
                    // failure must carry the fixed `effect: unknown` marker.
                    let begun: bool = store.db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM work_browser_polls WHERE request=?1 AND kind='effect')",
                        [request],
                        |r| r.get(0),
                    )?;
                    if begun {
                        return Err(Error::Denied);
                    }
                }
                let result = store.work_adapter_act_inner(
                    surface,
                    w,
                    act,
                    None,
                    Some(&mut || {
                        let (fresh, t) = sample()?;
                        Ok((
                            fresh,
                            Box::new(DeviceReadiness {
                                now: t,
                                ..ready(request)
                            }),
                        ))
                    }),
                )?;
                let event = if result.accepted
                    && (!result.replayed || matches!(resume, Resume::Join | Resume::Deliver))
                    && (resume == Resume::Deliver
                        || store.work_browser_pair_report(&origin, request, || {
                            let (fresh, t) = sample()?;
                            Ok((
                                fresh.work,
                                Box::new(DeviceReadiness {
                                    now: t,
                                    ..ready(request)
                                }),
                            ))
                        })?) {
                    store.work_router_take_report_browser_guarded(
                        &origin,
                        request,
                        true,
                        &sample()?.0.work,
                        |_| Ok(()),
                        Some(&mut || {
                            let (fresh, t) = sample()?;
                            Ok((
                                fresh.work,
                                Box::new(DeviceReadiness {
                                    now: t,
                                    ..ready(request)
                                }),
                            ))
                        }),
                    )?;
                    Some(store.work_browser_retain_delivery_for(
                        WorkRole::Origin,
                        &origin,
                        request,
                        &s.origin_surface,
                        lease.epoch[0],
                        || Ok(sample()?.0),
                    )?)
                } else {
                    None
                };
                (result, event)
            }
            "intent.cancel" => {
                exact(body, &["owner_lifetime", "clock", "act"])?;
                // Only the configured pair's browser originals: the generic
                // cancel path would accept another link sharing this Witness.
                let browser: bool = store.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM work_browser_items b
                     JOIN work_router_links l ON l.link=b.link
                     WHERE b.role='origin' AND b.request=?1 AND l.role='origin'
                     AND l.household=?2 AND l.owner=?3 AND l.executor=?4)",
                    params![request, s.household, origin.target, executor.target],
                    |r| r.get(0),
                )?;
                if !browser {
                    return Err(Error::Denied);
                }
                (
                    store.work_adapter_act_inner(
                        surface,
                        w,
                        act,
                        Some(&mut || Ok(sample()?.0)),
                        None,
                    )?,
                    None,
                )
            }
            _ => return Err(Error::Denied),
        };
        let id = field(action, "id")?;
        let seq = if outcome.accepted {
            // A replay never allocates a second outcome sequence for the same
            // accepted action: it returns the one already reserved.
            match outcome
                .replayed
                .then(|| store.work_adapter_outcome_seq(surface, id))
                .transpose()?
                .flatten()
            {
                Some(seq) => Some(seq),
                None => store.work_adapter_outcome_reserve(surface, id)?,
            }
        } else {
            None
        };
        // This is an admission outcome, not a delivery acknowledgement. Original
        // request/effect/report delivery is never retried after uncertain entry.
        Ok(json!({"accept":outcome.receipt,"seq":seq,"event":event}))
    }
}

#[derive(PartialEq, Eq)]
enum Resume {
    No,
    Join,
    Deliver,
    Receipt,
}

impl Store {
    /// A cancelled, terminal or past-deadline original takes no completion:
    /// record audit-only and refuse before any receipt/terminal write.
    fn remote_completion_live(
        &mut self,
        executor: &Witness,
        request: &str,
        origin: &Witness,
        args: &Value,
        completion_id: &str,
        now: &WorkClock,
    ) -> Result<Resume> {
        // The retry must be the SAME accepted completion action, not a fresh id.
        let known = match args["request"].as_str() {
            Some(_) => self
                .work_adapter_action(&executor.target, completion_id)?
                .is_some_and(|a| a.accepted),
            None => false,
        };
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = guard_item(&tx, WorkRole::Executor, request)?;
        check_link_witness(&tx, &link, Some(executor), now.unix_s)?;
        if known && item.terminal.as_ref() == Some(args) && !item.cancel {
            let (o, olink) = guard_item(&tx, WorkRole::Origin, request)?;
            check_link_witness(&tx, &olink, Some(origin), now.unix_s)?;
            if !o.cancel && now.logical_us.is_some_and(|t| t < o.local_deadline) {
                if o.terminal.is_none() {
                    return Ok(Resume::Join);
                }
                if o.terminal.as_ref() == Some(args) {
                    let acked: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM work_browser_deliveries WHERE role='origin' AND request=?1)",
                        [request],
                        |r| r.get(0),
                    )?;
                    return Ok(if acked {
                        Resume::Receipt
                    } else {
                        Resume::Deliver
                    });
                }
            }
        }
        if item.cancel
            || item.terminal.is_some()
            || now.logical_us.is_none_or(|t| t >= item.local_deadline)
        {
            audit(
                &tx,
                json!({"method":"work_browser.completion","request":request,"outcome":"audit_only"}),
            )?;
            tx.commit()?;
            return Err(Error::DeadlineExceeded);
        }
        Ok(Resume::No)
    }

    fn retain_remote_browser_evidence(
        &mut self,
        origin: &Witness,
        executor: &Witness,
        request: &str,
        evidence: &Value,
        clock: &dyn Fn() -> Result<WorkClock>,
    ) -> Result<()> {
        use super::browser::{agreement::check_completion_evidence, retained_pin};
        let projection =
            BrowserCompletionEvidence::decode(evidence.clone()).map_err(|_| Error::Denied)?;
        let original = self
            .work_adapter_action(&origin.target, request)?
            .filter(|a| a.accepted)
            .ok_or(Error::Denied)?;
        let action = &original.envelope["act"]["action"];
        let args = &action["args"];
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Sampled inside the writer transaction, not at RPC entry.
        let now = &clock()?;
        for operation in [&projection.open, &projection.keep] {
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM work_browser_polls WHERE request=?1
                AND kind='effect' AND cursor=?2 AND held=0 AND finished=1)",
                params![request, operation.action_id],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(Error::Denied);
            }
        }
        // A late, cancelled or terminal original never retains evidence: record
        // an audit-only entry and refuse before any receipt/operation row exists.
        for (role, witness) in [(WorkRole::Origin, origin), (WorkRole::Executor, executor)] {
            let (item, link) = guard_item(&tx, role, request)?;
            check_link_witness(&tx, &link, Some(witness), now.unix_s)?;
            let late = !item.live()
                || item.cancel
                || item.terminal.is_some()
                || now.logical_us.is_none_or(|t| t >= item.local_deadline);
            if late {
                audit(
                    &tx,
                    json!({"method":"work_browser.joined","request":request,"outcome":"audit_only"}),
                )?;
                tx.commit()?;
                return Err(Error::DeadlineExceeded);
            }
        }
        let body = json!({"projection":evidence,"tuple":tuple(args)?,"binding":projection.binding,
            "request_digest":projection.request_digest,"revision":projection.revision,
            "code_generation":projection.code_generation,"delegation_generation":projection.delegation_generation});
        let body = serde_json::to_string(&body)?;
        for (role, witness) in [(WorkRole::Origin, origin), (WorkRole::Executor, executor)] {
            let (item, link) = guard_item(&tx, role, request)?;
            check_link_witness(&tx, &link, Some(witness), now.unix_s)?;
            let (binding, registration) = retained_pin(&tx, role, request)?;
            check_completion_evidence(
                args,
                field(action, "correlation_id")?,
                &binding,
                &registration,
                &projection,
            )?;
            if item.digest != projection.request_digest {
                return Err(Error::Denied);
            }
            let old: Option<String> = tx
                .query_row(
                    "SELECT body FROM work_browser_receipts WHERE role=?1 AND request=?2",
                    params![role.as_str(), request],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(old) = old {
                if old != body {
                    return Err(Error::Conflict(0));
                }
                continue;
            }
            for operation in [&projection.open, &projection.keep] {
                let hash = digest(&serde_json::to_value(operation)?)?;
                tx.execute(
                    "INSERT OR IGNORE INTO work_browser_operations VALUES(?1,?2,?3,?4)",
                    params![executor.target, operation.action_id, request, hash],
                )?;
                let owner: (String,String) = tx.query_row(
                    "SELECT request,digest FROM work_browser_operations WHERE consumer=?1 AND action=?2",
                    params![executor.target,operation.action_id], |r| Ok((r.get(0)?,r.get(1)?)))?;
                if owner != (request.to_owned(), hash) {
                    return Err(Error::Conflict(0));
                }
            }
            tx.execute(
                "INSERT INTO work_browser_receipts VALUES(?1,?2,?3,?4)",
                params![role.as_str(), request, item.digest, body],
            )?;
            audit(
                &tx,
                json!({"method":"work_browser.joined","request":request,
                "outcome":if item.cancel || item.terminal.is_some() {"audit_only"} else {"retained"}}),
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "browser_remote_tests.rs"]
mod tests;
