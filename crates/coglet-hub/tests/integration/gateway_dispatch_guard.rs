//! Component proof for the provider dispatch seam, NOT configured-host qualification.
use coglet_llm::{
    Call,
    http::{Api, HttpConfig},
    runtime_authority::{RuntimeAuthority, RuntimePins},
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use iroh::SecretKey;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::sync_channel,
    },
    time::Duration,
};

fn authority(root: &std::path::Path) -> (RuntimeAuthority, Authority, Scope, String) {
    authority_methods(root, &["hub.inbox"], None)
}

fn authority_methods(
    root: &std::path::Path,
    methods: &[&str],
    missing_scope: Option<&str>,
) -> (RuntimeAuthority, Authority, Scope, String) {
    let hub = SecretKey::generate().public();
    let device = SecretKey::generate().public();
    let key = SecretKey::generate();
    let coglet = format!("coglet:{}", key.public());
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: Some("ab".repeat(16)),
    };
    let a = Authority::open(root.join("authority.db")).unwrap();
    a.open_window(Duration::from_secs(60)).unwrap();
    let grant = Grant {
        method: "hub.inbox".into(),
        target: Some(coglet.clone()),
        expires: 1000,
        generation: 1,
    };
    let grants: Vec<_> = methods
        .iter()
        .map(|method| Grant {
            method: (*method).into(),
            ..grant.clone()
        })
        .collect();
    let invite = a
        .issue_invite(hub, Duration::from_secs(60), grants.clone())
        .unwrap();
    a.enroll(hub, Some(&invite)).unwrap();
    for grant in grants {
        if Some(grant.method.as_str()) != missing_scope {
            a.provision_scope(hub, &scope, &grant).unwrap();
        }
    }
    let statement = json!({"purpose":"delegation","coglet":coglet,"hub":hub.to_string(),"device":device.to_string(),"generation":1,"expires":1000,"methods":methods});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    let signed = json!({"signature":hex::encode(signature.to_bytes()),"signer":key.public().to_string(),"statement":statement});
    a.accept_delegation(hub, device, &coglet, &signed, || Some(100))
        .unwrap();
    let current = RuntimeAuthority::new(
        a.clone(),
        RuntimePins {
            hub: hub.to_string(),
            device: device.to_string(),
            coglet: coglet.clone(),
            scope: scope.clone(),
            grant_generation: 1,
            delegation_generation: 1,
        },
        json!({"coglet":coglet,"operations":["llm.complete"]}),
        Arc::new(|| Some(100)),
    )
    .unwrap();
    current.authorize(&coglet).unwrap();
    (current, a, scope, coglet)
}

fn dispatch(mode: u8) {
    dispatch_methods(mode, false);
}
fn dispatch_methods(mode: u8, confirmation: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (authority, _, scope, coglet) = if confirmation {
        authority_methods(
            dir.path(),
            &["hub.inbox", "hub.receipt", "manage.read"],
            None,
        )
    } else {
        authority(dir.path())
    };
    let authority = if confirmation {
        authority.requiring_confirmation()
    } else {
        authority
    };
    // Independent SQLite connection commits while the live guard is blocked.
    let independent = Authority::open(dir.path().join("authority.db")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/complete", listener.local_addr().unwrap());
    let live = Arc::new(AtomicBool::new(true));
    let fence = live.clone();
    let (entered, waiting) = sync_channel(0);
    let (release, released) = sync_channel(0);
    let (guard_entered, guard_waiting) = sync_channel(0);
    let (guard_release, guard_released) = sync_channel(0);
    let receiver_target = coglet.clone();
    let worker = std::thread::spawn(move || {
        let mut pool = authority
            .pool(
                HttpConfig {
                    api: Api::OpenAi,
                    endpoint,
                    model: "synthetic".into(),
                    secret_name: "synthetic".into(),
                    max_output_tokens: 10,
                    max_prompt_bytes: 100,
                    input_micro_per_token: 1,
                    output_micro_per_token: 2,
                    timeout: Duration::from_secs(3),
                    chat: Default::default(),
                },
                move |_: &str| {
                    if mode == 1 || mode == 3 {
                        entered.send(()).unwrap();
                        released.recv_timeout(Duration::from_secs(10)).unwrap();
                    }
                    Ok(format!("synthetic-{}", SecretKey::generate().public()))
                },
                "pool".into(),
            )
            .unwrap();
        let call = Call {
            coglet,
            provider: "pool".into(),
            ceiling: pool.required_ceiling(),
            request: json!({"id":"11".repeat(16),"input":{"prompt":"synthetic"}}),
        };
        let mut checks = 0;
        pool.complete_checked(&call, || {
            checks += 1;
            if mode == 2 && checks == 2 {
                guard_entered.send(()).unwrap();
                guard_released
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            }
            if fence.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err("lost live transport".into())
            }
        })
    });
    if mode == 1 {
        waiting.recv_timeout(Duration::from_secs(10)).unwrap();
        live.store(false, Ordering::SeqCst);
        release.send(()).unwrap();
    }
    if mode == 3 {
        waiting.recv_timeout(Duration::from_secs(10)).unwrap();
        // Deliberate synthetic stored-authority mutation on an independent SQL
        // connection. provision_scope is insert-only, not a replacement API.
        let sql = rusqlite::Connection::open(dir.path().join("authority.db")).unwrap();
        assert_eq!(sql.execute(
            "UPDATE proto_scopes SET generation='2' WHERE actor=?1 AND ticket=?2 AND method='hub.receipt' AND target=?3",
            rusqlite::params![scope.actor, scope.ticket.as_deref().unwrap(), receiver_target],
        ).unwrap(), 1);
        release.send(()).unwrap();
    }
    if mode == 2 {
        guard_waiting.recv_timeout(Duration::from_secs(10)).unwrap();
        independent.end_ticket(&scope).unwrap();
        guard_release.send(()).unwrap();
    }
    if mode == 0 {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::yield_now()
                }
                Err(e) => panic!("no authorized positive control: {e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut raw = Vec::new();
        loop {
            let mut b = [0; 1024];
            let n = stream.read(&mut b).unwrap();
            assert!(n > 0);
            raw.extend_from_slice(&b[..n]);
            if let Some(pos) = raw.windows(4).position(|b| b == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&raw[..pos]).to_lowercase();
                let len: usize = headers
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("content-length: ")
                            .map(|s| s.parse().unwrap())
                    })
                    .unwrap();
                if raw.len() >= pos + 4 + len {
                    break;
                }
            }
        }
        let body = r#"{"choices":[{"message":{"content":"synthetic reply"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        assert!(worker.join().unwrap().is_ok());
    } else {
        assert_eq!(
            worker.join().unwrap().err().as_deref(),
            Some("permission_denied")
        );
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "denied call must not open HTTP; positive must not retry"
    );
}
#[test]
fn live_guard_rechecked_after_blocked_secret_before_http() {
    dispatch(1);
}
#[test]
fn sql_authority_rechecked_after_blocked_live_guard_before_http() {
    dispatch(2);
}
#[test]
fn live_guard_and_sql_authority_allow_real_tcp_positive() {
    dispatch(0);
}

