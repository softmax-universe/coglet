use coglet_proto::authority::{Authority, Grant, Scope};
use iroh::SecretKey;
use std::{cell::Cell, time::Duration};

#[test]
fn terminal_cleanup_selects_cancel_only_for_the_exact_durably_ended_ticket() {
    let path = std::env::temp_dir().join(format!(
        "coglet-ticket-cleanup-{}.sqlite",
        SecretKey::generate().public()
    ));
    let authority = Authority::open(&path).unwrap();
    let peer = SecretKey::generate().public();
    let target = format!("coglet:{}", SecretKey::generate().public());
    let actor = format!("coglet:{}", SecretKey::generate().public());
    let grant = Grant {
        method: "manage.write".into(),
        target: Some(target),
        expires: 1000,
        generation: 1,
    };
    authority.open_window(Duration::from_secs(30)).unwrap();
    let secret = authority
        .issue_invite(peer, Duration::from_secs(30), vec![grant.clone()])
        .unwrap();
    authority.enroll(peer, Some(&secret)).unwrap();
    let scoped = Scope {
        actor: actor.clone(),
        ticket: Some("ab".repeat(16)),
    };
    let other_ticket = Scope {
        actor: actor.clone(),
        ticket: Some("cd".repeat(16)),
    };
    let no_ticket = Scope {
        actor: actor.clone(),
        ticket: None,
    };
    authority.provision_scope(peer, &scoped, &grant).unwrap();
    let run = |scope: &Scope| {
        let ended = Cell::new(false);
        authority
            .ticket_terminal_cleanup(
                scope,
                || {
                    ended.set(true);
                    Ok(())
                },
                || Ok(()),
            )
            .unwrap();
        ended.get()
    };
    // Live ticket and non-ticket scope: ordinary denial path, never cancel.
    assert!(!run(&scoped));
    authority.end_ticket(&scoped).unwrap();
    assert!(run(&scoped));
    // The tombstone is exact: another ticket, the ticketless scope and another
    // actor do not inherit it, and it survives reopening the store.
    assert!(!run(&other_ticket));
    assert!(!run(&no_ticket));
    assert!(!run(&Scope {
        actor: format!("coglet:{}", SecretKey::generate().public()),
        ticket: scoped.ticket.clone(),
    }));
    drop(authority);
    let authority = Authority::open(&path).unwrap();
    let ended = Cell::new(false);
    authority
        .ticket_terminal_cleanup(
            &scoped,
            || {
                ended.set(true);
                Ok(())
            },
            || Ok(()),
        )
        .unwrap();
    assert!(ended.get());
    // Cleanup never grants authority: the ended scope still cannot be reprovisioned.
    assert!(authority.provision_scope(peer, &scoped, &grant).is_err());
    // Callback errors pass through unchanged.
    assert_eq!(
        authority
            .ticket_terminal_cleanup::<()>(&scoped, || Err("conflict".into()), || Ok(()))
            .unwrap_err(),
        "conflict"
    );
}
