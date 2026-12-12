//! Pure helpers for the adapter custody Store (split out for the LOC ratchet).
use super::*;

pub(super) fn valid_value(rule: &str, v: &Value) -> bool {
    encode(v).is_ok_and(|b| {
        coglet_types_current::decode_profile(&b)
            .is_ok_and(|d| coglet_types_current::validate(rule, &d).is_ok())
    })
}
pub(super) fn i64_of(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| Error::Invalid)
}
pub(super) fn role_of(s: &str) -> Result<WorkRole> {
    match s {
        "origin" => Ok(WorkRole::Origin),
        "executor" => Ok(WorkRole::Executor),
        _ => Err(Error::Encoding(serde::de::Error::custom("role"))),
    }
}
pub(super) fn permitted(role: WorkRole, capability: &str) -> bool {
    match role {
        WorkRole::Origin => matches!(capability, CAP_REQUEST | CAP_CANCEL),
        WorkRole::Executor => capability == "intent.complete",
    }
}

/// Semantic refusals become durable terminal rejections. Everything else
/// (storage, audit, encoding, capacity, split authority) rolls the transaction
/// back and records nothing, so the identical retry can repair it.
pub(super) fn refusal(e: &Error) -> Option<(&'static str, &'static str)> {
    use coglet_proto::authority::AuthorityError as A;
    Some(match e {
        Error::Denied | Error::Authority(A::PermissionDenied) => ("permission_denied", "refused"),
        Error::Unauthenticated | Error::Authority(A::Unauthenticated) => {
            ("unauthenticated", "refused")
        }
        Error::Invalid | Error::Authority(A::InvalidArgument) => ("invalid_argument", "refused"),
        Error::Conflict(_) => ("conflict", "refused"),
        Error::DeadlineExceeded => ("deadline_exceeded", "refused"),
        Error::UnsupportedVersion => ("unsupported_version", "refused"),
        _ => return None,
    })
}

impl Store {
    /// Read-only precheck of the whole `act` envelope and the window the ordinary
    /// adapter will enforce (schema, action-id collision, epoch, deadline), so
    /// callers refuse before retaining any dependent evidence.
    pub(in crate::work_router) fn work_adapter_precheck(
        &self,
        surface: &str,
        act: &Value,
        adapter_us: u64,
    ) -> Result<()> {
        let e = super::parse_envelope(surface, act)?;
        {
            let tx = self.db.unchecked_transaction()?;
            if let Some(row) = super::load_row(&tx, &e.coglet, &e.id)?
                && row.digest != e.digest
            {
                return Err(Error::Conflict(0));
            }
        }
        self.work_adapter_precheck_window(surface, e.grant_epoch, e.deadline, adapter_us)
    }

    /// The outcome sequence already reserved for an accepted action, if any.
    pub(in crate::work_router) fn work_adapter_outcome_seq(
        &self,
        surface: &str,
        id: &str,
    ) -> Result<Option<u64>> {
        self.db
            .query_row(
                "SELECT seq FROM work_adapter_outcomes WHERE id=?2 AND surface=?1",
                params![surface, id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(|n| u64::try_from(n).map_err(|_| Error::Full))
            .transpose()
    }

    fn work_adapter_precheck_window(
        &self,
        surface: &str,
        grant_epoch: u64,
        deadline: u64,
        adapter_us: u64,
    ) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let pin = load_epoch(&tx, surface, grant_epoch)?.ok_or(Error::Denied)?;
        if adapter_us >= pin.expires_us {
            return Err(Error::Denied);
        }
        if deadline <= adapter_us {
            return Err(Error::DeadlineExceeded);
        }
        if deadline - adapter_us > MAX_ACTION_AHEAD_US {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
