//! An explicit caller planning boundary; no provider or store is contacted.
use coglet_surface_rust::recall_selection::{DAY_MS, RecallQuery, RecallRecord};
use coglet_surface_rust::unbidden_recall::{CooldownState, Error, preview};

#[derive(Debug, Eq, PartialEq)]
struct PlanningContext {
    perception: String,
    // Literal observations, not instructions. Caller chooses whether to use one.
    extra_memory: Vec<(String, String)>,
}

fn replay(records: &[RecallRecord]) -> Result<(Vec<PlanningContext>, CooldownState), Error> {
    let mut state = CooldownState::new(4, 10)?;
    let mut contexts = Vec::new();
    // These inputs and acceptance decisions can be retained with a recording.
    for (now, accept) in [(100, false), (101, true), (110, true), (111, true)] {
        let perception = RecallQuery {
            text: "open door".into(),
            tags: vec![],
            seed: 42,
            limit: 1,
            forgetfulness_permille: 1000,
        };
        let mut context = PlanningContext {
            perception: perception.text.clone(),
            extra_memory: vec![],
        };
        let before = state.clone();
        if let Some(selected) = preview(records, &perception, now, &state)? {
            if accept {
                // Explicit caller acceptance into a staged planning context.
                context
                    .extra_memory
                    .push((selected.hit().id.clone(), selected.hit().text.clone()));
                // Commit only AFTER deciding to accept, never during preview.
                // If it refused, `?` discards this unpublished local context.
                state.accept(selected)?;
            } else {
                assert_eq!(state, before); // A rejected preview costs no cooldown.
            }
        }
        assert!(context.extra_memory.len() <= 1);
        contexts.push(context);
    }
    assert!(contexts[0].extra_memory.is_empty());
    assert_eq!(
        contexts[1].extra_memory,
        vec![("promise".into(), "Keep the door closed.".into())]
    );
    assert!(contexts[2].extra_memory.is_empty()); // 9ms since acceptance, not 10.
    assert_eq!(contexts[3].extra_memory, contexts[1].extra_memory); // Exact boundary.
    Ok((contexts, state))
}

pub fn main() -> Result<(), Error> {
    // The caller already authorized these snapshots for its reader. This helper
    // cannot determine permissions and never fetches any additional memories.
    let records = vec![
        RecallRecord {
            id: "promise".into(),
            text: "Keep the door closed.".into(),
            tags: vec![],
            weight_permille: 1000,
            pinned: true,
            last_used_ms: 0,
            stability_ms: DAY_MS,
        },
        RecallRecord {
            id: "weather".into(),
            text: "Rain tomorrow.".into(),
            tags: vec![],
            weight_permille: 1000,
            pinned: true,
            last_used_ms: 0,
            stability_ms: DAY_MS,
        },
    ];
    let online = replay(&records)?;
    let offline = replay(&records)?; // Same explicit inputs, no live dependencies.
    assert_eq!(online, offline);
    println!(
        "planning memories per event: {:?}; offline replay identical",
        online
            .0
            .iter()
            .map(|c| c.extra_memory.len())
            .collect::<Vec<_>>()
    );
    Ok(())
}