#[test]
fn confirmation_authority_requires_receipt_and_read_before_secret_or_http() {
    for missing in ["hub.receipt", "manage.read"] {
        let dir = tempfile::tempdir().unwrap();
        let (current, _, _, coglet) = authority_methods(
            dir.path(),
            &["hub.inbox", "hub.receipt", "manage.read"],
            Some(missing),
        );
        let current = current.requiring_confirmation();
        let secrets = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = secrets.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut pool = current
            .pool(
                HttpConfig {
                    api: Api::OpenAi,
                    endpoint: format!("http://{}/complete", listener.local_addr().unwrap()),
                    model: "synthetic".into(),
                    secret_name: "synthetic".into(),
                    max_output_tokens: 10,
                    max_prompt_bytes: 100,
                    input_micro_per_token: 1,
                    output_micro_per_token: 2,
                    timeout: Duration::from_secs(3),
                    chat: Default::default(),
                },
                move |_: &str| {
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok("synthetic-canary".into())
                },
                "pool".into(),
            )
            .unwrap();
        let call = Call {
            coglet,
            provider: "pool".into(),
            ceiling: pool.required_ceiling(),
            request: json!({"id":"11".repeat(16),"input":{"prompt":"synthetic"}}),
        };
        assert_eq!(
            pool.complete_checked(&call, || Ok(())).err().as_deref(),
            Some("permission_denied"),
            "missing {missing}"
        );
        assert_eq!(
            secrets.load(Ordering::SeqCst),
            0,
            "missing {missing} must refuse before secret access"
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn confirmation_authority_real_tcp_and_post_wait_controls() {
    for mode in [0, 1, 2, 3] {
        dispatch_methods(mode, true);
    }
}

#[test]
fn worker_acquisition_allows_chat_only_grant_while_refusing_llm_complete() {
    let dir = tempfile::tempdir().unwrap();
    let hub = SecretKey::generate().public();
    let device = SecretKey::generate().public();
    let key = SecretKey::generate();
    let coglet = format!("coglet:{}", key.public());
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: Some("cd".repeat(16)),
    };
    let methods = ["hub.inbox", "hub.receipt", "manage.read"];
    let a = Authority::open(dir.path().join("authority.db")).unwrap();
    a.open_window(Duration::from_secs(60)).unwrap();
    let grants: Vec<_> = methods
        .iter()
        .map(|method| Grant {
            method: (*method).into(),
            target: Some(coglet.clone()),
            expires: 1000,
            generation: 1,
        })
        .collect();
    let invite = a
        .issue_invite(hub, Duration::from_secs(60), grants.clone())
        .unwrap();
    a.enroll(hub, Some(&invite)).unwrap();
    for grant in grants {
        a.provision_scope(hub, &scope, &grant).unwrap();
    }
    let statement = json!({"purpose":"delegation","coglet":coglet,"hub":hub.to_string(),"device":device.to_string(),"generation":1,"expires":1000,"methods":methods});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    let signed = json!({"signature":hex::encode(signature.to_bytes()),"signer":key.public().to_string(),"statement":statement});
    a.accept_delegation(hub, device, &coglet, &signed, || Some(100))
        .unwrap();

    // Configure RuntimeAuthority identically to gateway_worker.rs with ONLY `llm.chat`.
    let chat_only = RuntimeAuthority::new(
        a,
        RuntimePins {
            hub: hub.to_string(),
            device: device.to_string(),
            coglet: coglet.clone(),
            scope,
            grant_generation: 1,
            delegation_generation: 1,
        },
        json!({"coglet": coglet, "operations": ["llm.chat"]}),
        Arc::new(|| Some(100)),
    )
    .unwrap()
    .requiring_confirmation();

    // Worker loop acquisition check succeeds with a chat-only grant.
    chat_only.authorize_worker(&coglet).unwrap();
    // Exact per-capability check allows llm.chat and refuses llm.complete.
    chat_only.authorize_capability(&coglet, "llm.chat").unwrap();
    assert_eq!(
        chat_only.authorize(&coglet).err().as_deref(),
        Some("permission_denied")
    );
    assert_eq!(
        chat_only
            .authorize_capability(&coglet, "llm.complete")
            .err()
            .as_deref(),
        Some("permission_denied")
    );
}
