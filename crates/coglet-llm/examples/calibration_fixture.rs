//! Generate a NEW synthetic local fixture, never discover or open private data.
use coglet_llm::decide::*;
use serde_json::json;
use std::{collections::BTreeMap, path::PathBuf};

fn main() {
    let directory = PathBuf::from(std::env::args_os().nth(1).expect("new fixture directory"));
    std::fs::create_dir(&directory).expect("directory must not already exist");
    let request = DecideAsk {
        id: "synthetic-call-1".into(),
        model: "mock-system-one".into(),
        state: vec![StatePart::Text("synthetic fixture only".into())],
        questions: BTreeMap::from([(
            "interrupt".into(),
            Question::Noul {
                instructions: "Synthetic interruption?".into(),
            },
        )]),
    };
    {
        let mut journal = Journal::open(directory.join("mock.sqlite")).unwrap();
        journal.ask(&request, &MockBackend).unwrap();
    } // Close/checkpoint before the read-only export; no WAL/SHM inputs.
    let manifest = json!([{
        "request": {
            "id":request.id,"model":request.model,
            "state":[{"text":"synthetic fixture only"}],
            "questions":{"interrupt":{"kind":"noul","instructions":"Synthetic interruption?"}}
        },
        "questions":{"interrupt":"example.interrupt.v1"}
    }]);
    std::fs::write(directory.join("requests.json"), manifest.to_string()).unwrap();
    // Outcomes must be labeled externally; unknown is not an incorrect answer.
    std::fs::write(directory.join("outcomes.jsonl"), b"").unwrap();
}
