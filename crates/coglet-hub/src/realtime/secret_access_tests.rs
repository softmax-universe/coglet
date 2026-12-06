use super::*;
use std::sync::{
    TryLockError,
    atomic::{AtomicUsize, Ordering},
};

struct Store;
impl SecretStore for Store {
    fn get(&mut self, _: &str) -> coglet_llm::Result<String> {
        panic!("refusing guard must prevent actual secret lookup")
    }
}
struct Order<'a> {
    minter: &'a LlmRealtimeMinter<Store>,
    entries: AtomicUsize,
}
impl SecretAccess for Order<'_> {
    fn with_secret(
        &self,
        _: &mut dyn FnMut(u64) -> Result<(), MintError>,
    ) -> Result<u64, MintError> {
        assert!(
            matches!(
                self.minter.routes["openai_realtime"].try_lock(),
                Err(TryLockError::WouldBlock)
            ),
            "fresh authorization must follow actual route mutex acquisition"
        );
        self.entries.fetch_add(1, Ordering::SeqCst);
        Err(MintError::PermissionDenied)
    }
}
#[test]
fn actual_route_mutex_precedes_original_authority_guard() {
    let minter = LlmRealtimeMinter::new(
        vec![RealtimeTokenConfig {
            provider: RealtimeProvider::OpenAiRealtime,
            endpoint: "http://127.0.0.1:1/mint".into(),
            model: "test".into(),
            voice: None,
            secret_name: "test-only".into(),
            ttl: Duration::from_secs(60),
            timeout: Duration::from_secs(1),
        }],
        || Ok(Store),
    )
    .unwrap();
    let guard = Order {
        minter: &minter,
        entries: AtomicUsize::new(0),
    };
    assert_eq!(
        minter.mint_guarded("openai_realtime", &guard),
        Err(MintError::PermissionDenied)
    );
    assert_eq!(guard.entries.load(Ordering::SeqCst), 1);
}

struct Legacy(AtomicUsize);
impl RealtimeMinter for Legacy {
    fn has_route(&self, _: &str) -> bool {
        true
    }
    fn mint(&self, _: &str, now: u64) -> Result<Value, MintError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(serde_json::json!({"sample": now}))
    }
}
struct Guard(bool);
impl SecretAccess for Guard {
    fn with_secret(
        &self,
        access: &mut dyn FnMut(u64) -> Result<(), MintError>,
    ) -> Result<u64, MintError> {
        if !self.0 {
            return Err(MintError::PermissionDenied);
        }
        access(42)?;
        Ok(43)
    }
}
#[test]
fn legacy_minter_default_is_guarded_without_changing_old_api() {
    let legacy = Legacy(AtomicUsize::new(0));
    assert_eq!(
        legacy.mint_guarded("test", &Guard(false)),
        Err(MintError::PermissionDenied)
    );
    assert_eq!(legacy.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        legacy.mint_guarded("test", &Guard(true)).unwrap()["sample"],
        42
    );
    assert_eq!(legacy.0.load(Ordering::SeqCst), 1);
    assert_eq!(legacy.mint("test", 7).unwrap()["sample"], 7);
}
