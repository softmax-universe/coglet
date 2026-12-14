//! Real anonymous socket tests for private administrator framing/dispatch.
//! The apply closures are explicit transport probes, not fabricated supervisors,
//! enrollments, native effects or proof of an installed end-to-end execution.
use super::*;

fn channel() -> (Channel, UnixStream) {
    let (child, parent) = UnixStream::pair().unwrap();
    parent
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    (
        Channel::new(child, Instant::now() + Duration::from_secs(2)).unwrap(),
        parent,
    )
}
fn reply(parent: &mut UnixStream) -> Value {
    let mut bytes = Vec::new();
    loop {
        let mut byte = [0];
        parent.read_exact(&mut byte).unwrap();
        if byte[0] == b'\n' {
            break;
        }
        bytes.push(byte[0]);
    }
    serde_json::from_slice(&bytes).unwrap()
}
#[test]
fn closed_request_id_only_parser_refuses_payloads_duplicates_arrays_and_aliases() {
    assert!(Request::parse(br#"{"op":"pending"}"#).is_ok());
    for op in ["execution", "disclosure"] {
        for allow in [true, false] {
            let v = json!({"op":op,"request":"a".repeat(32),"allow":allow});
            assert!(Request::parse(&serde_json::to_vec(&v).unwrap()).is_ok());
        }
    }
    for input in [
        r#"[]"#,
        r#"["pending"]"#,
        r#"{"op":"pending","allow":true}"#,
        r#"{"op":"pending","op":"pending"}"#,
        r#"{"op":"execution","request":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","request":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","allow":true}"#,
        r#"{"op":"execution","request":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","allow":true,"allow":false}"#,
        r#"{"op":"approve_all"}"#,
    ] {
        assert!(Request::parse(input.as_bytes()).is_err(), "{input}");
    }
    for field in [
        "assignment",
        "destination",
        "url",
        "call",
        "clock",
        "pointer",
        "result",
        "actor",
    ] {
        let mut v = json!({"op":"execution","request":"a".repeat(32),"allow":true});
        v[field] = json!("PRIVATE_CANARY");
        assert!(Request::parse(&serde_json::to_vec(&v).unwrap()).is_err());
    }
    for id in [
        "A".repeat(32),
        "a".repeat(31),
        "a".repeat(33),
        "z".repeat(32),
    ] {
        let v = json!({"op":"disclosure","request":id,"allow":false});
        assert!(Request::parse(&serde_json::to_vec(&v).unwrap()).is_err());
    }
    for allow in [Value::Null, json!(1), json!("true")] {
        let v = json!({"op":"execution","request":"a".repeat(32),"allow":allow});
        assert!(Request::parse(&serde_json::to_vec(&v).unwrap()).is_err());
    }
    assert!(Request::parse(&vec![b' '; MAX_REQUEST + 1]).is_err());
}
#[test]
fn administrator_ack_is_actual_apply_return_not_queue_acceptance() {
    let (mut child, mut parent) = channel();
    parent.write_all(b"{\"op\":\"pending\"}\n").unwrap();
    let applied = std::cell::Cell::new(false);
    child
        .poll_apply(|request| {
            assert!(matches!(request, Request::Pending {}));
            // Before the synchronous apply returns there MUST be no ack.
            parent.set_nonblocking(true).unwrap();
            let mut byte = [0];
            assert_eq!(
                parent.read(&mut byte).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            parent.set_nonblocking(false).unwrap();
            applied.set(true);
            Ok(json!({"execution":[],"disclosure":[]}))
        })
        .unwrap();
    assert!(applied.get());
    assert_eq!(
        reply(&mut parent),
        json!({"ok":true,"result":{"execution":[],"disclosure":[]}})
    );
}
#[test]
fn mutation_then_apply_error_closes_without_any_definitive_ack() {
    let (mut child, mut parent) = channel();
    parent.write_all(b"{\"op\":\"execution\",\"request\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"allow\":true}\n").unwrap();
    let applied = std::cell::Cell::new(false);
    assert!(
        child
            .poll_apply(|_| {
                applied.set(true); // Successful mutation followed by failed currentness.
                Err("PRIVATE_CANARY: post-application uncertainty".into())
            })
            .is_err()
    );
    assert!(applied.get());
    let mut byte = [0];
    assert_eq!(parent.read(&mut byte).unwrap(), 0, "no false known refusal");
    assert!(
        child
            .poll_apply(|_| panic!("never retry possibly applied decision"))
            .is_err()
    );
}
#[test]
fn execution_and_disclosure_are_two_separate_explicit_dispatches() {
    let (mut child, mut parent) = channel();
    let mut decisions = Vec::new();
    for (op, allow) in [("execution", true), ("disclosure", false)] {
        let mut bytes =
            serde_json::to_vec(&json!({"op":op,"request":"a".repeat(32),"allow":allow})).unwrap();
        bytes.push(b'\n');
        parent.write_all(&bytes).unwrap();
        child
            .poll_apply(|r| {
                match r {
                    Request::Execution { request, allow } => {
                        decisions.push((request, false, allow))
                    }
                    Request::Disclosure { request, allow } => {
                        decisions.push((request, true, allow))
                    }
                    _ => panic!("decision only"),
                }
                Ok(Value::Null)
            })
            .unwrap();
        assert_eq!(reply(&mut parent), json!({"ok":true,"result":null}));
    }
    assert_eq!(
        decisions,
        vec![("a".repeat(32), false, true), ("a".repeat(32), true, false)]
    );
}
#[test]
fn finite_dispatch_never_drains_pipelined_decisions_in_one_tick() {
    let (mut child, mut parent) = channel();
    parent
        .write_all(b"{\"op\":\"pending\"}\n{\"op\":\"pending\"}\n")
        .unwrap();
    let mut calls = 0;
    child
        .poll_apply(|_| {
            calls += 1;
            Ok(Value::Null)
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(reply(&mut parent)["ok"], true);
    child
        .poll_apply(|_| {
            calls += 1;
            Ok(Value::Null)
        })
        .unwrap();
    assert_eq!(calls, 2);
    assert_eq!(reply(&mut parent)["ok"], true);
}
#[test]
fn partial_record_expiry_eof_and_malformed_input_permanently_close() {
    for mode in ["lifetime", "partial", "eof", "malformed", "oversize"] {
        let (mut child, mut parent) = channel();
        match mode {
            "lifetime" => child.until = Instant::now(),
            "partial" => {
                parent.write_all(b"{").unwrap();
                child
                    .poll_apply(|_| panic!("partial is not a request"))
                    .unwrap();
                child.record_until = Some(Instant::now());
                parent.write_all(b"\"op\":\"pending\"}\n").unwrap();
            }
            "eof" => parent.shutdown(std::net::Shutdown::Write).unwrap(),
            "malformed" => parent.write_all(b"{\"op\":\"approve_all\"}\n").unwrap(),
            "oversize" => parent.write_all(&vec![b' '; MAX_REQUEST + 1]).unwrap(),
            _ => unreachable!(),
        }
        assert!(
            child
                .poll_apply(|_| panic!("closed input must never apply"))
                .is_err(),
            "{mode}"
        );
        child.until = Instant::now() + Duration::from_secs(1);
        child.record_until = None;
        assert!(child.poll_apply(|_| panic!("cannot reopen")).is_err());
    }
}
#[test]
fn idle_channel_and_output_backpressure_never_autoapprove_or_reapply() {
    let (mut child, mut parent) = channel();
    child.poll_apply(|_| panic!("idle is not consent")).unwrap();
    // Fill the actual nonblocking socket's output, then submit a real record.
    let block = [b'x'; 4096];
    loop {
        match child.socket.write(&block) {
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            other => panic!("fill: {other:?}"),
        }
    }
    parent.write_all(b"{\"op\":\"pending\"}\n").unwrap();
    let mut calls = 0;
    child
        .poll_apply(|_| {
            calls += 1;
            Ok(Value::Null)
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert!(!child.output.is_empty());
    child
        .poll_apply(|_| panic!("blocked output must not reapply"))
        .unwrap();
    child.record_until = Some(Instant::now());
    assert!(child.poll_apply(|_| panic!("expired output")).is_err());
    assert!(child.output.is_empty());
}
