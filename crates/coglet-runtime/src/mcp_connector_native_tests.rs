// macOS-only tests exercise real CoreFoundation values and Security objects,
// not Rust stand-ins for type IDs or signing-information dictionaries.
use super::*;
#[test]
fn actual_socket_ownership_rejects_queued_or_wrong_process_then_accepts_owned_peer() {
    use std::os::unix::net::{UnixListener, UnixStream};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("owner.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let client = UnixStream::connect(path).unwrap();
    let pid = unsafe { libc::getpid() };
    // Same PID owns the listener, but NOT the queued accepted socket.
    assert_eq!(unsafe { coglet_mcp_peer_owns_socket(client.as_raw_fd(), pid) }, 0);
    let (peer, _) = listener.accept().unwrap();
    assert_eq!(unsafe { coglet_mcp_peer_owns_socket(client.as_raw_fd(), pid) }, 1);
    assert_eq!(unsafe { coglet_mcp_peer_owns_socket(client.as_raw_fd(), 1) }, 0);
    drop(peer);
    assert_eq!(unsafe { coglet_mcp_peer_owns_socket(client.as_raw_fd(), pid) }, 0);
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFNumberCreate(allocator: CF, kind: i32, value: *const c_void) -> CF;
    static kCFBooleanTrue: CF;
}
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecCodeCopySelf(flags: u32, result: *mut CF) -> i32;
}
fn number(value: i64) -> Owned {
    Owned::new(unsafe { CFNumberCreate(std::ptr::null(), 4, (&value as *const i64).cast()) })
        .unwrap()
}
fn info(flags: CF, entitlements: Option<CF>) -> Owned {
    let mut keys = vec![unsafe { kSecCodeInfoFlags }];
    let mut values = vec![flags];
    if let Some(value) = entitlements {
        keys.push(unsafe { kSecCodeInfoEntitlementsDict });
        values.push(value);
    }
    dictionary(&keys, &values).unwrap()
}
#[test]
fn real_cf_empty_or_absent_entitlements_accept_hardened_runtime() {
    let flags = number(0x10000);
    let empty = dictionary(&[], &[]).unwrap();
    for entitlements in [None, Some(empty.0)] {
        let details = info(flags.0, entitlements);
        for app in [false, true] {
            assert!(signing_policy(details.0, app).is_ok());
        }
    }
}
#[test]
fn real_cf_unknown_types_missing_runtime_and_any_entitlement_fail_closed() {
    let flags = number(0x10000);
    let text = string("not a number or entitlement dictionary").unwrap();
    let key = string("com.apple.security.get-task-allow").unwrap();
    let populated = dictionary(&[key.0], &[unsafe { kCFBooleanTrue }]).unwrap();
    for app in [false, true] {
        for entitlement in [text.0, unsafe { kCFBooleanTrue }, populated.0] {
            assert!(signing_policy(info(flags.0, Some(entitlement)).0, app).is_err());
        }
        for raw in [text.0, unsafe { kCFBooleanTrue }] {
            assert!(signing_policy(info(raw, None).0, app).is_err());
        }
        for value in [0, -1, 0x100000000i64 + 0x10000] {
            let bad = number(value);
            assert!(signing_policy(info(bad.0, None).0, app).is_err());
        }
        assert!(signing_policy(dictionary(&[], &[]).unwrap().0, app).is_err());
        assert!(signing_policy(text.0, app).is_err());
    }
}
#[test]
fn actual_security_code_object_cannot_match_helper_identifier() {
    // A cargo test binary is never the product's SoftmaxMCPHost. This reaches
    // Security.framework with actual code objects rather than mocking status.
    let code = Owned::copied(|out| unsafe { SecCodeCopySelf(0, out) }).unwrap();
    let text = string("anchor apple generic and identifier \"SoftmaxMCPHost\"").unwrap();
    let requirement =
        Owned::copied(|out| unsafe { SecRequirementCreateWithString(text.0, 0, out) }).unwrap();
    assert_ne!(unsafe { SecCodeCheckValidity(code.0, 0, requirement.0) }, 0);
}
