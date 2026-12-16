//! Caller-owned grid controller: screen legal moves for usefulness, then choose.
//! Recorded values only; this example never calls a model or executes a move.
use coglet_guest_rust::decision::{ChoiceAnswer, Probability, Selection};
use coglet_guest_rust::noul_screen::{NoulReply, screen_menu};

fn main() {
    // Complete legal actions prepared from the caller's own board observation.
    let legal = [("wait", [0, 0]), ("west", [-1, 0]), ("east", [1, 0])];
    // Caller recorded one atomic "is this move useful?" Noul per exact label.
    let recorded = [
        NoulReply {
            id: "wait",
            answer: Ok(900_000),
        },
        NoulReply {
            id: "west",
            answer: Ok(100_000),
        },
        NoulReply {
            id: "east",
            answer: Ok(850_000),
        },
    ];
    let threshold = Probability::new(800_000).unwrap();
    let screened = screen_menu(&legal, &recorded, threshold).unwrap();
    assert_eq!(screened.labels().collect::<Vec<_>>(), ["wait", "east"]);
    // Separately prepared/recorded Choice refers ONLY to the screened labels.
    let distribution = [("wait", 200_000), ("east", 800_000)];
    let answer = ChoiceAnswer {
        choice: "east",
        probabilities: &distribution,
        confidence: 900_000,
    };
    match screened.select(Ok(answer), threshold) {
        Selection::Selected(candidate) => assert!(std::ptr::eq(candidate, &legal[2].1)),
        Selection::Fallback(reason) => panic!("caller must escalate: {reason:?}"),
    }
    // Failed batch, zero/one survivor or low-confidence Choice must escalate.
    // Neither screen nor Choice supplies grants: recheck before caller execution.
}
