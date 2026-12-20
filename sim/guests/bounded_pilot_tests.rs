use super::*;
#[test]
fn malformed_cbor_profile_never_emits() {
    for raw in [
        vec![0x98, 1, 0xa0],                            // non-shortest length
        vec![0x81, 0xa1, 0, 0],                         // non-text key
        vec![0x81, 0xa1, 0x61, b'x', 0x61, 0xff],       // invalid UTF-8
        vec![0x81, 0xa2, 0x61, b'x', 0, 0x61, b'x', 0], // duplicate key
        vec![0x81, 0xa2, 0x61, b'z', 0, 0x61, b'a', 0], // unsorted keys
    ] {
        assert!(run(&raw, 0, 0, 0, |_| panic!("malformed action")).is_none());
    }
}
#[test]
fn successor_reverses_only_grid_directions_under_explicit_pin() {
    for (forward, reverse) in [
        (b"east".as_slice(), b"west".as_slice()),
        (b"north", b"south"),
    ] {
        assert_eq!(reverse_direction(forward, false), forward);
        assert_eq!(reverse_direction(forward, true), reverse);
        assert_eq!(reverse_direction(reverse, true), forward);
    }
    assert_eq!(reverse_direction(b"left", true), b"left");
}
fn event(done: bool) -> Vec<u8> {
    let mut out = Output {
        raw: [0; 512],
        used: 0,
    };
    out.unsigned(4, 1).unwrap();
    out.unsigned(5, 3).unwrap();
    out.text(b"kind").unwrap();
    out.text(b"sim.gridbot_state").unwrap();
    out.text(b"payload").unwrap();
    out.unsigned(5, 5).unwrap();
    out.text(b"x").unwrap();
    out.unsigned(0, 0).unwrap();
    out.text(b"y").unwrap();
    out.unsigned(0, 0).unwrap();
    out.text(b"done").unwrap();
    out.append(&[if done { 0xf5 } else { 0xf4 }]).unwrap();
    out.text(b"goal_x").unwrap();
    out.unsigned(0, 1).unwrap();
    out.text(b"goal_y").unwrap();
    out.unsigned(0, 0).unwrap();
    out.text(b"correlation_id").unwrap();
    out.text(&[b'a'; 32]).unwrap();
    out.raw[..out.used].to_vec()
}
#[test]
fn compiled_pilot_emits_exact_bound_action_and_seed_changes_identity() {
    let input = event(false);
    let invoke = |seed| {
        let mut emitted = Vec::new();
        assert!(
            run(&input, 7, 100, seed, |raw| {
                emitted.push(raw.to_vec());
                true
            })
            .is_some()
        );
        assert_eq!(emitted.len(), 1);
        emitted.remove(0)
    };
    let first = invoke(42);
    let action = Item(&first);
    assert_eq!(action.field(b"coglet").unwrap().text().unwrap(), ID);
    assert_eq!(
        action.field(b"capability").unwrap().text().unwrap(),
        b"sim.gridbot_move"
    );
    assert_eq!(
        action
            .field(b"args")
            .unwrap()
            .field(b"direction")
            .unwrap()
            .text()
            .unwrap(),
        b"east"
    );
    assert_eq!(
        action.field(b"deadline").unwrap().integer().unwrap(),
        10_000_100
    );
    assert_eq!(
        action.field(b"correlation_id").unwrap().text().unwrap(),
        &[b'a'; 32]
    );
    assert_ne!(first, invoke(43));
}
#[test]
fn compiled_pilot_empty_smoke_event_is_noop_not_malformed_input() {
    assert!(run(&[0x81, 0xa0], 0, 0, 0, |_| panic!("empty action")).is_some());
    assert!(run(&[0x81, 0xa1], 0, 0, 0, |_| true).is_none());
}
#[test]
fn compiled_pilot_terminal_event_has_no_action() {
    assert!(run(&event(true), 0, 100, 42, |_| panic!("terminal action")).is_some());
}
#[test]
fn compiled_pilot_refuses_truncation_bounds_and_denied_emit() {
    let input = event(false);
    for end in 0..input.len() {
        assert!(run(&input[..end], 0, 100, 42, |_| true).is_none());
    }
    assert!(run(&input, 0, 100, 42, |_| false).is_none());
    assert!(run(&input, u64::MAX, 100, 42, |_| true).is_none());
    assert!(run(&input, 0, u64::MAX, 42, |_| true).is_none());
    assert!(run(&[0x98, 17], 0, 100, 42, |_| true).is_none());
}
