//! Which guests may run here. A page of an extension names those in its package, because
//! the Chrome Web Store does not let an extension run code that a server sends.
use crate::Result;
use coglet_runtime::digest;
use std::cell::OnceCell;

/// How the refusal of other code begins. Cogora makes an error code of it.
pub const NOT_PACKAGED: &str = "not_packaged:";

thread_local! {
    /// Unset, everything may run.
    static ONLY: OnceCell<Vec<Vec<u8>>> = const { OnceCell::new() };
}

/// From now on only `guests` may run. This can be said once, so nothing can add to it.
pub fn only(guests: Vec<Vec<u8>>) -> Result<()> {
    ONLY.with(|only| only.set(guests))
        .map_err(|_| "conflict: what may run here is settled".into())
}

/// Refuses `code` unless it is, byte for byte, one of those that may run.
pub fn check(code: &[u8]) -> Result<()> {
    ONLY.with(|only| match only.get() {
        Some(guests) if !guests.iter().any(|guest| guest == code) => Err(format!(
            "{NOT_PACKAGED} this extension does not have the code sha256:{}",
            digest(code)
        )),
        _ => Ok(()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_bytes_run_once_that_is_settled() {
        assert!(check(b"anything").is_ok());
        only(vec![b"one".to_vec(), b"two".to_vec()]).unwrap();
        assert!(check(b"two").is_ok());
        let why = check(b"twO").unwrap_err();
        assert!(why.starts_with("not_packaged: ") && why.ends_with(&digest(b"twO")));
        assert!(only(vec![b"twO".to_vec()]).is_err());
        assert!(check(b"twO").is_err());
    }

    #[test]
    fn with_an_empty_list_nothing_runs() {
        only(vec![]).unwrap();
        assert!(check(b"").is_err());
    }
}
