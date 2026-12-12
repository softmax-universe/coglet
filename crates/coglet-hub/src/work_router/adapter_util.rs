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
