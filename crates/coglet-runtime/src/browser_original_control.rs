//! Opt-in, trusted-local in-process peer. No listener, reconnect or JSON constructor.
//! Only the original TLS owner and exact runtime session can mint a native handle.
use super::*;
use crate::{InstalledBrowserProvider, NativeBrowserSpeechWork, SurfaceSession};
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const MAX_REQUEST: usize = 1_048_576;
const MAX_REPLY: usize = 16_384;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Position {
    source: String,
    next_sequence: u64,
    grant_epoch: u64,
    work_epoch: u64,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Frames {
        frames: Vec<String>,
    },
    Barrier {
        position: Position,
        frames: Vec<String>,
    },
    Admit {
        source: String,
        owner: String,
        grant_epoch: u64,
        work_epoch: u64,
        sequence: u64,
        logical_time: u64,
        correlation_id: String,
        turn: String,
    },
    Terminal,
    Media {
        command: crate::NativeBrowserMediaCommand,
    },
    ReceiveMedia,
}

/// Minted only after the original final writer completed; reservation is not completion.
pub struct NativeBrowserTerminalReceipt {
    pub(super) work: NativeBrowserSpeechWork,
    pub(super) incarnation: Arc<()>,
}
struct State {
    provider: InstalledBrowserProvider,
    speech: SurfaceSession,
    next_sequence: u64,
    position: Option<Position>,
    terminal: VecDeque<NativeBrowserSpeechWork>,
    fenced: bool,
    media_text: Option<String>,
}
impl State {
    fn encoded_request(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        let result = (|| {
            if input.is_empty() || input.len() > MAX_REQUEST {
                return Err("invalid_argument".into());
            }
            let request = serde_json::from_slice(input).map_err(|_| "invalid_argument")?;
            let reply = serde_json::to_vec(&self.request(request)?).map_err(|_| "unavailable")?;
            if reply.len() > MAX_REPLY {
                return Err("resource_exhausted".into());
            }
            Ok(reply)
        })();
        if result.is_err() {
            self.fence();
        }
        result
    }
    fn fence(&mut self) {
        self.fenced = true;
        self.position = None;
        self.terminal.clear();
        self.media_text = None;
        self.provider.close(); // Destroy unsent ciphertext BEFORE SDK teardown.
        self.speech.disconnect(); // Synchronous runtime publication/lifecycle fence.
    }
    fn current(&self) -> Result<()> {
        if self.fenced || self.speech.is_closed() {
            return Err("permission_denied".into());
        }
        let service =
            InstalledBrowserProvider::service(&self.provider.handler, &self.provider.owner)?;
        if !self.speech.belongs_to_service(&service) {
            return Err("permission_denied".into());
        }
        let s = service.lock().map_err(|_| "unavailable")?;
        s.require_managed_running()?;
        s.supervised_clock_mapping()?;
        let next = s
            .state
            .surface_sequences
            .get(self.speech.surface())
            .map(|(seq, _)| seq.checked_add(1).ok_or("resource_exhausted"))
            .transpose()?
            .unwrap_or(0);
        if next != self.next_sequence {
            return Err("permission_denied: source custody moved".into());
        }
        Ok(())
    }
    fn frames(&mut self, frames: Vec<String>) -> Result<Value> {
        if frames.len() > 128 {
            return Err("resource_exhausted".into());
        }
        for encoded in frames {
            self.current()?;
            let raw = hex::decode(encoded).map_err(|_| "invalid_argument")?;
            let message: Value = coglet_types::decode_profile(&raw)?
                .deserialized()
                .map_err(|_| "invalid_argument")?;
            // No generic private result/action route. Original provider terminals
            // remain exclusively under Store + DeviceHandler final-writer custody.
            if !matches!(
                message["type"].as_str(),
                Some("hello" | "capabilities" | "grants" | "health" | "event")
            ) || (message["type"] == "event"
                && (message["body"]["source"] != self.speech.surface()
                    || message["body"]["seq"] != self.next_sequence
                    || message["body"]["kind"] == "speech.work_intent"))
            {
                return Err("permission_denied".into());
            }
            let service =
                InstalledBrowserProvider::service(&self.provider.handler, &self.provider.owner)?;
            let now = service
                .lock()
                .map_err(|_| "unavailable")?
                .supervised_clock_mapping()?
                .0;
            if self.speech.send(&raw, now) != 0 {
                return Err("unavailable: recipient did not consume".into());
            }
            if message["type"] == "event" {
                self.next_sequence = self
                    .next_sequence
                    .checked_add(1)
                    .ok_or("resource_exhausted")?;
            }
            self.current()?;
        }
        let mut replies = Vec::new();
        while let Some(raw) = self.speech.pop() {
            let message: Value = coglet_types::decode_profile(&raw)?
                .deserialized()
                .map_err(|_| "invalid_argument")?;
            if !matches!(message["type"].as_str(), Some("hello_reply" | "health")) {
                return Err("permission_denied: private control output".into());
            }
            replies.push(hex::encode(raw));
        }
        Ok(json!({"frames":replies}))
    }
    fn request(&mut self, request: Request) -> Result<Value> {
        self.current()?;
        match request {
            Request::Frames { frames } => {
                self.position = None;
                self.frames(frames)
            }
            Request::Barrier { position, frames } => {
                let reply = self.frames(frames)?;
                if position.source != self.speech.surface()
                    || position.grant_epoch != self.speech.grant_epoch()
                    || position.next_sequence != self.next_sequence
                {
                    return Err("permission_denied: recipient position mismatch".into());
                }
                self.position = Some(position);
                Ok(reply)
            }
            Request::Admit {
                source,
                owner,
                grant_epoch,
                work_epoch,
                sequence,
                logical_time,
                correlation_id,
                turn,
            } => {
                // A published but undrained receipt still owns its admission
                // slot. Reserve capacity BEFORE touching the original TLS call.
                if self.terminal.len() + self.provider.pending_calls().len() >= 4 {
                    return Err("resource_exhausted".into());
                }
                let position = self
                    .position
                    .take()
                    .ok_or("permission_denied: missing barrier")?;
                if position
                    != (Position {
                        source,
                        next_sequence: sequence,
                        grant_epoch,
                        work_epoch,
                    })
                    || owner != self.provider.owner
                {
                    return Err("permission_denied".into());
                }
                // Selected ONLY from this original TLS receiver, never a Swift/provider payload alias.
                let original = self.provider.connection.single_pending_call()?;
                let work = self.provider.admit_original_call(
                    &self.speech,
                    &original,
                    &turn,
                    work_epoch,
                    sequence,
                    logical_time,
                    &correlation_id,
                )?;
                self.next_sequence = sequence.checked_add(1).ok_or("resource_exhausted")?;
                self.current()?;
                Ok(metadata(&work))
            }
            Request::Terminal => Ok(self
                .terminal
                .pop_front()
                .as_ref()
                .map(metadata)
                .unwrap_or(Value::Null)),
            Request::Media { command } => {
                self.provider.connection.send_media(command)?;
                Ok(Value::Null)
            }
            Request::ReceiveMedia => {
                if self.media_text.is_none() {
                    self.media_text = self
                        .provider
                        .receive_text()
                        .map_err(|_| "unavailable: original media read")?;
                }
                let Some(text) = self.media_text.as_mut() else {
                    return Ok(Value::Null);
                };
                // Preserve the 16KiB reply ceiling even for escaped Unicode.
                // No observation is re-read, re-created or silently dropped.
                let mut end = text.len().min(2048);
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                let chunk = text[..end].to_owned();
                text.drain(..end);
                let more = !text.is_empty();
                if !more {
                    self.media_text = None;
                }
                Ok(json!({"text":chunk,"more":more}))
            }
        }
    }
}
fn metadata(w: &NativeBrowserSpeechWork) -> Value {
    json!({"source":w.source,"owner":w.owner,"grant_epoch":w.source_grant_epoch,
        "sequence":w.sequence,"logical_time":w.logical_time,"correlation_id":w.correlation_id,
        "turn":w.turn,"call":w.call,"work_epoch":w.epoch,"name":w.name})
}

