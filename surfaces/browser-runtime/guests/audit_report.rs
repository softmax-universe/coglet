//! Closed measured-report body shared by the face and parent. Missing counts are errors.
use serde::{Deserialize, Serialize};
pub const MAX_BYTES: usize = 4096;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    measured_turns: u32,
    covered_sources: u16,
    unavailable_metrics: Vec<Unavailable>,
    patches_verified: u16,
    patches_unverified: u16,
    scheduled_receipts: u16,
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Unavailable {
    TurnAge,
    PromptBytes,
    ModelRounds,
    ReplyClass,
    HeardShape,
    CogentSync,
}
impl Report {
    pub fn valid(&self) -> bool {
        let unavailable = &self.unavailable_metrics;
        unavailable.len() <= 6
            && !unavailable
                .iter()
                .enumerate()
                .any(|(i, m)| unavailable[..i].contains(m))
    }
}
