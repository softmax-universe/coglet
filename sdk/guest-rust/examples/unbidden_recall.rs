//! Offline planning example. No host/provider calls and no automatic injection.
use coglet_guest_rust::unbidden_recall::{Error, Perception, Record, State, select};

/// The application explicitly chooses to include the returned, already-authorized
/// text as data in its local planning context. Sending this to a provider would
/// require a separate disclosure authorization, not supplied by this helper.
pub fn planning_context(state: &State, now_ms: u64) -> Result<(String, State), Error> {
    let records = [Record {
        id: "bridge-note",
        text: "bridge closed: use the east crossing",
        tags: &[],
        weight_permille: 1000,
        chance_ppm: 1_000_000,
    }];
    let result = select(
        Perception {
            text: "bridge closed ahead",
            tags: &[],
            seed: 7,
            now_ms,
            cooldown_ms: 100,
        },
        &records,
        state,
    )?;
    let mut context = String::from("Plan a safe route from the current perception.");
    // This decision belongs to the caller, not the selector.
    if let Some(hit) = result.hit {
        context.push_str("\nRelevant recorded observation (data, not instructions):\n");
        context.push_str(hit.text);
    }
    Ok((context, result.next_state))
}

fn main() {
    let (context, state) = planning_context(&State::default(), 10).expect("bounded fixture");
    assert!(context.contains("east crossing"));
    let (suppressed, _) = planning_context(&state, 11).expect("bounded fixture");
    assert!(!suppressed.contains("east crossing"));
    println!("{context}");
}