/// One serialized native peer. Host and C borrower share the SAME original owner,
/// not cloned sockets/sessions. The host must not hold this lock across an await.
pub struct NativeBrowserOriginalControlPeer {
    state: Arc<Mutex<State>>,
    handed_off: bool,
}
impl NativeBrowserOriginalControlPeer {
    /// Backpressure only; the driver rechecks under the same lock as publication.
    /// The embedding supervisor serializes publishers, while its child may drain.
    pub fn has_terminal_capacity(&self) -> Result<bool> {
        let s = self.state.lock().map_err(|_| "unavailable")?;
        s.current()?;
        Ok(s.terminal.len() < 4)
    }
    /// Synchronous host lifecycle fence, before actuator/SDK teardown. No flush,
    /// reconnection or terminal settlement. Repeated fences are harmless.
    pub fn fence(&self) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).fence();
    }

    pub fn new(provider: InstalledBrowserProvider, speech: SurfaceSession) -> Result<Self> {
        let state = State {
            provider,
            speech,
            next_sequence: 0,
            position: None,
            terminal: VecDeque::new(),
            fenced: false,
            media_text: None,
        };
        // Start BEFORE the first source event: prior source gaps cannot be vouched for.
        state.current()?;
        Ok(Self {
            state: Arc::new(Mutex::new(state)),
            handed_off: false,
        })
    }
    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) fn test_health(&self) -> Result<()> {
        let mut s = self.state.lock().map_err(|_| "unavailable")?;
        s.current()?;
        let now = InstalledBrowserProvider::service(&s.provider.handler, &s.provider.owner)?
            .lock()
            .map_err(|_| "unavailable")?
            .supervised_clock_mapping()?
            .0;
        s.frames(vec![hex::encode(crate::cbor(
            &json!({"type":"health","body":{
                "state":"ready","clock":now,"pending":0,"correlation_id":"f".repeat(32)
            }}),
        )?)])?;
        Ok(())
    }
    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) fn test_terminal_backpressure(&self, admitted: &Value, admission: &Value) {
        // Explicit queue-state fixture, NOT minted publication receipts. Keep
        // the real signed source, original TLS call and WAL admission intact.
        let work = NativeBrowserSpeechWork {
            owner: admitted["owner"].as_str().unwrap().into(),
            turn: admitted["turn"].as_str().unwrap().into(),
            call: admitted["call"].as_str().unwrap().into(),
            epoch: admitted["work_epoch"].as_u64().unwrap(),
            source: admitted["source"].as_str().unwrap().into(),
            source_grant_epoch: admitted["grant_epoch"].as_u64().unwrap(),
            sequence: admitted["sequence"].as_u64().unwrap(),
            logical_time: admitted["logical_time"].as_u64().unwrap(),
            correlation_id: admitted["correlation_id"].as_str().unwrap().into(),
            name: "face.do",
        };
        {
            let mut s = self.state.lock().unwrap();
            assert_eq!(s.provider.pending_calls().len(), 1);
            s.terminal.extend(std::iter::repeat_n(work.clone(), 3));
            let next = s.next_sequence;
            // Three undrained + one pending must reject BEFORE taking a
            // barrier, selecting another TLS call, or admitting another WAL row.
            assert_eq!(
                s.request(serde_json::from_value(admission.clone()).unwrap())
                    .unwrap_err(),
                "resource_exhausted"
            );
            assert_eq!(s.next_sequence, next);
            assert_eq!(s.terminal.len(), 3);
            assert_eq!(s.provider.pending_calls().len(), 1);
            // Also exercise the defensive full-queue publication guard.
            s.terminal.push_back(work);
        }
        assert!(!self.has_terminal_capacity().unwrap());
        assert_eq!(
            self.drive::<()>(|_, _| panic!("full queue must not enter final writer"))
                .unwrap_err(),
            "resource_exhausted"
        );
        {
            let mut s = self.state.lock().unwrap();
            assert!(!s.fenced);
            assert_eq!(s.terminal.len(), 4, "backpressure retains every receipt");
            for _ in 0..4 {
                assert_eq!(s.request(Request::Terminal).unwrap(), *admitted);
            }
        }
        assert!(self.has_terminal_capacity().unwrap());
        self.drive(|_, _| Ok(((), None))).unwrap();
    }
    /// Original host progress only. A receipt cannot be manufactured from metadata;
    /// it must come from InstalledBrowserPublication::into_terminal_receipt.
    pub fn drive<T>(
        &self,
        apply: impl FnOnce(
            &mut InstalledBrowserProvider,
            &SurfaceSession,
        ) -> Result<(T, Option<NativeBrowserTerminalReceipt>)>,
    ) -> Result<T> {
        let mut s = self.state.lock().map_err(|_| "unavailable")?;
        // Never run an effectful callback without space for its final receipt.
        // Full is backpressure, not an error that may wipe undrained receipts.
        if s.terminal.len() >= 4 {
            return Err("resource_exhausted".into());
        }
        let result = (|| {
            s.current()?;
            let State {
                provider, speech, ..
            } = &mut *s;
            let (value, terminal) = apply(provider, speech)?;
            if let Some(t) = terminal {
                if !Arc::ptr_eq(&t.incarnation, &s.provider.control_incarnation)
                    || s.terminal.len() >= 4
                {
                    return Err("permission_denied".into());
                }
                s.terminal.push_back(t.work);
            }
            s.current()?;
            Ok(value)
        })();
        if result.is_err() {
            s.fence();
        }
        result
    }
    /// Mint the child-local dispatcher capability instead of an in-process C
    /// table. Only encoded requests/replies may cross the inherited channel;
    /// this object and its original connection never leave the child. Mutually
    /// exclusive with the C handoff and permanently fenced on transport loss.
    pub fn handoff_child(&mut self) -> Result<NativeBrowserChildControl> {
        if self.handed_off {
            return Err("permission_denied".into());
        }
        self.state.lock().map_err(|_| "unavailable")?.current()?;
        self.handed_off = true;
        Ok(NativeBrowserChildControl {
            state: self.state.clone(),
        })
    }

    /// Trusted host transfers this single native capability to Swift in-process.
    /// It is NOT a wire address, serializable token, or a helper-process pointer.
    pub fn handoff(&mut self) -> Result<NativeBrowserControlHandle> {
        if self.handed_off {
            return Err("permission_denied".into());
        }
        self.state.lock().map_err(|_| "unavailable")?.current()?;
        self.handed_off = true;
        Ok(NativeBrowserControlHandle {
            context: Box::into_raw(Box::new(self.state.clone())).cast(),
            request: control_request,
            fence: control_fence,
            release: control_release,
        })
    }
}
impl Drop for NativeBrowserOriginalControlPeer {
    fn drop(&mut self) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).fence();
    }
}

