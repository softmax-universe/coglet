//! Actual signed installs and original authenticated TLS ingress; local C control,
//! not browser activation, provider-service acceptance or process-loss recovery.
use super::*;
use crate::NativeBrowserProviderConnection;
use crate::{
    InstalledBrowserProvider, NativeBrowserControlHandle, NativeBrowserOriginalControlPeer,
};

macro_rules! control_case {
    ($name:ident, $mode:literal, $seed:literal) => {
        #[ignore = "requires qualified Wasm, production validator; Swift case also needs COGLET_SWIFT_CONTROL_DYLIB"]
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() { super::run($mode, $seed).await; }
    };
}
control_case!(original_control_swift_sdk_signed_tls, "control-swift", 174);
control_case!(original_control_recipient_gap_refused, "control-gap", 175);
control_case!(
    original_control_foreign_position_refused,
    "control-foreign",
    176
);
control_case!(
    original_control_missing_barrier_refused,
    "control-unbarriered",
    177
);
control_case!(
    original_control_forged_provider_input_refused,
    "control-forged",
    178
);
control_case!(original_control_native_admission_once, "control-admit", 179);
control_case!(original_control_event_gap_refused, "control-event-gap", 180);
control_case!(
    original_control_swift_completed_terminal,
    "control-terminal",
    181
);
control_case!(
    original_control_swift_abandoned_terminal_refused,
    "control-terminal-denied",
    182
);
control_case!(
    original_control_swift_partial_terminal_refused,
    "control-terminal-partial",
    183
);

fn request(handle: &NativeBrowserControlHandle, value: Value) -> std::result::Result<Value, ()> {
    let raw = serde_json::to_vec(&value).unwrap();
    let mut out = [0u8; 16_384];
    let mut n = 0;
    let status = unsafe {
        (handle.request)(
            handle.context,
            raw.as_ptr(),
            raw.len(),
            out.as_mut_ptr(),
            out.len(),
            &mut n,
        )
    };
    if status != 0 {
        assert_eq!(n, 0);
        return Err(());
    }
    Ok(serde_json::from_slice(&out[..n]).unwrap())
}

