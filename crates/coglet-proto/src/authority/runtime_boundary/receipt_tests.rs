use super::*;
use std::cell::Cell;

struct ReceiptFixture {
    authority: Authority,
    hub: EndpointId,
    device: EndpointId,
    coglet: String,
    scope: Scope,
    original: Grant,
    receipt: Grant,
}
impl ReceiptFixture {
    fn new(path: impl AsRef<Path>, expiry: [u64; 5]) -> Self {
        let authority = Authority::open(path).unwrap();
        let owner = SecretKey::from_bytes(&[81; 32]);
        let hub = SecretKey::from_bytes(&[82; 32]).public();
        let device = SecretKey::from_bytes(&[83; 32]).public();
        let coglet = format!("coglet:{}", owner.public());
        let scope = Scope {
            actor: format!("hub:{hub}"),
            ticket: Some("aa".repeat(16)),
        };
        let original = Grant {
            method: "manage.step".into(),
            target: Some(coglet.clone()),
            expires: expiry[0],
            generation: 7,
        };
        let receipt = Grant {
            method: "hub.receipt".into(),
            target: Some(coglet.clone()),
            expires: expiry[2],
            generation: 9,
        };
        authority
            .open_window(std::time::Duration::from_secs(60))
            .unwrap();
        let invite = authority
            .issue_invite(
                hub,
                std::time::Duration::from_secs(60),
                vec![original.clone(), receipt.clone()],
            )
            .unwrap();
        authority.enroll(hub, Some(&invite)).unwrap();
        let mut grant = original.clone();
        grant.expires = expiry[1];
        authority.provision_scope(hub, &scope, &grant).unwrap();
        let mut grant = receipt.clone();
        grant.expires = expiry[3];
        authority.provision_scope(hub, &scope, &grant).unwrap();
        let statement = serde_json::json!({"purpose":"delegation", "hub":hub.to_string(), "device":device.to_string(),
            "coglet":coglet,"generation":13,"expires":expiry[4],"methods":["manage.step","hub.receipt"]});
        let signed = serde_json::json!({"statement":statement,"signer":owner.public().to_string(),
            "signature":hex::encode(owner.sign(&crate::signing::preimage("delegation", &statement).unwrap()).to_bytes())});
        authority
            .accept_delegation(hub, device, &coglet, &signed, || Some(1))
            .unwrap();
        Self {
            authority,
            hub,
            device,
            coglet,
            scope,
            original,
            receipt,
        }
    }
    fn boundary<T>(
        &self,
        clock: impl Fn() -> Option<u64>,
        apply: impl FnOnce(
            &Value,
            &dyn Fn() -> std::result::Result<u64, String>,
        ) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        self.authority.runtime_boundary_receipt(
            self.hub,
            self.device,
            &self.coglet,
            &self.scope,
            &self.original,
            &self.receipt,
            13,
            clock,
            apply,
        )
    }
}

#[test]
fn receipt_joint_grants_each_expiry_is_rechecked_before_effect() {
    for window in 0..5 {
        let mut expiry = [1000; 5];
        expiry[window] = 100;
        let f = ReceiptFixture::new(":memory:", expiry);
        for expires_at_sample in 1..=3 {
            let samples = Cell::new(0);
            let effect = Cell::new(false);
            let result = f.boundary(
                || {
                    samples.set(samples.get() + 1);
                    Some(if samples.get() >= expires_at_sample {
                        100
                    } else {
                        99
                    })
                },
                |_, recheck| {
                    recheck()?;
                    effect.set(true);
                    Ok(())
                },
            );
            assert_eq!(
                result.unwrap_err(),
                "permission_denied",
                "window {window}, sample {expires_at_sample}"
            );
            assert!(!effect.get());
        }
        assert_eq!(
            f.boundary(|| Some(99), |_, check| check().map(|_| ())),
            Ok(())
        );
    }
}

#[test]
fn receipt_joint_grants_hold_independent_writer_through_poll_callback() {
    for method in ["manage.step", "hub.receipt"] {
        let path = std::env::temp_dir().join(format!(
            "receipt-joint-{}-{method}.sqlite",
            std::process::id()
        ));
        assert!(!path.exists());
        let f = ReceiptFixture::new(&path, [1000; 5]);
        assert_eq!(
            f.boundary(
                || Some(10),
                |_, recheck| {
                    recheck()?;
                    let independent = rusqlite::Connection::open(&path).unwrap();
                    crate::sqlite::busy_timeout(&independent, std::time::Duration::ZERO).unwrap();
                    assert!(
                        independent.execute_batch("BEGIN IMMEDIATE").is_err(),
                        "neither grant can be revoked during actual poll callback"
                    );
                    Ok(())
                }
            ),
            Ok(())
        );
        let mut db = rusqlite::Connection::open(&path).unwrap();
        let tx = db.transaction().unwrap();
        Authority::revoke_grant_in(&tx, f.hub, method, Some(&f.coglet), 10).unwrap();
        tx.commit().unwrap();
        let invoked = Cell::new(false);
        assert_eq!(
            f.boundary(
                || Some(10),
                |_, _| {
                    invoked.set(true);
                    Ok(())
                }
            )
            .unwrap_err(),
            "permission_denied"
        );
        assert!(!invoked.get());
        drop((db, f));
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn provision_receipt_needs_the_connection_grant_and_the_target_receipt_grant() {
    let f = ReceiptFixture::new(":memory:", [1000; 5]);
    let boundary = |minimum, now: u64| {
        f.authority.runtime_boundary_provision_receipt(
            f.hub,
            f.device,
            &f.coglet,
            &f.scope,
            &f.receipt,
            minimum,
            13,
            || Some(now),
            |_, recheck| recheck().map(|_| ()),
        )
    };
    let denied = Err("permission_denied".to_owned());
    // The target `hub.receipt` grant alone discloses nothing.
    assert_eq!(boundary(2, 10), denied);
    let provision = Grant {
        method: crate::provision::METHOD.into(),
        target: None,
        expires: 100,
        generation: 2,
    };
    f.authority
        .open_window(std::time::Duration::from_secs(60))
        .unwrap();
    let invite = f
        .authority
        .issue_invite(
            f.hub,
            std::time::Duration::from_secs(60),
            vec![provision.clone(), f.receipt.clone()],
        )
        .unwrap();
    f.authority.enroll(f.hub, Some(&invite)).unwrap();
    f.authority
        .provision_scope(f.hub, &f.scope, &provision)
        .unwrap();
    f.authority
        .provision_scope(f.hub, &f.scope, &f.receipt)
        .unwrap();
    assert_eq!(boundary(2, 10), Ok(()));
    assert_eq!(boundary(3, 10), denied);
    assert_eq!(boundary(2, 100), denied);
}
