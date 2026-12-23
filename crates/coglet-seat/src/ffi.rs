//! The C interface in `include/coglet_seat.h`, for games not written in Rust.
use crate::{Config, Package, Seat, Step, step_all};
use std::{panic::catch_unwind, ptr};

pub struct CogletSeat {
    seat: Seat,
    step: Step,
    error: String,
}

/// # Safety
/// `data` must be readable for `len` bytes, or `len` must be 0.
unsafe fn bytes<'a>(data: *const u8, len: usize) -> &'a [u8] {
    if len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(data, len) }
    }
}

/// # Safety
/// `out` must be writable for `cap` bytes, or `cap` must be 0.
unsafe fn copy_text(text: &str, out: *mut u8, cap: usize) {
    if cap > 0 {
        let len = text.floor_char_boundary(cap - 1);
        unsafe {
            ptr::copy_nonoverlapping(text.as_ptr(), out, len);
            *out.add(len) = 0;
        }
    }
}

/// # Safety
/// See the header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_seat_open(
    wasm: *const u8,
    wasm_len: usize,
    manifest: *const u8,
    manifest_len: usize,
    config: *const u8,
    config_len: usize,
    seed: u64,
    error: *mut u8,
    error_cap: usize,
) -> *mut CogletSeat {
    let (wasm, manifest, config) = unsafe {
        (
            bytes(wasm, wasm_len),
            bytes(manifest, manifest_len),
            bytes(config, config_len),
        )
    };
    let open = || -> Result<Seat, String> {
        let config: Config = serde_json::from_slice(config).map_err(|e| format!("config: {e}"))?;
        Ok(Seat::new(Package::load(wasm, manifest, &config)?, seed))
    };
    match catch_unwind(open).unwrap_or_else(|_| Err("panic while loading".into())) {
        Ok(seat) => Box::into_raw(Box::new(CogletSeat {
            seat,
            step: Step::default(),
            error: String::new(),
        })),
        Err(message) => {
            unsafe { copy_text(&message, error, error_cap) };
            ptr::null_mut()
        }
    }
}

#[repr(C)]
pub struct CogletSeatTurn {
    pub seat: *mut CogletSeat,
    pub events: *const u8,
    pub events_len: usize,
    pub stopped: i32,
}

/// # Safety
/// See the header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_seat_step_all(
    turns: *mut CogletSeatTurn,
    count: usize,
    logical_time: u64,
) {
    if count == 0 {
        return;
    }
    let turns = unsafe { std::slice::from_raw_parts_mut(turns, count) };
    let steps = turns
        .iter()
        .map(|turn| unsafe { (&mut (*turn.seat).seat, bytes(turn.events, turn.events_len)) })
        .collect();
    let results = step_all(steps, logical_time);
    for (turn, result) in turns.iter_mut().zip(results) {
        let seat = unsafe { &mut *turn.seat };
        turn.stopped = result.is_err().into();
        (seat.step, seat.error) = match result {
            Ok(step) => (step, String::new()),
            Err(abort) => (
                Step {
                    logs: abort.logs,
                    ..Step::default()
                },
                abort.reason,
            ),
        };
    }
}

/// # Safety
/// See the header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_seat_output(
    seat: *const CogletSeat,
    kind: i32,
    index: usize,
    len: *mut usize,
) -> *const u8 {
    let seat = unsafe { &*seat };
    let item = match kind {
        0 => seat.step.actions.get(index).map(Vec::as_slice),
        1 => seat.step.llm_requests.get(index).map(Vec::as_slice),
        2 if index == 0 => Some(seat.step.logs.as_slice()),
        3 if index == 0 => Some(seat.error.as_bytes()),
        _ => None,
    };
    unsafe { *len = item.map_or(0, <[u8]>::len) };
    item.map_or(ptr::null(), <[u8]>::as_ptr)
}

/// # Safety
/// See the header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_seat_subscribes(
    seat: *const CogletSeat,
    kind: *const u8,
    kind_len: usize,
) -> i32 {
    let (seat, kind) = unsafe { (&*seat, bytes(kind, kind_len)) };
    std::str::from_utf8(kind).is_ok_and(|kind| seat.seat.package().subscribes(kind)) as i32
}

/// # Safety
/// See the header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_seat_compute(seat: *const CogletSeat) -> u64 {
    unsafe { &*seat }.seat.compute_used()
}

/// # Safety
/// See the header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_seat_time_us(seat: *const CogletSeat) -> u64 {
    unsafe { &*seat }.seat.time_used().as_micros() as u64
}

/// # Safety
/// See the header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_seat_close(seat: *mut CogletSeat) {
    if !seat.is_null() {
        drop(unsafe { Box::from_raw(seat) });
    }
}
