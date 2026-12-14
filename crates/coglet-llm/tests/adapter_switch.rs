use coglet_llm::adapter_switch::{Allowlist, Bundle, MockRoute, MockSession, signing_bytes};
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

fn key() -> SigningKey {
    SigningKey::from_bytes(&[31; 32])
}
fn bundle(id: &str, bytes: &[u8]) -> Bundle {
    let sha256 = Sha256::digest(bytes).into();
    Bundle {
        id: id.into(),
        bytes: bytes.into(),
        sha256,
        signature: key().sign(&signing_bytes(id, &sha256)).to_bytes(),
    }
}
fn approved() -> Allowlist {
    Allowlist::verify(
        key().verifying_key().to_bytes(),
        vec![
            bundle("math", b"math weights"),
            bundle("code", b"code weights"),
        ],
    )
    .unwrap()
}
fn route(hot_swap: bool) -> MockRoute {
    MockRoute {
        base_model: "base".into(),
        hot_swap,
        switch_latency_ms: 7,
    }
}
struct Journal(PathBuf);
impl Journal {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "adapter-switch-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn db(&self) -> PathBuf {
        self.0.join("switch.sqlite")
    }
}
impl Drop for Journal {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn approved_switches_are_journaled_and_replayed_after_restart() {
    let journal = Journal::new();
    let mut session = MockSession::open(journal.db(), approved(), route(true)).unwrap();
    assert_eq!(session.infer("question").unwrap().adapter_sha, None);
    let first = session
        .switch_adapter(&["lora.switch:math"], 3, "math")
        .unwrap();
    assert_eq!(
        first.adapter_sha,
        <[u8; 32]>::from(Sha256::digest(b"math weights"))
    );
    assert_eq!(first.latency_ms, 7);
    assert_eq!(first.step_id, 3);
    assert!(!first.fallback);
    assert_eq!(
        session.infer("question").unwrap().adapter_sha,
        Some(first.adapter_sha)
    );
    let second = session
        .switch_adapter(&["lora.switch:code"], 9, "code")
        .unwrap();
    let inference = session.infer("write code").unwrap();
    let records = session.replay().unwrap();
    assert_eq!(records, vec![first, second.clone()]);
    drop(session);
    let mut reopened = MockSession::open(journal.db(), approved(), route(true)).unwrap();
    assert_eq!(reopened.replay().unwrap(), records);
    assert_eq!(reopened.infer("write code").unwrap(), inference);
    assert_eq!(
        reopened
            .switch_adapter(&["lora.switch:code"], 9, "code")
            .unwrap(),
        second
    );
    assert_eq!(reopened.replay().unwrap(), records);
}

#[test]
fn fallback_keeps_base_prompt_and_still_checks_authorization() {
    let mut session = MockSession::open(":memory:", approved(), route(false)).unwrap();
    let base = session.infer("unchanged prompt").unwrap();
    let record = session
        .switch_adapter(&["lora.switch:math"], 1, "math")
        .unwrap();
    assert!(record.fallback);
    assert_eq!(record.latency_ms, 0);
    assert_eq!(session.infer("unchanged prompt").unwrap(), base);
    assert!(
        session
            .switch_adapter(&["lora.switch:unknown"], 2, "unknown")
            .is_err()
    );
    assert!(session.switch_adapter(&[], 2, "code").is_err());
    assert_eq!(session.replay().unwrap(), vec![record]);
}

#[test]
fn unapproved_ids_and_nonexact_grants_have_no_effect() {
    let mut session = MockSession::open(":memory:", approved(), route(true)).unwrap();
    for grants in [
        vec![],
        vec!["lora.switch:*"],
        vec!["lora.switch:mat"],
        vec!["llm.complete"],
    ] {
        assert!(session.switch_adapter(&grants, 1, "math").is_err());
    }
    for id in ["unknown", "../math", "", "math:evil"] {
        assert!(
            session
                .switch_adapter(&[&format!("lora.switch:{id}")], 1, id)
                .is_err()
        );
    }
    assert!(session.replay().unwrap().is_empty());
    assert_eq!(session.infer("base").unwrap().adapter_sha, None);
}

#[test]
fn bundle_verification_rejects_tampering_wrong_signer_and_duplicate_ids() {
    let verify = |b| Allowlist::verify(key().verifying_key().to_bytes(), b);
    let mut changed = bundle("math", b"weights");
    changed.bytes.push(0);
    assert!(verify(vec![changed]).is_err());
    let mut changed = bundle("math", b"weights");
    changed.sha256 = Sha256::digest(b"replacement").into();
    changed.bytes = b"replacement".into();
    assert!(verify(vec![changed]).is_err());
    let mut renamed = bundle("math", b"weights");
    renamed.id = "code".into();
    assert!(verify(vec![renamed]).is_err());
    let mut unsigned = bundle("math", b"weights");
    unsigned.signature = [0; 64];
    assert!(verify(vec![unsigned]).is_err());
    assert!(
        Allowlist::verify(
            SigningKey::from_bytes(&[32; 32]).verifying_key().to_bytes(),
            vec![bundle("math", b"weights")]
        )
        .is_err()
    );
    assert!(verify(vec![bundle("math", b"weights"), bundle("math", b"weights")]).is_err());
}

#[test]
fn conflicting_and_old_steps_do_not_change_selection() {
    let mut session = MockSession::open(":memory:", approved(), route(true)).unwrap();
    let record = session
        .switch_adapter(&["lora.switch:math"], 5, "math")
        .unwrap();
    assert!(
        session
            .switch_adapter(&["lora.switch:code"], 5, "code")
            .is_err()
    );
    assert!(
        session
            .switch_adapter(&["lora.switch:code"], 4, "code")
            .is_err()
    );
    assert!(
        session
            .switch_adapter(&["lora.switch:math"], u64::MAX, "math")
            .is_err()
    );
    // Idempotent receipt lookup still requires current authorization.
    assert!(session.switch_adapter(&[], 5, "math").is_err());
    assert_eq!(session.replay().unwrap(), vec![record]);
}

#[test]
fn failed_journal_write_leaves_no_unrecorded_switch() {
    let journal = Journal::new();
    let mut session = MockSession::open(journal.db(), approved(), route(true)).unwrap();
    session
        .switch_adapter(&["lora.switch:math"], 1, "math")
        .unwrap();
    let before = session.infer("prompt").unwrap();
    let conn = rusqlite::Connection::open(journal.db()).unwrap();
    conn.execute_batch("CREATE TRIGGER fail_switch BEFORE INSERT ON adapter_switches BEGIN SELECT RAISE(ABORT,'disk failure'); END;").unwrap();
    assert!(
        session
            .switch_adapter(&["lora.switch:code"], 2, "code")
            .is_err()
    );
    assert_eq!(session.infer("prompt").unwrap(), before);
    assert_eq!(session.replay().unwrap().len(), 1);
    conn.execute_batch("DROP TRIGGER fail_switch; CREATE TRIGGER ignore_switch BEFORE INSERT ON adapter_switches BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    assert!(
        session
            .switch_adapter(&["lora.switch:code"], 2, "code")
            .is_err()
    );
    assert_eq!(session.infer("prompt").unwrap(), before);
}

#[test]
fn replay_refuses_changed_policy_and_corrupt_records() {
    let journal = Journal::new();
    let mut session = MockSession::open(journal.db(), approved(), route(true)).unwrap();
    session
        .switch_adapter(&["lora.switch:math"], 1, "math")
        .unwrap();
    drop(session);
    assert!(MockSession::open(journal.db(), approved(), route(false)).is_err());
    let mut changed_route = route(true);
    changed_route.base_model = "other".into();
    assert!(MockSession::open(journal.db(), approved(), changed_route).is_err());
    let replacement = Allowlist::verify(
        key().verifying_key().to_bytes(),
        vec![bundle("math", b"new weights")],
    )
    .unwrap();
    assert!(MockSession::open(journal.db(), replacement, route(true)).is_err());
    let conn = rusqlite::Connection::open(journal.db()).unwrap();
    for sql in [
        "UPDATE adapter_switches SET adapter_sha=x'00'",
        "UPDATE adapter_switches SET adapter_id='unknown'",
        "UPDATE adapter_switches SET latency_ms=8",
        "UPDATE adapter_switches SET fallback=2",
    ] {
        conn.execute_batch("SAVEPOINT corrupt").unwrap();
        conn.execute_batch(sql).unwrap();
        // Replay on this connection is tested after committed corruption below;
        // all corruption variants must be independently visible to reopening.
        conn.execute_batch("RELEASE corrupt").unwrap();
        assert!(MockSession::open(journal.db(), approved(), route(true)).is_err());
        conn.execute(
            "UPDATE adapter_switches SET adapter_id='math',adapter_sha=?,latency_ms=7,fallback=0",
            [Sha256::digest(b"math weights").as_slice()],
        )
        .unwrap();
    }
}

#[test]
fn independent_openers_observe_only_committed_latest_switch() {
    let journal = Journal::new();
    let mut first = MockSession::open(journal.db(), approved(), route(true)).unwrap();
    let mut second = MockSession::open(journal.db(), approved(), route(true)).unwrap();
    let a = first
        .switch_adapter(&["lora.switch:math"], 1, "math")
        .unwrap();
    assert_eq!(second.infer("p").unwrap().adapter_sha, Some(a.adapter_sha));
    let b = second
        .switch_adapter(&["lora.switch:code"], 2, "code")
        .unwrap();
    assert_eq!(first.infer("p").unwrap().adapter_sha, Some(b.adapter_sha));
    assert_eq!(first.replay().unwrap(), second.replay().unwrap());
}
