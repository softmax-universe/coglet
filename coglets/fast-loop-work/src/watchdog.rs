//! Receipt-backed, goal-local rolling watchdog. Logical time is injected by runtime.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sample {
    pub at: u64,
    pub done: u64,
    pub skill: String,
    pub version: u64,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Watchdog {
    pub samples: Vec<Sample>,
    pub strikes: u8,
    pub audited: bool,
}
impl Watchdog {
    pub fn observe(&mut self, sample: Sample, steps: usize, window_us: u64) -> bool {
        if self
            .samples
            .last()
            .is_some_and(|last| sample.done > last.done)
        {
            self.samples.clear();
            self.strikes = 0;
        }
        if self.samples.len() > steps {
            self.samples.remove(0);
        }
        self.samples.push(sample);
        self.stalled(self.samples.last().unwrap().at, steps, window_us)
    }
    pub fn stalled(&self, now: u64, steps: usize, window_us: u64) -> bool {
        if self.audited {
            return false;
        }
        if self.strikes >= 3 {
            return true;
        }
        let Some(first) = self.samples.first() else {
            return false;
        };
        let last = self.samples.last().unwrap();
        self.samples.len() >= 2
            && last.done <= first.done
            && (self.samples.len() > steps || now.saturating_sub(first.at) >= window_us)
    }
}
