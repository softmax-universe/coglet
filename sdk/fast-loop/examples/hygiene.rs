//! Run: cargo run --locked -p coglet-fast-loop --example hygiene
//! Offline caller orchestration: no provider, host actions, or wire effects.
use coglet_fast_loop::{
    Budget,
    hygiene::{Recall, Refusal, ReplyDecision, Think},
};
use serde_json::json;

fn main() {
    let mut think = Think::new(Budget::new(100_000));
    let mut dispatched = Vec::new();
    // A scripted slow-path reply proposes two identical calls. Check BEFORE execution.
    for args in [json!({"query":"missing"}), json!({"query":"missing"})] {
        think.charge_thinking(10).unwrap();
        match think.admit_tool("recall", &args) {
            Ok(()) => {
                dispatched.push(args);
                let local_results: Vec<String> = Vec::new();
                match think.recall(&local_results).unwrap() {
                    Recall::FoundNothing => println!("Recall found nothing."),
                    Recall::Found(items) => println!("Found {} items", items.len()),
                }
            }
            Err(Refusal::DuplicateTool) => println!("Identical call refused; not dispatched."),
            Err(other) => panic!("think refused: {other:?}"),
        }
    }
    assert_eq!(dispatched.len(), 1);
    // Accumulate streaming chunks before checking; stop remains latched for this think.
    let mut reply = String::new();
    for chunk in ["checking ", "checking ", "checking "] {
        reply.push_str(chunk);
        if think.check_reply(&reply).unwrap() == ReplyDecision::Stop {
            println!("Repeated short reply stopped.");
            break;
        }
    }
    assert!(think.stopped());
    assert_eq!(
        think.admit_tool("recall", &json!({"query":"other"})),
        Err(Refusal::Stopped)
    );
    // An explicit new think is the only reset. Its budget is supplied by the caller.
    let mut next_think = Think::new(Budget::new(100_000));
    next_think
        .admit_tool("recall", &json!({"query":"missing"}))
        .unwrap();
}
