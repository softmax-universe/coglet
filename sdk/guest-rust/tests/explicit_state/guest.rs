use coglet_guest_rust::explicit_state::{MAX_BYTES, StateError};
use coglet_guest_rust::{Context, Event, Host, HostError, LlmRequest, coglet};
use coglet_types::Value;

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let Some(Value::Text(owner)) = events[0].payload.get("owner") else {
        return Err(HostError::InvalidArgument);
    };
    // The real WASI mount must not expose another coglet's slot through an
    // absolute host path or a parent traversal out of this guest's /data.
    for outside in [
        "/data/../peer/data/explicit_state.cbor",
        "/peer/data/explicit_state.cbor",
        "/data/../../etc/passwd",
    ] {
        assert!(std::fs::read(outside).is_err(), "outside read: {outside}");
    }
    let mut state = ctx.load_explicit_state().expect("load slot");
    if events[0].seq == 1 {
        assert!(state.is_empty(), "first wake must start without a slot");
        state.set("owner", Value::Text(owner.clone())).unwrap();
        ctx.save_explicit_state(&state).expect("stage slot");
    } else {
        assert_eq!(state.get("owner"), Some(&Value::Text(owner.clone())));
        assert!(matches!(
            state.set("owner", Value::Text("x".repeat(MAX_BYTES))),
            Err(StateError::TooLarge { .. })
        ));
    }

    let id = ctx.next_id()?;
    ctx.llm_with_explicit_state(&mut LlmRequest {
        id,
        correlation_id: events[0].correlation_id.clone(),
        capability: "llm.complete".into(),
        model: "fixture".into(),
        input: [("prompt".into(), Value::Text("original".into()))].into(),
    })
    .expect("stage LLM");
    Ok(())
}
