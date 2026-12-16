//! Run: cargo run --locked -p coglet-surface-rust --example calibration_records
//! Synthetic caller-owned data only; no network, model, journal access or files.
use coglet_surface_rust::calibration_records::{Collector, Error, Identity, Label};
use coglet_surface_rust::decision::ChoiceAnswer;
use coglet_surface_rust::score::{Score, ScoreAnswer};

fn main() {
    let identity = Identity {
        scope: "example/caller".into(),
        question: "route".into(),
        version: "v1".into(),
    };
    let mut records = Collector::new(&identity.scope, 2).unwrap();
    records
        .record_choice(
            "choice:1",
            &identity,
            "journal:10",
            &[("wait", ()), ("move", ())],
            Ok(ChoiceAnswer {
                choice: "move",
                confidence: 800_000,
                probabilities: &[("move", 800_000), ("wait", 200_000)],
            }),
        )
        .unwrap();
    let score_identity = Identity {
        question: "urgency".into(),
        ..identity.clone()
    };
    let levels = ["low", "high"];
    let score = Score::new(&levels).unwrap();
    records
        .record_score(
            "score:1",
            &score_identity,
            "journal:11",
            &score,
            Ok(ScoreAnswer {
                selected: "high",
                confidence: 850_000,
                distribution: &[("low", 150_000), ("high", 850_000)],
            }),
        )
        .unwrap();
    assert_eq!(records.export(), Err(Error::Incomplete));
    assert_eq!(
        records.join(
            "absent",
            &identity,
            "missing",
            "human:1",
            Label::Choice {
                label: "wait".into()
            }
        ),
        Err(Error::MissingDecision)
    );
    assert_eq!(
        records.join(
            "choice:1",
            &score_identity,
            "wrong-question",
            "human:1",
            Label::Choice {
                label: "wait".into()
            }
        ),
        Err(Error::Mismatch)
    );
    records
        .join(
            "choice:1",
            &identity,
            "outcome:1",
            "human:corrected",
            Label::Choice {
                label: "wait".into(),
            },
        )
        .unwrap();
    assert_eq!(
        records.join(
            "score:1",
            &score_identity,
            "wrong-kind",
            "human:2",
            Label::Choice {
                label: "high".into()
            }
        ),
        Err(Error::Mismatch)
    );
    records
        .join(
            "score:1",
            &score_identity,
            "outcome:2",
            "caller:observed",
            Label::Score {
                label: "high".into(),
            },
        )
        .unwrap();
    let export = records.export().unwrap();
    let mut replay = Collector::new(&identity.scope, 2).unwrap();
    assert_eq!(replay.import(b"{\"format\":true}"), Err(Error::Malformed));
    assert!(replay.is_empty());
    replay.import(&export).unwrap();
    assert_eq!(replay.export().unwrap(), export);
    assert!(replay.import(&export).is_err());
    assert_eq!(replay.export().unwrap(), export);
    println!("{}", std::str::from_utf8(&export).unwrap());
    println!(
        "2 records joined and replayed; incomplete, missing, identity, type, malformed and duplicate refusals verified"
    );
}
