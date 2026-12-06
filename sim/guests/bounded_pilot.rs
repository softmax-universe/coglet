//! Small compiled ABI 1.0 sandbox pilot; no generated schema tables or ambient IO.
//! Qualification-only: fresh episodes, one event/action index per bounded step.
//! This is not a replacement SDK or a product guest.
#![cfg_attr(target_arch = "wasm32", no_std)]

#[cfg(target_arch = "wasm32")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}

// The trusted test build binds the guest's output actor to its manifest. The
// historical acquisition-only default remains explicit for SDK fixture tests.
const ID: &[u8] = match option_env!("COGLET_PILOT_ID") {
    Some(id) => id.as_bytes(),
    None => b"coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
};
#[cfg(target_arch = "wasm32")]
const CAPACITY: usize = 65536;
#[cfg(target_arch = "wasm32")]
static mut INPUT: [u8; CAPACITY] = [0; CAPACITY];

// A deliberately bounded CBOR reader for the integer/text/map/array/bool input
// profile. Runtime already validates the ABI envelope; malformed views still fail
// without unbounded traversal, indexing, heap allocation or guessed defaults.
#[derive(Clone, Copy)]
struct Item<'a>(&'a [u8]);
fn head(raw: &[u8]) -> Option<(u8, u64, usize)> {
    let first = *raw.first()?;
    let ai = first & 31;
    let width = match ai {
        0..=23 => 0,
        24 => 1,
        25 => 2,
        26 => 4,
        27 => 8,
        _ => return None,
    };
    let mut value = if width == 0 { u64::from(ai) } else { 0 };
    for byte in raw.get(1..1 + width)? {
        value = value.checked_mul(256)?.checked_add(u64::from(*byte))?;
    }
    if width > 0
        && value
            < match width {
                1 => 24,
                2 => 256,
                4 => 65536,
                _ => 4294967296,
            }
    {
        return None;
    }
    Some((first >> 5, value, 1 + width))
}
fn length(raw: &[u8], depth: usize) -> Option<usize> {
    if depth > 32 {
        return None;
    }
    let (major, count, mut offset) = head(raw)?;
    match major {
        0 | 1 => (),
        3 => {
            let end = offset.checked_add(usize::try_from(count).ok()?)?;
            core::str::from_utf8(raw.get(offset..end)?).ok()?;
            offset = end;
        }
        4 | 5 => {
            let count = count.checked_mul(if major == 5 { 2 } else { 1 })?;
            if count > 1024 {
                return None;
            }
            let mut previous: Option<&[u8]> = None;
            for index in 0..count {
                if major == 5 && index % 2 == 0 {
                    let start = offset;
                    if head(raw.get(start..)?)?.0 != 3 {
                        return None;
                    }
                    let end = start.checked_add(length(raw.get(start..)?, depth + 1)?)?;
                    let key = raw.get(start..end)?;
                    if let Some(prior) = previous {
                        if (prior.len(), prior) >= (key.len(), key) {
                            return None;
                        }
                    }
                    previous = Some(key);
                }
                offset = offset.checked_add(length(raw.get(offset..)?, depth + 1)?)?;
            }
        }
        7 if matches!(count, 20..=22) => (),
        _ => return None,
    }
    Some(offset)
}
impl<'a> Item<'a> {
    fn text(self) -> Option<&'a [u8]> {
        let (major, count, offset) = head(self.0)?;
        if major != 3 {
            return None;
        }
        self.0
            .get(offset..offset.checked_add(usize::try_from(count).ok()?)?)
    }
    fn integer(self) -> Option<i64> {
        let (major, value, _) = head(self.0)?;
        let value = i64::try_from(value).ok()?;
        match major {
            0 => Some(value),
            1 => Some(-1 - value),
            _ => None,
        }
    }
    fn boolean(self) -> Option<bool> {
        match self.0 {
            [0xf4] => Some(false),
            [0xf5] => Some(true),
            _ => None,
        }
    }
    fn field(self, key: &[u8]) -> Option<Self> {
        let (major, count, mut offset) = head(self.0)?;
        if major != 5 || count > 64 {
            return None;
        }
        for _ in 0..count {
            let end = offset.checked_add(length(self.0.get(offset..)?, 0)?)?;
            let name = Item(self.0.get(offset..end)?).text()?;
            offset = end;
            let end = offset.checked_add(length(self.0.get(offset..)?, 0)?)?;
            let value = Item(self.0.get(offset..end)?);
            if name == key {
                return Some(value);
            }
            offset = end;
        }
        None
    }
    fn number(self, key: &[u8]) -> Option<i64> {
        self.field(key)?.integer()
    }
}
struct Output {
    raw: [u8; 512],
    used: usize,
}
impl Output {
    fn append(&mut self, raw: &[u8]) -> Option<()> {
        let end = self.used.checked_add(raw.len())?;
        self.raw.get_mut(self.used..end)?.copy_from_slice(raw);
        self.used = end;
        Some(())
    }
    fn unsigned(&mut self, major: u8, value: u64) -> Option<()> {
        let bytes = value.to_be_bytes();
        if value < 24 {
            return self.append(&[(major << 5) | value as u8]);
        }
        let width = if value <= 255 {
            1
        } else if value <= 65535 {
            2
        } else if value <= u64::from(u32::MAX) {
            4
        } else {
            8
        };
        self.append(&[(major << 5)
            | match width {
                1 => 24,
                2 => 25,
                4 => 26,
                _ => 27,
            }])?;
        self.append(&bytes[8 - width..])
    }
    fn text(&mut self, value: &[u8]) -> Option<()> {
        self.unsigned(3, value.len() as u64)?;
        self.append(value)
    }
}
fn reverse_direction(direction: &[u8], reverse: bool) -> &[u8] {
    if !reverse {
        return direction;
    }
    match direction {
        b"east" => b"west",
        b"west" => b"east",
        b"north" => b"south",
        b"south" => b"north",
        other => other,
    }
}
fn action(event: Item<'_>, step: u64, time: u64, seed: u64, index: u64) -> Option<Option<Output>> {
    // Empty events are harmless no-ops, including the fixed native R3 smoke
    // input. No payload/action/default direction is invented for missing data.
    if event.0 == [0xa0] {
        return Some(None);
    }
    let kind = event.field(b"kind")?.text()?;
    if kind != b"sim.gridbot_state" && kind != b"sim.cartpole_state" {
        return Some(None);
    }
    let payload = event.field(b"payload")?;
    if payload.field(b"done")?.boolean()? {
        return Some(None);
    }
    let (capability, direction): (&[u8], &[u8]) = if kind == b"sim.gridbot_state" {
        let (x, y, gx, gy) = (
            payload.number(b"x")?,
            payload.number(b"y")?,
            payload.number(b"goal_x")?,
            payload.number(b"goal_y")?,
        );
        (
            b"sim.gridbot_move",
            if x < gx {
                b"east"
            } else if x > gx {
                b"west"
            } else if y < gy {
                b"south"
            } else if y > gy {
                b"north"
            } else {
                return Some(None);
            },
        )
    } else {
        let signal = 4 * i128::from(payload.number(b"angle")?)
            + i128::from(payload.number(b"angular_velocity")?);
        (
            b"sim.cartpole_force",
            if signal >= 0 { b"right" } else { b"left" },
        )
    };
    // Qualification-only distinct successor; its explicit compiler pin is
    // preserved with source/recipe, not selected from a runtime request.
    let reverse = matches!(option_env!("COGLET_PILOT_REVERSE_GRIDBOT"), Some("1"));
    let direction = if kind == b"sim.gridbot_state" {
        reverse_direction(direction, reverse)
    } else {
        direction
    };
    let correlation = event.field(b"correlation_id")?.text()?;
    if correlation.len() != 32 {
        return None;
    }
    let mut id = [b'0'; 32];
    // Fixed episode seed + bounded persistent step/event index, no randomness.
    let identity_offset = if matches!(option_env!("COGLET_PILOT_ACTION_ID_OFFSET"), Some("1")) {
        1
    } else {
        0
    };
    let serial = step
        .checked_mul(16)?
        .checked_add(index)?
        .checked_add(identity_offset)?;
    let bytes = [seed.to_be_bytes(), serial.to_be_bytes()].concat_array();
    for (i, byte) in bytes.iter().enumerate() {
        id[2 * i] = b"0123456789abcdef"[(byte >> 4) as usize];
        id[2 * i + 1] = b"0123456789abcdef"[(byte & 15) as usize];
    }
    let mut out = Output {
        raw: [0; 512],
        used: 0,
    };
    // Deterministic CBOR key ordering: length, then unsigned UTF-8 bytes.
    out.unsigned(5, 6)?;
    out.text(b"id")?;
    out.text(&id)?;
    out.text(b"args")?;
    out.unsigned(5, 1)?;
    out.text(b"direction")?;
    out.text(direction)?;
    out.text(b"coglet")?;
    out.text(ID)?;
    out.text(b"deadline")?;
    out.unsigned(0, time.checked_add(10_000_000)?)?;
    out.text(b"capability")?;
    out.text(capability)?;
    out.text(b"correlation_id")?;
    out.text(correlation)?;
    Some(Some(out))
}
trait ConcatArray {
    fn concat_array(self) -> [u8; 16];
}
impl ConcatArray for [[u8; 8]; 2] {
    fn concat_array(self) -> [u8; 16] {
        let mut out = [0; 16];
        out[..8].copy_from_slice(&self[0]);
        out[8..].copy_from_slice(&self[1]);
        out
    }
}
fn run(
    raw: &[u8],
    step: u64,
    time: u64,
    seed: u64,
    mut emit: impl FnMut(&[u8]) -> bool,
) -> Option<()> {
    if length(raw, 0)? != raw.len() {
        return None;
    }
    let (major, count, mut offset) = head(raw)?;
    if major != 4 || count > 16 {
        return None;
    }
    for index in 0..count {
        let end = offset.checked_add(length(raw.get(offset..)?, 0)?)?;
        if let Some(out) = action(Item(raw.get(offset..end)?), step, time, seed, index)? {
            if !emit(&out.raw[..out.used]) {
                return None;
            }
        }
        offset = end;
    }
    Some(())
}
#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "coglet_v0")]
unsafe extern "C" {
    fn emit(ptr: u32, len: u32) -> i32;
}

#[cfg(any(target_arch = "wasm32", test))]
#[path = "bounded_state.rs"]
mod bounded_state;

#[cfg(test)]
#[path = "bounded_pilot_tests.rs"]
mod tests;
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn abi_alloc(len: u32) -> u32 {
    if len as usize > CAPACITY {
        return 0;
    }
    core::ptr::addr_of_mut!(INPUT).cast::<u8>() as u32
}
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn handle(ptr: u32, len: u32, step: u64, time: u64, seed: u64) -> i32 {
    let base = core::ptr::addr_of_mut!(INPUT).cast::<u8>();
    if ptr != base as u32 || len as usize > CAPACITY {
        return 1;
    }
    // SAFETY: only the checked owned input allocation is borrowed; the synchronous
    // host copies the separate stack-owned action before returning.
    let raw = unsafe { core::slice::from_raw_parts(base, len as usize) };
    if run(raw, step, time, seed, |raw| {
        bounded_state::advance().is_some()
            && unsafe { emit(raw.as_ptr() as u32, raw.len() as u32) == 0 }
    })
    .is_some()
    {
        0
    } else {
        1
    }
}