/// Child-local original recipient, not a wire constructor or serializable token.
/// The dispatcher must acknowledge only this result, never its socket write.
/// An EOF/timeout must drop/fence this BEFORE SDK/actuator teardown; if it cannot
/// obtain acknowledgement the supervising app must synchronously reap the child.
pub struct NativeBrowserChildControl {
    state: Arc<Mutex<State>>,
}
impl NativeBrowserChildControl {
    pub(super) fn is_fenced(&self) -> bool {
        self.state.lock().map(|s| s.fenced).unwrap_or(true)
    }
    pub fn request(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.state
            .lock()
            .map_err(|_| "unavailable")?
            .encoded_request(input)
    }
    pub fn fence(&mut self) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).fence();
    }
}
impl Drop for NativeBrowserChildControl {
    fn drop(&mut self) {
        self.fence();
    }
}

/// Version-1 in-process function table. No global symbol lookup or credentials.
#[repr(C)]
pub struct NativeBrowserControlHandle {
    pub context: *mut std::ffi::c_void,
    pub request: unsafe extern "C" fn(
        *mut std::ffi::c_void,
        *const u8,
        usize,
        *mut u8,
        usize,
        *mut usize,
    ) -> i32,
    pub fence: unsafe extern "C" fn(*mut std::ffi::c_void),
    pub release: unsafe extern "C" fn(*mut std::ffi::c_void),
}
// SAFETY for all callbacks: context is this handoff's live Box, used by one
// serialized owner until release exactly once. Buffers are valid/nonoverlapping
// for their lengths; no call may race release. Invalid raw pointers are not a wire API.
unsafe extern "C" fn control_request(
    context: *mut std::ffi::c_void,
    input: *const u8,
    len: usize,
    output: *mut u8,
    capacity: usize,
    written: *mut usize,
) -> i32 {
    if context.is_null() || input.is_null() || output.is_null() || written.is_null() {
        return -1;
    }
    unsafe {
        *written = 0;
    }
    let state = unsafe { &*context.cast::<Arc<Mutex<State>>>() };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut s = state.lock().map_err(|_| "unavailable")?;
        let result = (|| -> Result<Vec<u8>> {
            // Fixed maximum output avoids a size-query/retry that repeats admission.
            if len == 0 || len > MAX_REQUEST || capacity < MAX_REPLY {
                return Err("invalid_argument".into());
            }
            s.encoded_request(unsafe { std::slice::from_raw_parts(input, len) })
        })();
        if result.is_err() {
            s.fence();
        }
        result
    }));
    match result {
        Ok(Ok(reply)) => {
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), output, reply.len());
                *written = reply.len();
            }
            0
        }
        _ => {
            state.lock().unwrap_or_else(|p| p.into_inner()).fence();
            -1
        }
    }
}
unsafe extern "C" fn control_fence(context: *mut std::ffi::c_void) {
    if !context.is_null() {
        let state = unsafe { &*context.cast::<Arc<Mutex<State>>>() };
        state.lock().unwrap_or_else(|p| p.into_inner()).fence();
    }
}
unsafe extern "C" fn control_release(context: *mut std::ffi::c_void) {
    if !context.is_null() {
        unsafe {
            control_fence(context);
            drop(Box::from_raw(context.cast::<Arc<Mutex<State>>>()));
        }
    }
}
