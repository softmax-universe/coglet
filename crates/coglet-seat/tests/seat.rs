use coglet_seat::{Config, Package, Seat, ffi, step_all};
use std::{
    sync::{Arc, Barrier, Mutex},
    time::{Duration, Instant},
};

const ID: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// Reads its events as a script of `op, expected result, length (u16), bytes`.
/// Seats do not decode events, so tests can say exactly what the guest does.
const GUEST: &str = r#"(module
  (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
  (import "coglet_v0" "llm" (func $llm (param i32 i32) (result i32)))
  (import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
  (import "coglet_v0" "timer" (func $timer (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_open" (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 4 4)
  (data (i32.const 16) "notes")
  (func (export "abi_alloc") (param i32) (result i32) (i32.const 1024))
  (func $append (param $fd i32) (param $p i32) (param $n i32) (result i32)
    (i32.store (i32.const 0) (local.get $p))
    (i32.store (i32.const 4) (local.get $n))
    (call $write (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 8)))
  (func $keep (param $p i32) (param $n i32) (result i32)
    (if (call $open (i32.const 4) (i32.const 0) (i32.const 16) (i32.const 5) (i32.const 1)
          (i64.const 64) (i64.const 0) (i32.const 1) (i32.const 12)) (then unreachable))
    (call $append (i32.load (i32.const 12)) (local.get $p) (local.get $n)))
  (func $run (param $op i32) (param $p i32) (param $n i32) (result i32)
    (if (i32.eq (local.get $op) (i32.const 0)) (then (return (call $emit (local.get $p) (local.get $n)))))
    (if (i32.eq (local.get $op) (i32.const 1)) (then (return (call $llm (local.get $p) (local.get $n)))))
    (if (i32.eq (local.get $op) (i32.const 2)) (then (return (call $log (local.get $p) (local.get $n)))))
    (if (i32.eq (local.get $op) (i32.const 3)) (then (return (call $timer (local.get $p) (local.get $n)))))
    (if (i32.eq (local.get $op) (i32.const 4)) (then (return (call $keep (local.get $p) (local.get $n)))))
    (if (i32.eq (local.get $op) (i32.const 5)) (then (return (call $append (i32.const 1) (local.get $p) (local.get $n)))))
    (if (i32.eq (local.get $op) (i32.const 6)) (then (loop $spin (br $spin))))
    (if (i32.eq (local.get $op) (i32.const 8)) (then
      (loop $ask (drop (call $timer (local.get $p) (i32.const 0))) (br $ask))))
    (if (i32.eq (local.get $op) (i32.const 9)) (then
      (loop $flush (drop (call $write (i32.const 1) (i32.const 200000) (i32.const 1024) (i32.const 8))) (br $flush))))
    unreachable)
  (func (export "handle") (param $p i32) (param $n i32) (param i64 i64 i64) (result i32)
    (local $end i32) (local $len i32)
    (local.set $end (i32.add (local.get $p) (local.get $n)))
    (loop $next
      (if (i32.lt_u (local.get $p) (local.get $end)) (then
        (local.set $len (i32.load16_u offset=2 (local.get $p)))
        (if (i32.ne (i32.load8_u offset=1 (local.get $p))
                    (call $run (i32.load8_u (local.get $p)) (i32.add (local.get $p) (i32.const 4)) (local.get $len)))
          (then unreachable))
        (local.set $p (i32.add (i32.add (local.get $p) (i32.const 4)) (local.get $len)))
        (br $next))))
    (i32.const 0)))"#;

const EMIT: u8 = 0;
const LLM: u8 = 1;
const LOG: u8 = 2;
const TIMER: u8 = 3;
const KEEP: u8 = 4;
const PRINT: u8 = 5;
const SPIN: u8 = 6;
const TRAP: u8 = 7;
const CALLS: u8 = 8;
/// Print 1,024 empty pieces, again and again.
const WRITES: u8 = 9;

fn script(ops: &[(u8, u8, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (op, expected, bytes) in ops {
        out.extend([*op, *expected]);
        out.extend((bytes.len() as u16).to_le_bytes());
        out.extend(*bytes);
    }
    out
}

fn cbor(json: serde_json::Value) -> Vec<u8> {
    let value = coglet_guest_rust::chat::json_to_cbor(&json).unwrap();
    coglet_types::encode_profile(&value).unwrap()
}

/// Ids are 32 lowercase hexadecimal digits.
fn id(name: &str) -> String {
    format!("{name:0>32}")
}

fn action(name: &str, coglet: &str, capability: &str) -> Vec<u8> {
    cbor(
        serde_json::json!({"id": id(name), "coglet": coglet, "capability": capability,
        "args": {"walk": [3, 4]}, "deadline": 9, "correlation_id": id("c")}),
    )
}

fn request(name: &str, capability: &str) -> Vec<u8> {
    cbor(
        serde_json::json!({"id": id(name), "correlation_id": id("c"), "capability": capability,
        "model": "default", "input": {"prompt": "hi"}}),
    )
}

fn manifest(subscription: &str, capability: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "version": "1.0", "id": ID, "subscriptions": [subscription],
        "required_capabilities": [capability], "exclusive_outputs": [],
        "budgets": {"compute": 1, "compute_mode": "wamr-2.4.3-fast-cumulative-v1",
            "memory_pages": 256, "wall_time_us": 1000, "max_events": 8, "host_bytes": 4096}
    }))
    .unwrap()
}

fn config() -> Config {
    Config {
        grants: vec!["game.move".into(), "llm.chat".into()],
        events: vec!["game.view".into(), "llm.reply".into()],
        compute: 5_000_000,
        wall_time_us: 10_000_000,
        memory_pages: 16,
        stack_bytes: 256 << 10,
        host_bytes: 1 << 20,
        outputs: 2,
        data_bytes: 512 + 64,
        log_bytes: 32,
    }
}

fn package(guest: &str, config: &Config) -> Result<Arc<Package>, String> {
    let wasm = wat::parse_str(guest).unwrap();
    Package::load(&wasm, &manifest("game.view", "game.move"), config)
}

fn seat(config: Config) -> Seat {
    Seat::new(package(GUEST, &config).unwrap(), 7)
}

fn notes(seat: &Seat) -> &[u8] {
    seat.files().read("/data/notes").unwrap_or_default()
}

#[test]
fn effects_reach_the_game_and_data_survives() {
    let mut seat = seat(config());
    let (walk, ask) = (action("a1", ID, "game.move"), request("e1", "llm.chat"));
    let step = seat
        .step(
            &script(&[(EMIT, 0, &walk), (LLM, 0, &ask), (KEEP, 0, b"one")]),
            1,
        )
        .unwrap();
    assert_eq!(step.actions, [walk]);
    assert_eq!(step.llm_requests, [ask]);
    assert!(seat.compute_used() > 0);
    seat.step(&script(&[(KEEP, 0, b"two")]), 2).unwrap();
    assert_eq!(notes(&seat), b"onetwo");
}

#[test]
fn imports_report_the_abi_codes() {
    let mut seat = seat(config());
    let walk = action("a1", ID, "game.move");
    let other = ID.replace('a', "b");
    seat.step(
        &script(&[
            (EMIT, 1, b"not cbor"),
            (EMIT, 2, &action("a1", &other, "game.move")),
            (EMIT, 2, &action("a1", ID, "game.win")),
            (EMIT, 0, &walk),
            (EMIT, 4, &walk),
            (LLM, 2, &request("e1", "llm.complete")),
            (LLM, 0, &request("e1", "llm.chat")),
            (EMIT, 3, &action("a2", ID, "game.move")),
            (TIMER, 2, b""),
        ]),
        1,
    )
    .unwrap();
    // Ids stay used in later steps.
    seat.step(&script(&[(EMIT, 4, &walk)]), 2).unwrap();
}

#[test]
fn a_stopped_step_changes_nothing() {
    let mut seat = seat(config());
    seat.step(&script(&[(KEEP, 0, b"kept")]), 1).unwrap();
    let walk = action("a1", ID, "game.move");
    for (last, reason) in [
        (TRAP, "unreachable"),
        (SPIN, "ComputeExhausted"),
        (CALLS, "ComputeExhausted"),
    ] {
        let started = Instant::now();
        let abort = seat
            .step(
                &script(&[
                    (EMIT, 0, &walk),
                    (KEEP, 0, b"lost"),
                    (PRINT, 0, b"why"),
                    (last, 0, b""),
                ]),
                2,
            )
            .unwrap_err();
        assert!(abort.reason.contains(reason), "{}", abort.reason);
        assert!(!abort.wall_clock);
        // Endless calls must not cost more time than endless arithmetic.
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(abort.logs, b"why");
        assert_eq!(notes(&seat), b"kept");
    }
    // Nor may small writes to a large file, though each one copies all of it.
    let started = Instant::now();
    let large = [b'x'; 60_000];
    let abort = seat
        .step(&script(&[(PRINT, 0, &large), (WRITES, 0, b"")]), 3)
        .unwrap_err();
    assert!(
        abort.reason.contains("ComputeExhausted"),
        "{}",
        abort.reason
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    let abort = seat.step(&script(&[(KEEP, 0, &[0; 64])]), 3).unwrap_err();
    assert!(abort.reason.contains("/data"), "{}", abort.reason);
    // The id of an action that never happened is free.
    let step = seat.step(&script(&[(EMIT, 0, &walk)]), 4).unwrap();
    assert_eq!((step.actions.len(), notes(&seat)), (1, &b"kept"[..]));
}

#[test]
fn logs_go_to_the_game_and_are_bounded() {
    let mut seat = seat(config());
    let entry = cbor(serde_json::json!({"level": "info", "message": "m", "fields": {"n": 1}}));
    let step = seat
        .step(
            &script(&[(PRINT, 0, b"out\n"), (LOG, 0, &entry), (LOG, 1, b"?")]),
            1,
        )
        .unwrap();
    assert_eq!(step.logs, b"out\ninfo: m {\"n\":1}\n");
    let step = seat.step(&script(&[(PRINT, 0, &[b'x'; 100])]), 2).unwrap();
    assert_eq!(step.logs, [b'x'; 32]);
    assert!(seat.files().files().next().is_none());
}

#[test]
fn a_package_must_fit_the_game() {
    let wasm = wat::parse_str(GUEST).unwrap();
    let refused = |wasm: &[u8], manifest: &[u8]| {
        Package::load(wasm, manifest, &config())
            .err()
            .expect("refused")
    };
    assert!(refused(&wasm, &manifest("game.view", "game.win")).contains("game.win"));
    assert!(refused(&wasm, &manifest("game.map", "game.move")).contains("game.map"));
    assert!(refused(&wasm, b"{}").contains("manifest.json"));
    assert!(refused(b"\0asm", &manifest("game.view", "game.move")).contains("step.wasm"));
    let grows = wat::parse_str(GUEST.replace(" 4 4)", " 4)")).unwrap();
    assert!(refused(&grows, &manifest("game.view", "game.move")).contains("maximum"));
    let package = package(GUEST, &config()).unwrap();
    assert!(package.subscribes("game.view") && !package.subscribes("llm.reply"));
}

#[test]
fn code_that_is_slow_to_compile_is_refused() {
    let refused = |body: String| {
        let guest = GUEST.replace("(func $append", &format!("{body}\n(func $append"));
        package(&guest, &config()).err().expect("refused")
    };
    let loops = "(loop ".repeat(51) + &")".repeat(51);
    assert!(refused(format!("(func {loops})")).contains("loops"));
    let values = "i32 ".repeat(20);
    assert!(refused(format!("(type (func (param {values}) (result {values})))")).contains("type"));
    let locals = "i32 ".repeat(5_000);
    let long = "nop ".repeat(6_000);
    assert!(refused(format!("(func (local {locals}) {long})")).contains("too long"));
}

#[test]
fn a_guest_cannot_flood_the_reason() {
    let name = format!("(func $run (@name \"{}\\0aforged\")", "n".repeat(50_000));
    let guest = GUEST.replace("(func $run", &name);
    let mut seat = Seat::new(package(&guest, &config()).unwrap(), 7);
    let reason = seat.step(&script(&[(TRAP, 0, b"")]), 1).unwrap_err().reason;
    assert!(reason.contains("unreachable") && reason.contains("nnn"));
    assert!(reason.len() < 1_100 && !reason.contains('\n'), "{reason}");
}

#[test]
fn the_c_interface_steps_and_reports() {
    let (wasm, manifest) = (
        wat::parse_str(GUEST).unwrap(),
        manifest("game.view", "game.move"),
    );
    let mut error = [1u8; 16];
    let mut open = |config: &[u8]| unsafe {
        let (wasm, manifest) = (wasm.as_slice(), manifest.as_slice());
        ffi::coglet_seat_open(
            wasm.as_ptr(),
            wasm.len(),
            manifest.as_ptr(),
            manifest.len(),
            config.as_ptr(),
            config.len(),
            7,
            error.as_mut_ptr(),
            error.len(),
        )
    };
    let json = serde_json::to_vec(&config()).unwrap();
    let seats = [open(&json), open(&json)];
    assert!(seats.iter().all(|seat| !seat.is_null()));
    assert!(open(b"{").is_null());
    assert!(error.starts_with(b"config: ") && error[15] == 0);

    let output = |seat: *mut _, kind, index| unsafe {
        let mut len = 0;
        let bytes = ffi::coglet_seat_output(seat, kind, index, &mut len);
        (!bytes.is_null()).then(|| std::slice::from_raw_parts(bytes, len).to_vec())
    };
    let walk = action("a1", ID, "game.move");
    let scripts = [
        script(&[(EMIT, 0, &walk), (PRINT, 0, b"hi")]),
        script(&[(PRINT, 0, b"oh"), (TRAP, 0, b"")]),
    ];
    let mut turns = [0, 1].map(|n| ffi::CogletSeatTurn {
        seat: seats[n],
        events: scripts[n].as_ptr(),
        events_len: scripts[n].len(),
        stopped: 9,
    });
    unsafe { ffi::coglet_seat_step_all(turns.as_mut_ptr(), 2, 1) };
    assert_eq!((turns[0].stopped, turns[1].stopped), (0, 1));
    assert_eq!(
        (output(seats[0], 0, 0), output(seats[0], 0, 1)),
        (Some(walk), None)
    );
    assert_eq!(output(seats[0], 2, 0).unwrap(), b"hi");
    assert_eq!(output(seats[0], 3, 0).unwrap(), b"");
    assert_eq!(
        (output(seats[1], 0, 0), output(seats[1], 1, 0)),
        (None, None)
    );
    assert_eq!(output(seats[1], 2, 0).unwrap(), b"oh");
    let reason = String::from_utf8(output(seats[1], 3, 0).unwrap()).unwrap();
    assert!(reason.contains("unreachable"), "{reason}");
    unsafe {
        assert!(ffi::coglet_seat_compute(seats[0]) > 0);
        assert!(ffi::coglet_seat_time_us(seats[0]) > 0);
        assert_eq!(
            ffi::coglet_seat_subscribes(seats[0], b"game.view".as_ptr(), 9),
            1
        );
        assert_eq!(
            ffi::coglet_seat_subscribes(seats[0], b"game.map".as_ptr(), 8),
            0
        );
        seats.iter().for_each(|seat| ffi::coglet_seat_close(*seat));
    }
}

#[test]
fn equal_packages_share_code_and_seats_share_nothing_else() {
    let (first, second) = (seat(config()), seat(config()));
    assert!(std::ptr::eq(first.package(), second.package()));
    let mut seats = [first, second];
    seats[0].step(&script(&[(KEEP, 0, b"mine")]), 1).unwrap();
    assert_eq!(
        (notes(&seats[0]), notes(&seats[1])),
        (&b"mine"[..], &b""[..])
    );
}

#[test]
fn different_packages_step_in_parallel() {
    // Each spins until the clock stops it, so only an overlap finishes in time.
    let config = Config {
        compute: i32::MAX as u64,
        wall_time_us: 300_000,
        ..config()
    };
    let barrier = Barrier::new(4);
    let started = Mutex::new(None);
    std::thread::scope(|scope| {
        for n in 0..4 {
            let (barrier, started, config) = (&barrier, &started, &config);
            scope.spawn(move || {
                let guest =
                    GUEST.replace("(i32.const 1024)", &format!("(i32.const {})", 1024 + n * 8));
                let mut seat = Seat::new(package(&guest, config).unwrap(), n);
                barrier.wait();
                started.lock().unwrap().get_or_insert_with(Instant::now);
                let abort = seat.step(&script(&[(SPIN, 0, b"")]), 1).unwrap_err();
                assert!(abort.wall_clock, "{}", abort.reason);
                assert!(seat.time_used() > Duration::from_millis(30));
            });
        }
    });
    let elapsed = started.into_inner().unwrap().unwrap().elapsed();
    assert!(elapsed < Duration::from_millis(900), "{elapsed:?}");
}

#[test]
fn stepping_all_seats_gives_each_its_own_result() {
    let mut seats: Vec<_> = (0..20).map(|_| seat(config())).collect();
    let scripts: Vec<_> = (0..20)
        .map(|n| {
            script(&[
                (PRINT, 0, &[n]),
                (if n % 5 == 4 { TRAP } else { KEEP }, 0, &[n]),
            ])
        })
        .collect();
    let turns = seats.iter_mut().zip(&scripts);
    let results = step_all(turns.map(|(seat, s)| (seat, &s[..])).collect(), 1);
    assert_eq!(results.len(), 20);
    for (n, (result, seat)) in results.into_iter().zip(&seats).enumerate() {
        let logs = match result {
            Ok(step) if n % 5 != 4 => step.logs,
            Err(abort) if n % 5 == 4 => abort.logs,
            other => panic!("{n}: {other:?}"),
        };
        assert_eq!(logs, [n as u8]);
        assert_eq!(notes(seat), if n % 5 == 4 { vec![] } else { vec![n as u8] });
    }
    assert!(step_all(vec![], 2).is_empty());
}

#[test]
fn what_coglet_package_writes_loads() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    std::fs::write(at("input.wasm"), wat::parse_str(GUEST).unwrap()).unwrap();
    std::fs::write(at("manifest.json"), manifest("game.view", "game.move")).unwrap();
    std::fs::write(at("recipe"), "recipe").unwrap();
    std::fs::write(at("policy"), "policy").unwrap();
    let out = at("package");
    coglet_package::build(
        &at("input.wasm"),
        &at("manifest.json"),
        &"a".repeat(64),
        &at("recipe"),
        &at("policy"),
        &out,
        coglet_package::admit,
    )
    .unwrap();
    // GUEST declares a memory of 4 pages, within the manifest's and the game's.
    Package::load(
        &std::fs::read(out.join("step.wasm")).unwrap(),
        &std::fs::read(out.join("manifest.json")).unwrap(),
        &config(),
    )
    .unwrap();
}
