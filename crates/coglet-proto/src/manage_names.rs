//! Dated name-only aliases. This is not protocol downgrade or a grant.
//! Signed delegation bytes must be verified before applying this to their grants.
pub const ALIAS_CUTOFF_UNIX_SECONDS: u64 = 1803513600;

#[derive(Debug, thiserror::Error)]
#[error("management alias expired or trusted time unavailable")]
pub struct AliasRefused;

pub fn canonical_method(method: &str, now: Option<u64>) -> Result<&str, AliasRefused> {
    let canonical = match method {
        "debug.read" => "manage.read",
        "debug.write" => "manage.write",
        "debug.pause" => "manage.pause",
        "debug.step" => "manage.step",
        _ => return Ok(method),
    };
    if now.is_some_and(|now| now < ALIAS_CUTOFF_UNIX_SECONDS) {
        Ok(canonical)
    } else {
        Err(AliasRefused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aliases_are_name_only_and_cutoff_is_exclusive() {
        for (old, new) in [
            ("debug.read", "manage.read"),
            ("debug.write", "manage.write"),
            ("debug.pause", "manage.pause"),
            ("debug.step", "manage.step"),
        ] {
            assert_eq!(
                canonical_method(old, Some(ALIAS_CUTOFF_UNIX_SECONDS - 1)).unwrap(),
                new
            );
            assert!(canonical_method(old, Some(ALIAS_CUTOFF_UNIX_SECONDS)).is_err());
            assert!(canonical_method(old, None).is_err());
            assert_eq!(canonical_method(new, None).unwrap(), new);
        }
        assert_eq!(
            canonical_method(
                crate::retired_method::RetiredMethod::CodePush.as_str(),
                None
            )
            .unwrap(),
            crate::retired_method::RetiredMethod::CodePush.as_str()
        );
    }
}
