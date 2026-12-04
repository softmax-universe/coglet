#![cfg(feature = "async-read")]
use coglet_guest_rust::{Context, Host, HostError, Operation, ReadRequest};
struct Recorder {
    code: i32,
    calls: Vec<Vec<u8>>,
}
impl Host for Recorder {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        panic!("read is not an old operation")
    }
    fn stage_read(&mut self, bytes: &[u8]) -> i32 {
        self.calls.push(bytes.to_vec());
        self.code
    }
}
fn request() -> ReadRequest {
    serde_json::from_str(include_str!("../../../conformance/abi-1.2/request.json")).unwrap()
}
#[test]
fn sdk_stages_typed_request_and_preserves_return_codes() {
    let expected = [
        Ok(()),
        Err(HostError::InvalidArgument),
        Err(HostError::PermissionDenied),
        Err(HostError::ResourceExhausted),
        Err(HostError::Conflict),
        Err(HostError::Reserved(5)),
    ];
    for (code, result) in expected.into_iter().enumerate() {
        let mut host = Recorder {
            code: code as i32,
            calls: vec![],
        };
        assert_eq!(Context::new(&mut host, 0, 0, 0).read(&request()), result);
        assert_eq!(host.calls.len(), 1);
        assert_eq!(host.calls[0], request().encode().unwrap());
    }
}
#[test]
fn invalid_request_never_enters_host() {
    let mut host = Recorder {
        code: 0,
        calls: vec![],
    };
    let mut req = request();
    req.id = "invalid".into();
    assert!(Context::new(&mut host, 0, 0, 0).read(&req).is_err());
    assert!(host.calls.is_empty());
}
#[test]
fn existing_hosts_deny_read_even_when_sdk_feature_is_present() {
    struct OldHost;
    impl Host for OldHost {
        fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
            panic!("read must not tunnel through an old import")
        }
    }
    assert_eq!(
        Context::new(&mut OldHost, 0, 0, 0).read(&request()),
        Err(HostError::PermissionDenied)
    );
}