pub(super) fn run_control(
    mode: &str,
    handler: DeviceHandler,
    owner: &str,
    mut connection: NativeBrowserProviderConnection,
    peer: crate::execution::browser_provider_native::fixture::Peer,
    origin: Arc<Mutex<RuntimeService>>,
    speech: SurfaceSession,
    completion: &mut dyn FnMut(&NativeBrowserOriginalControlPeer, &str),
) {
    if mode == "control-terminal-partial" {
        connection.test_limit_write(1);
    }
    let source = speech.surface().to_owned();
    let provider = InstalledBrowserProvider::attach(handler, owner.into(), connection).unwrap();
    let mut control = NativeBrowserOriginalControlPeer::new(provider, speech).unwrap();
    let handle = control.handoff().unwrap();
    assert!(
        control.handoff().is_err(),
        "one control borrower, no successor capability"
    );
    if mode == "control-swift" || mode.starts_with("control-terminal") {
        type Runner = unsafe extern "C" fn(
            *mut std::ffi::c_void,
            unsafe extern "C" fn(
                *mut std::ffi::c_void,
                *const u8,
                usize,
                *mut u8,
                usize,
                *mut usize,
            ) -> i32,
            unsafe extern "C" fn(*mut std::ffi::c_void),
            unsafe extern "C" fn(*mut std::ffi::c_void),
            *const libc::c_char,
            *const libc::c_char,
        ) -> i32;
        let path = std::ffi::CString::new(
            std::env::var("COGLET_SWIFT_CONTROL_DYLIB").expect("real Swift fixture dylib"),
        )
        .unwrap();
        let image = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        assert!(!image.is_null(), "load actual Swift fixture");
        let symbol =
            unsafe { libc::dlsym(image, c"coglet_swift_original_control_fixture".as_ptr()) };
        assert!(!symbol.is_null());
        let run: Runner = unsafe { std::mem::transmute(symbol) };
        let source_c = std::ffi::CString::new(source.clone()).unwrap();
        let owner_c = std::ffi::CString::new(owner).unwrap();
        // Swift takes/release ownership; do NOT release this handle again.
        assert_eq!(
            unsafe {
                run(
                    handle.context,
                    handle.request,
                    handle.fence,
                    handle.release,
                    source_c.as_ptr(),
                    owner_c.as_ptr(),
                )
            },
            0,
            "production Swift SDK crossed real Rust recipient and WAL admission"
        );
        let stage_symbol =
            unsafe { libc::dlsym(image, c"coglet_swift_original_control_stage".as_ptr()) };
        assert!(!stage_symbol.is_null());
        let stage: unsafe extern "C" fn(i32) -> i32 = unsafe { std::mem::transmute(stage_symbol) };
        if mode.starts_with("control-terminal") {
            let call = origin
                .lock()
                .unwrap()
                .state
                .browser_custody
                .native_provider_calls
                .keys()
                .next()
                .unwrap()
                .clone();
            std::thread::scope(|scope| {
                let (stop, wait) = std::sync::mpsc::channel::<()>();
                let control = &control;
                scope.spawn(move || {
                    while matches!(
                        wait.recv_timeout(Duration::from_millis(100)),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    ) {
                        control.test_health().unwrap();
                    }
                });
                // Sender drop also stops the heartbeat if completion panics.
                completion(control, &call);
                drop(stop);
            });
        }
        assert_eq!(unsafe { stage(i32::from(mode == "control-terminal")) }, 0);
        // Leave the Swift runtime image loaded (native runtime process lifetime).
        let s = origin.lock().unwrap();
        assert_eq!(
            s.state.surface_sequences[&source].0, 1,
            "start then original work, no duplicate SDK event"
        );
        assert_eq!(s.state.browser_custody.native_provider_calls.len(), 1);
        let call = s
            .state
            .browser_custody
            .native_provider_calls
            .values()
            .next()
            .unwrap();
        assert_eq!(call.source, source);
        assert_eq!(call.turn, "2".repeat(32));
        drop(s);
    } else {
        // This branch uses the real negotiated Rust session; not an injected ack.
        let position = json!({"source":source,"next_sequence":0,"grant_epoch":1,"work_epoch":1});
        let admission = json!({"op":"admit","source":source,"owner":owner,"grant_epoch":1,
            "work_epoch":1,"sequence":0,"logical_time":105,"correlation_id":"d".repeat(32),"turn":"2".repeat(32)});
        if mode == "control-admit" {
            assert!(
                request(&handle, json!({"op":"terminal"}))
                    .unwrap()
                    .is_null()
            );
            assert!(
                request(
                    &handle,
                    json!({"op":"barrier","position":position,"frames":[]})
                )
                .is_ok()
            );
            let admitted = request(&handle, admission.clone()).unwrap();
            assert_eq!(admitted["source"], source);
            assert_eq!(admitted["sequence"], 0);
            assert_eq!(admitted["name"], "face.do");
            control.test_terminal_backpressure(&admitted, &admission);
            assert!(
                request(&handle, json!({"op":"terminal"}))
                    .unwrap()
                    .is_null(),
                "WAL admission is not publication"
            );
            assert!(
                request(&handle, admission.clone()).is_err(),
                "one reservation, never repeat original call"
            );
            assert_eq!(
                origin
                    .lock()
                    .unwrap()
                    .state
                    .browser_custody
                    .native_provider_calls
                    .len(),
                1
            );
        } else {
            let bad = match mode {
                "control-gap" => {
                    let mut p = position.clone();
                    p["next_sequence"] = json!(1);
                    json!({"op":"barrier","position":p,"frames":[]})
                }
                "control-foreign" => {
                    json!({"op":"barrier","position":{"source":format!("surface:{}","f".repeat(64)),"next_sequence":0,"grant_epoch":1,"work_epoch":1},"frames":[]})
                }
                "control-forged" => {
                    assert!(
                        request(
                            &handle,
                            json!({"op":"barrier","position":position,"frames":[]})
                        )
                        .is_ok()
                    );
                    let mut a = admission.clone();
                    a["provider_call"] = json!("fixture-original-call");
                    a
                }
                "control-event-gap" => {
                    let raw = crate::cbor(&json!({"type":"event","body":{
                    "source":source,"kind":"speech.start","seq":1,"logical_time":105,
                    "correlation_id":"a".repeat(32),"payload":{"utterance":"2".repeat(32),"position_ms":0}}})).unwrap();
                    json!({"op":"frames","frames":[hex::encode(raw)]})
                }
                _ => admission,
            };
            assert!(request(&handle, bad).is_err());
            assert!(
                origin
                    .lock()
                    .unwrap()
                    .state
                    .browser_custody
                    .native_provider_calls
                    .is_empty()
            );
        }
        assert!(
            request(&handle, json!({"op":"terminal"})).is_err(),
            "error burns original peer"
        );
        unsafe {
            (handle.fence)(handle.context);
            (handle.release)(handle.context);
        }
    }
    assert!(
        control.drive(|_, _| Ok(((), None))).is_err(),
        "Swift/native fence complete before returning"
    );
    peer.start.send(false).unwrap();
    let bytes = peer.done.join().unwrap();
    if mode == "control-terminal" {
        let text = super::decode_client_frames(&bytes);
        assert_eq!(text.matches(SUMMARY).count(), 1);
        assert!(!text.contains("CANARY") && !text.contains("https://"));
    } else {
        assert!(
            bytes.is_empty(),
            "no provider result, queued flush or reconnect on teardown"
        );
    }
}
