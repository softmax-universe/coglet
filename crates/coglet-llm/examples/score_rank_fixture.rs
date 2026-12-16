//! Explicit offline synthetic host-recording fixture; never discovers data.
use coglet_llm::decide::*;
use std::{collections::BTreeMap, path::PathBuf};

struct RecordedFixture(u8);
impl Backend for RecordedFixture {
    fn answer(&self, _: &str, _: &[StatePart], question: &Question) -> Result<(Answer, Usage)> {
        let Question::Score { levels, .. } = question else {
            return Err(Error::InvalidRequest);
        };
        // Deliberately not argmax. The recorded ordinal is authoritative.
        let probabilities = levels
            .iter()
            .enumerate()
            .map(|(i, label)| {
                (
                    label.clone(),
                    Probability::new(if i == 0 { 1_000_000 } else { 0 }).unwrap(),
                )
            })
            .collect();
        let score = if self.0 == 0 {
            if levels.len() == 4 {
                2
            } else {
                1
            }
        } else {
            0
        };
        Ok((
            Answer::Score {
                score,
                probabilities,
                confidence: Probability::new(800_000)?,
            },
            Usage::default(),
        ))
    }
}

fn main() {
    let directory = PathBuf::from(std::env::args_os().nth(1).expect("NEW fixture directory"));
    std::fs::create_dir(&directory).expect("directory must not exist");
    for (candidate, ordinal) in [("alpha", 0), ("beta", 1)] {
        let request = DecideAsk {
            id: candidate.into(),
            model: "offline-synthetic-fixture".into(),
            state: vec![StatePart::Text("public synthetic fixture".into())],
            questions: BTreeMap::from([
                (
                    "quality".into(),
                    Question::Score {
                        instructions: "Synthetic quality".into(),
                        levels: vec!["q0".into(), "q1".into(), "q2".into(), "q3".into()],
                    },
                ),
                (
                    "cost".into(),
                    Question::Score {
                        instructions: "Synthetic cost".into(),
                        levels: vec!["c0".into(), "c1".into(), "c2".into()],
                    },
                ),
            ]),
        };
        let mut journal = Journal::open(directory.join(format!("{candidate}.sqlite"))).unwrap();
        journal.ask(&request, &RecordedFixture(ordinal)).unwrap();
        let raw = journal.replay_bytes(&request).unwrap();
        std::fs::write(directory.join(format!("{candidate}.json")), raw).unwrap();
    }
}
