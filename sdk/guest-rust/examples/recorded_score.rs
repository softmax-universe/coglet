use coglet_guest_rust::{
    decision::Probability,
    recorded_score::route_recorded_score,
    score::{OrderedScore, ScoreRoute},
};
fn main() {
    // Hand-authored host result_json shape; no provider provenance claimed.
    let bytes = include_bytes!("fixtures/recorded_score.json");
    let legal_options = [("low", "hold"), ("high", "notify")];
    let scale = OrderedScore::new(&legal_options).unwrap();
    let selected = route_recorded_score(
        Ok(bytes),
        "risk",
        &scale,
        Probability::new(800_000).unwrap(),
    )
    .unwrap();
    match selected {
        ScoreRoute::Selected(result) => {
            assert_eq!(*result.value, "notify");
            println!(
                "offline selection: {} (ordinal {})",
                result.value, result.ordinal
            );
        }
        ScoreRoute::Fallback(reason) => panic!("explicit fallback: {reason:?}"),
    }
    // Selection only; normal freshness/legality/grant checks still gate effects.
}
