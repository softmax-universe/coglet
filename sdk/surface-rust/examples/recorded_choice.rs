//! Offline fixture demonstration, not provider evidence. Run:
//! cargo run --locked -p coglet-surface-rust --example recorded_choice
use coglet_surface_rust::decision::{LegalMenu, Probability, Route};
use coglet_surface_rust::recorded_choice::RecordedChoiceMenu;

fn main() {
    let candidates = [
        ("wait", String::from("hold position")),
        ("east", String::from("step east")),
    ];
    let menu = LegalMenu::new(&candidates).expect("caller supplies a valid legal menu");
    let recorded = include_bytes!("../tests/fixtures/recorded_choice.json");
    match menu.select_recorded_choice("move", Ok(recorded), Probability::new(800_000).unwrap()) {
        Route::Ready(candidate) => {
            assert!(std::ptr::eq(candidate, &candidates[1].1));
            println!("Selected caller-owned candidate: {candidate}; no effect executed");
            // Recheck current freshness, legality and grants before any effect.
        }
        Route::Escalate(reason) => {
            // Explicit refusal, not automatic selection of the first candidate.
            println!("Refused selection: {reason:?}; no effect executed");
        }
    }
}
