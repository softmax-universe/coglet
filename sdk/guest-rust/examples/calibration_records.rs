//! Run: cargo run --locked -p coglet-guest-rust --example calibration_records
use coglet_guest_rust::calibration_records::*;
use coglet_guest_rust::decision::{ChoiceAnswer, LegalMenu};
use coglet_guest_rust::score::{OrderedScore, ScoreAnswer};

fn recorded() -> Result<Collector, Error> {
    let mut records = Collector::new("demo", 2, 16384)?;
    let identity = Identity {
        scope: "demo".into(),
        question: "route".into(),
        version: "v1".into(),
    };
    let provenance = Provenance {
        recording: "synthetic/answer".into(),
        state_ref: "synthetic/state".into(),
    };
    let candidates = [("wait", ()), ("go", ())];
    let menu = LegalMenu::new(&candidates).unwrap();
    records.record_choice(
        "choice/1",
        &identity,
        &provenance,
        &menu,
        ChoiceAnswer {
            choice: "wait",
            probabilities: &[("wait", 100000), ("go", 900000)],
            confidence: 800000,
        },
    )?;
    let levels = [("low", ()), ("high", ())];
    let scale = OrderedScore::new(&levels).unwrap();
    records.record_score(
        "score/1",
        &identity,
        &provenance,
        &scale,
        ScoreAnswer {
            ordinal: 1,
            probabilities: &[("low", 500000), ("high", 500000)],
            confidence: 850000,
        },
    )?;
    Ok(records)
}
fn main() -> Result<(), Error> {
    let mut records = recorded()?;
    assert_eq!(records.export(), Err(Error::Pending));
    // Caller-supplied outcomes, not inferred from predictions or probabilities.
    for (id, label, correct) in [
        ("choice/1", Label::Choice("go".into()), false),
        ("score/1", Label::Score(1), true),
    ] {
        records.join(&Outcome {
            outcome_id: format!("outcome/{id}"),
            decision_id: id.into(),
            identity: Identity {
                scope: "demo".into(),
                question: "route".into(),
                version: "v1".into(),
            },
            recording: "synthetic/label".into(),
            label,
            correct,
        })?;
    }
    let bytes = records.export()?;
    // The receiving caller reconstructs original decisions from its recordings;
    // import cannot invent or overwrite the provenance of an unknown decision.
    let mut replay = recorded()?;
    replay.import(&bytes)?;
    assert_eq!(replay.export()?, bytes);
    assert_eq!(replay.import(&bytes), Err(Error::Duplicate));
    assert_eq!(
        Collector::new("demo", 2, 16384)?.import(&bytes),
        Err(Error::Missing)
    );
    assert_eq!(recorded()?.import(b"{\"format\":true}"), Err(Error::Json));
    // Printing is an explicit example action; the collector does no I/O.
    println!("{}", String::from_utf8(bytes).unwrap());
    Ok(())
}
