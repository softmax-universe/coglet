//! Bounded local recorded-pair exporter; see ../PAIRED_CHOICE_EXPORT.md.
use coglet_surface_rust::decision::ChoiceAnswer;
use coglet_surface_rust::paired_choice_eval::{
    ChoicePair, MAX_BYTES, MAX_PAIRS, RecordedChoice, collect,
};
use serde::Deserialize;
use std::fs::File;
use std::io::{Read, Write};

// These are local file DTOs, not a new wire/SDK schema. No field is defaulted.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    correct: String,
    forward: Presentation,
    reverse: Presentation,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Presentation {
    case_id: String,
    input: Vec<u8>,
    candidates: Vec<String>,
    answer: Answer,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    choice: String,
    confidence: u32,
    probabilities: Vec<(String, u32)>,
}

struct Borrowed<'a> {
    candidates: Vec<(&'a str, ())>,
    probabilities: Vec<(&'a str, u32)>,
}

impl<'a> Borrowed<'a> {
    fn new(p: &'a Presentation) -> Result<Self, ()> {
        // Bound projection work before allocating secondary arrays. All semantic
        // validation (including menu reversal and answer legality) stays in collect.
        if p.candidates.len() > 255 || p.answer.probabilities.len() > 255 {
            return Err(());
        }
        Ok(Self {
            candidates: p.candidates.iter().map(|s| (s.as_str(), ())).collect(),
            probabilities: p
                .answer
                .probabilities
                .iter()
                .map(|(s, n)| (s.as_str(), *n))
                .collect(),
        })
    }

    fn record(&'a self, p: &'a Presentation) -> RecordedChoice<'a, ()> {
        RecordedChoice {
            case_id: &p.case_id,
            input: &p.input,
            candidates: &self.candidates,
            answer: Ok(ChoiceAnswer {
                choice: &p.answer.choice,
                confidence: p.answer.confidence,
                probabilities: &self.probabilities,
            }),
        }
    }
}

fn export() -> Result<String, ()> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or(())?;
    if args.next().is_some() {
        return Err(());
    }
    let file = File::open(path).map_err(|_| ())?;
    let metadata = file.metadata().map_err(|_| ())?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES as u64 {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() > MAX_BYTES {
        return Err(());
    }
    // Typed structs reject duplicate/unknown fields, missing fields, non-integer
    // numbers and malformed JSON. Serde's default finite nesting limit remains on.
    let pairs: Vec<Pair> = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if pairs.is_empty() || pairs.len() > MAX_PAIRS {
        return Err(());
    }
    let borrowed: Vec<_> = pairs
        .iter()
        .map(|p| Ok((Borrowed::new(&p.forward)?, Borrowed::new(&p.reverse)?)))
        .collect::<Result<_, ()>>()?;
    let trials: Vec<_> = pairs
        .iter()
        .zip(&borrowed)
        .map(|(p, (f, r))| ChoicePair {
            forward: f.record(&p.forward),
            reverse: r.record(&p.reverse),
            correct: &p.correct,
        })
        .collect();
    // The shipped SDK symbol is collect, not collect_pairs. It validates the
    // entire batch and emits only the existing five-field offline report rows.
    collect(&trials).map_err(|_| ())
}

fn main() {
    let result = export().and_then(|jsonl| {
        std::io::stdout()
            .lock()
            .write_all(jsonl.as_bytes())
            .map_err(|_| ())
    });
    if result.is_err() {
        // Never print paths, input bytes, serde errors, or recorded answers.
        eprintln!("paired_choice_export: refused");
        std::process::exit(1);
    }
}
