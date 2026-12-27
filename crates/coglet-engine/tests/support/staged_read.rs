// Shared by the `staged_read` tests of the WAMR and Wasmtime engines, which `include!` it.
// The includer imports its engine and `COMPUTE_MODE`, and defines `engine()`.
use coglet_engine::{
    Engine, Error, GuestMemory, Host, Instance, Limits, Result, StepBudget, StepInput,
};
use std::time::{Duration, Instant};
const READ: &str = include_str!("../../../../conformance/abi-1.2/read.wat");
const BAD: &str = include_str!("../../../../conformance/abi-1.2/read-invalid-pointer.wat");
const MIXED: &str = include_str!("../../../../conformance/abi-1.2/read-and-db.wat");
fn limits() -> Limits {
    Limits {
        compute_mode: COMPUTE_MODE.into(),
        compute: 10000,
        memory_pages: 2,
        host_bytes: 4096,
        runtime_bytes: 8 * 1024 * 1024,
        stack_bytes: 64 * 1024,
        deadline: Instant::now() + Duration::from_secs(30),
    }
}
fn input() -> StepInput {
    StepInput {
        events: vec![0x81, 0xa0],
        step: 0,
        logical_time: 0,
        seed: 0,
    }
}
#[derive(Default)]
struct StagingHost {
    copied: Vec<Vec<u8>>,
    code: u32,
}
impl Host for StagingHost {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        args: &[u64],
        memory: &mut dyn GuestMemory,
        _: &mut StepBudget,
    ) -> Result<u32> {
        assert_eq!((module, name), ("coglet_v0", "read"));
        assert_eq!(args.len(), 2);
        let bytes = memory.read(args[0] as u32, args[1] as u32)?;
        self.copied.push(bytes);
        Ok(self.code)
    }
}
#[test]
fn read_requires_explicit_profile_and_cannot_compose_db() {
    let bytes = wat::parse_str(READ).unwrap();
    assert!(matches!(
        engine().load(&bytes, &limits()),
        Err(Error::UnqualifiedModule)
    ));
    assert!(matches!(
        engine().allow_db().load(&bytes, &limits()),
        Err(Error::UnqualifiedModule)
    ));
    let enabled = engine().allow_read();
    let module = enabled.load(&bytes, &limits()).unwrap();
    assert!(matches!(
        engine().instantiate(&module, limits()),
        Err(Error::UnqualifiedModule)
    ));
    assert!(matches!(
        engine().allow_db().instantiate(&module, limits()),
        Err(Error::UnqualifiedModule)
    ));
    assert!(matches!(
        enabled.allow_db().load(&bytes, &limits()),
        Err(Error::UnqualifiedModule)
    ));
    assert!(matches!(
        enabled.load(&wat::parse_str(MIXED).unwrap(), &limits()),
        Err(Error::UnqualifiedModule)
    ));
}
#[test]
fn actual_read_guest_copies_request_and_reexecutes_without_adapter() {
    let engine = engine().allow_read();
    let bytes = wat::parse_str(READ).unwrap();
    let module = engine.load(&bytes, &limits()).unwrap();
    for _ in 0..2 {
        // A fresh host proves the engine retains no previous request/result state.
        let mut host = StagingHost::default();
        let out = engine
            .instantiate(&module, limits())
            .unwrap()
            .handle(input(), &mut host);
        assert_eq!(out.result, Ok(()));
        assert_eq!(host.copied, vec![b"abc".to_vec()]);
        assert_eq!(out.host_bytes_used, 5);
        assert!(out.compute_used > 0);
    }
}
#[test]
fn invalid_read_pointer_cannot_stage_bytes() {
    let engine = engine().allow_read();
    let module = engine
        .load(&wat::parse_str(BAD).unwrap(), &limits())
        .unwrap();
    let mut host = StagingHost::default();
    let out = engine
        .instantiate(&module, limits())
        .unwrap()
        .handle(input(), &mut host);
    assert_eq!(out.result, Err(Error::InvalidPointer));
    assert!(host.copied.is_empty());
}
#[test]
fn read_return_is_staging_status_not_completion() {
    let engine = engine().allow_read();
    let module = engine
        .load(&wat::parse_str(READ).unwrap(), &limits())
        .unwrap();
    for code in 1..=4 {
        let mut host = StagingHost {
            code,
            ..Default::default()
        };
        let out = engine
            .instantiate(&module, limits())
            .unwrap()
            .handle(input(), &mut host);
        assert_eq!(out.result, Err(Error::GuestReturn(code)));
        assert_eq!(host.copied.len(), 1);
    }
}
