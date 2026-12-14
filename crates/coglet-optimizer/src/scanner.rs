//! A scanner can recommend work, never execute or install it.
use crate::stall::{Stall, StallThresholds};
use serde::{Deserialize, Serialize};
pub const MAX_SLICE_BYTES: usize = 32 * 1024;
pub const MAX_STEPS: usize = 60;
pub const MAX_STEP_BYTES: usize = 2048;
pub const MAX_VERDICT_BYTES: usize = 8192;
pub const MIN_COOLDOWN: u32 = 20;
pub const MAX_COOLDOWN: u32 = 2000;

/// Only construction can populate the slice, so even a backend that serializes
/// the entire value cannot accidentally receive an unbounded episode.
#[derive(Debug, Serialize)]
pub struct Slice {
    stall: Stall,
    thresholds: StallThresholds,
    steps: Vec<String>,
    may_change_thresholds: bool,
}
impl Slice {
    /// Input is newest first. Consume at most MAX_STEPS entries, including
    /// empty/oversized ones, rather than traversing an arbitrary iterator.
    pub fn new(
        stall: Stall,
        thresholds: StallThresholds,
        steps: impl IntoIterator<Item = String>,
        may_change_thresholds: bool,
    ) -> Self {
        let mut result = Self {
            stall,
            thresholds,
            steps: Vec::new(),
            may_change_thresholds,
        };
        for mut step in steps.into_iter().take(MAX_STEPS) {
            let mut end = step.len().min(MAX_STEP_BYTES);
            while !step.is_char_boundary(end) {
                end -= 1;
            }
            step.truncate(end);
            result.steps.push(step);
            if serde_json::to_vec(&result)
                .expect("slice serialization")
                .len()
                > MAX_SLICE_BYTES
            {
                result.steps.pop();
                break;
            }
        }
        result
    }
    pub fn steps(&self) -> &[String] {
        &self.steps
    }
    pub fn stall(&self) -> Stall {
        self.stall
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum ScannerVerdict {
    Nothing {},
    ChangePolicy { brief: String },
    ChangeThresholds { lines: StallThresholds },
    Cooldown { steps: u32 },
    Escalate { reason: String },
}
pub trait Scan {
    fn scan(&mut self, slice: &Slice) -> Result<ScannerVerdict, String>;
}
#[derive(Debug, Default)]
pub struct Scanner;
impl Scanner {
    /// Transport/provider errors remain errors; they are not policy stalls.
    pub fn read(
        &mut self,
        slice: &Slice,
        backend: &mut dyn Scan,
    ) -> Result<ScannerVerdict, String> {
        Self::validate(slice, backend.scan(slice)?)
    }
    pub fn parse(slice: &Slice, bytes: &[u8]) -> Result<ScannerVerdict, String> {
        if bytes.len() > MAX_VERDICT_BYTES {
            return Err("scanner verdict too large".into());
        }
        Self::validate(
            slice,
            serde_json::from_slice(bytes).map_err(|e| e.to_string())?,
        )
    }
    fn validate(slice: &Slice, verdict: ScannerVerdict) -> Result<ScannerVerdict, String> {
        if serde_json::to_vec(&verdict)
            .map_err(|e| e.to_string())?
            .len()
            > MAX_VERDICT_BYTES
        {
            return Err("scanner verdict too large".into());
        }
        Ok(match verdict {
            ScannerVerdict::Cooldown { steps } => ScannerVerdict::Cooldown {
                steps: steps.clamp(MIN_COOLDOWN, MAX_COOLDOWN),
            },
            ScannerVerdict::ChangeThresholds { lines }
                if !slice.may_change_thresholds || !lines.valid() =>
            {
                ScannerVerdict::Nothing {}
            }
            ScannerVerdict::ChangePolicy { ref brief } if brief.trim().is_empty() => {
                return Err("empty policy brief".into());
            }
            ScannerVerdict::Escalate { ref reason } if reason.trim().is_empty() => {
                return Err("empty escalation".into());
            }
            other => other,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::stall::StallKind;
    fn slice(allowed: bool) -> Slice {
        Slice::new(
            Stall {
                kind: StallKind::SameSituation,
                count: 5,
                step: 5,
                goal_id: 1,
            },
            StallThresholds::default(),
            [],
            allowed,
        )
    }
    #[test]
    fn bounded_bytes_entries_and_iterator_consumption() {
        let mut count = 0;
        let s = Slice::new(
            slice(true).stall,
            StallThresholds::default(),
            std::iter::from_fn(|| {
                count += 1;
                Some("\"\n😀".repeat(1000))
            }),
            true,
        );
        assert!(count <= MAX_STEPS);
        assert!(serde_json::to_vec(&s).unwrap().len() <= MAX_SLICE_BYTES);
        assert!(s.steps().iter().all(|s| s.len() <= MAX_STEP_BYTES));
        let s = Slice::new(
            s.stall,
            s.thresholds,
            std::iter::repeat_n(String::new(), 1000),
            true,
        );
        assert_eq!(s.steps.len(), MAX_STEPS);
    }
    #[test]
    fn all_verdicts_and_cooldown_boundaries() {
        for (n, expected) in [
            (0, 20),
            (19, 20),
            (20, 20),
            (500, 500),
            (2000, 2000),
            (u32::MAX, 2000),
        ] {
            assert_eq!(
                Scanner::validate(&slice(true), ScannerVerdict::Cooldown { steps: n }).unwrap(),
                ScannerVerdict::Cooldown { steps: expected }
            );
        }
        for v in [
            ScannerVerdict::Nothing {},
            ScannerVerdict::ChangePolicy {
                brief: "fix".into(),
            },
            ScannerVerdict::Escalate {
                reason: "unknown".into(),
            },
            ScannerVerdict::ChangeThresholds {
                lines: StallThresholds::default(),
            },
        ] {
            assert_eq!(
                Scanner::parse(&slice(true), &serde_json::to_vec(&v).unwrap()).unwrap(),
                v
            );
        }
        assert_eq!(
            Scanner::validate(
                &slice(false),
                ScannerVerdict::ChangeThresholds {
                    lines: StallThresholds::default()
                }
            )
            .unwrap(),
            ScannerVerdict::Nothing {}
        );
        assert_eq!(
            Scanner::validate(
                &slice(true),
                ScannerVerdict::ChangeThresholds {
                    lines: StallThresholds {
                        same_situation: 1,
                        ..StallThresholds::default()
                    }
                }
            )
            .unwrap(),
            ScannerVerdict::Nothing {}
        );
    }
    #[test]
    fn malformed_unknown_duplicate_and_large_replies_refuse() {
        for json in [
            r#"{"kind":"Nothing","extra":1}"#,
            r#"{"kind":"Cooldown","steps":2,"steps":3}"#,
            r#"{"kind":"Cooldown","steps":-1}"#,
            r#"{"kind":"ChangePolicy","brief":""}"#,
            r#"{"kind":"Escalate","reason":" "}"#,
            r#"{"kind":"Other"}"#,
        ] {
            assert!(
                Scanner::parse(&slice(true), json.as_bytes()).is_err(),
                "{json}"
            );
        }
        assert!(Scanner::parse(&slice(true), &vec![b' '; MAX_VERDICT_BYTES + 1]).is_err());
        for mut v in [
            serde_json::json!({"kind":"ChangePolicy","brief":"x"}),
            serde_json::json!({"kind":"Escalate","reason":"x"}),
            serde_json::json!({"kind":"ChangeThresholds","lines":StallThresholds::default()}),
            serde_json::json!({"kind":"Cooldown","steps":20}),
        ] {
            v["extra"] = 1.into();
            assert!(Scanner::parse(&slice(true), &serde_json::to_vec(&v).unwrap()).is_err());
        }
    }
}
