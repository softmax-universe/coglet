//! Prove the SDK's offline fixture is the existing host journal representation.
//! This is deterministic fixture coverage, not provider evidence.
use coglet_llm::decide::*;
use std::collections::BTreeMap;

struct FixtureBackend;
impl Backend for FixtureBackend {
    fn answer(&self, _: &str, _: &[StatePart], _: &Question) -> Result<(Answer, Usage)> {
        Ok((
            Answer::Choice {
                choice: "east".into(),
                probabilities: BTreeMap::from([
                    ("east".into(), Probability::new(800_000)?),
                    ("wait".into(), Probability::new(200_000)?),
                ]),
                confidence: Probability::new(800_000)?,
            },
            Usage {
                input_tokens: 12,
                cost_microunits: 0,
            },
        ))
    }
}

#[test]
fn sdk_fixture_matches_host_recorded_choice_bytes() {
    let request = DecideAsk {
        id: "offline-fixture".into(),
        model: "fixture-only".into(),
        state: vec![StatePart::Text("offline test state".into())],
        questions: BTreeMap::from([(
            "move".into(),
            Question::Choice {
                instructions: "select a legal move".into(),
                options: vec!["wait".into(), "east".into()],
            },
        )]),
    };
    let mut journal = Journal::open(":memory:").unwrap();
    let result = journal.ask(&request, &FixtureBackend).unwrap();
    result.validate(&request).unwrap();
    let bytes = journal.replay_bytes(&request).unwrap();
    let fixture: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../sdk/surface-rust/tests/fixtures/recorded_choice.json"
    ))
    .unwrap();
    // Value reserialization gives the canonical compact, sorted-key host bytes.
    assert_eq!(bytes, serde_json::to_vec(&fixture).unwrap());
    assert_eq!(journal.replay(&request).unwrap(), result);
}
