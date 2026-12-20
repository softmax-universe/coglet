//! Payload-free numeric runtime telemetry for the trusted-local console export:
//! provider-reported tokens/minute per target and hub process CPU/RSS. Nothing
//! here is a wire method, grant, or authority. Unknown stays `null`, never zero.
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Duration};

/// Trailing window used for the tokens-per-minute rate.
const WINDOW: Duration = Duration::from_secs(60);
/// Hard bound per target so a flood of turns cannot grow the ring.
const MAX_SAMPLES: usize = 256;

/// Rolling provider-token ledger for one target. Elapsed time is the trusted
/// monotonic router clock, never a peer-supplied value.
#[derive(Default)]
pub(super) struct TokenWindow {
    samples: VecDeque<(Duration, u64)>,
}
impl TokenWindow {
    pub(super) fn record(&mut self, now: Duration, tokens: u64) {
        self.prune(now);
        self.samples.push_back((now, tokens));
        while self.samples.len() > MAX_SAMPLES {
            self.samples.pop_front();
        }
    }
    fn prune(&mut self, now: Duration) {
        while self
            .samples
            .front()
            .is_some_and(|(at, _)| now.saturating_sub(*at) > WINDOW)
        {
            self.samples.pop_front();
        }
    }
    /// `None` until a provider usage sample was ever recorded; afterwards the
    /// sum of tokens inside the trailing minute (an honest zero when idle).
    pub(super) fn per_minute(&mut self, now: Duration, ever: bool) -> Option<u64> {
        self.prune(now);
        ever.then(|| self.samples.iter().map(|(_, t)| *t).sum())
    }
}

/// Process CPU/RSS sampler. CPU is the delta of process CPU time over wall
/// time between two exports, so the first sample reports `null`.
#[derive(Default)]
pub(super) struct ProcessSampler {
    last: Option<(Duration, Duration)>,
}
impl ProcessSampler {
    pub(super) fn sample(&mut self, now: Duration) -> Value {
        let cpu = process_cpu_time();
        let cpu_pct = match (self.last, cpu) {
            (Some((then, used_then)), Some(used)) if now > then => {
                let wall = (now - then).as_secs_f64();
                let used = used.saturating_sub(used_then).as_secs_f64();
                Some(((used / wall) * 1000.0).round() / 10.0)
            }
            _ => None,
        };
        if let Some(used) = cpu {
            self.last = Some((now, used));
        }
        json!({"cpu_pct":cpu_pct,"rss_bytes":process_rss_bytes()})
    }
}

#[cfg(target_os = "linux")]
fn process_cpu_time() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // Field 2 (comm) may contain spaces; fields 14/15 (utime/stime) follow it.
    let rest = &stat[stat.rfind(')')? + 2..];
    let mut fields = rest.split(' ');
    let utime: u64 = fields.nth(11)?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    (ticks > 0).then(|| Duration::from_secs_f64((utime + stime) as f64 / ticks as f64))
}
#[cfg(not(target_os = "linux"))]
fn process_cpu_time() -> Option<Duration> {
    None
}

#[cfg(target_os = "linux")]
fn process_rss_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kib: u64 = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))?
        .trim()
        .strip_suffix("kB")?
        .trim()
        .parse()
        .ok()?;
    kib.checked_mul(1024)
}
#[cfg(not(target_os = "linux"))]
fn process_rss_bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rate_is_unknown_until_sampled_then_counts_only_the_trailing_minute() {
        let mut w = TokenWindow::default();
        assert_eq!(w.per_minute(Duration::from_secs(5), false), None);
        w.record(Duration::from_secs(10), 100);
        w.record(Duration::from_secs(40), 50);
        assert_eq!(w.per_minute(Duration::from_secs(50), true), Some(150));
        // The first sample ages out after 60s; idle after both age out is 0.
        assert_eq!(w.per_minute(Duration::from_secs(80), true), Some(50));
        assert_eq!(w.per_minute(Duration::from_secs(200), true), Some(0));
    }
    #[test]
    fn ring_is_bounded() {
        let mut w = TokenWindow::default();
        for i in 0..1000u64 {
            w.record(Duration::from_millis(i), 1);
        }
        assert_eq!(w.samples.len(), MAX_SAMPLES);
    }
    #[test]
    fn first_cpu_sample_is_null_and_rss_is_finite_when_present() {
        let mut s = ProcessSampler::default();
        let first = s.sample(Duration::from_secs(1));
        assert!(first["cpu_pct"].is_null());
        if cfg!(target_os = "linux") {
            assert!(first["rss_bytes"].as_u64().unwrap() > 0);
            let mut x = 0u64;
            for i in 0..50_000_000u64 {
                x = x.wrapping_add(i ^ (x >> 3));
            }
            std::hint::black_box(x);
            let second = s.sample(Duration::from_secs(2));
            assert!(second["cpu_pct"].as_f64().unwrap() >= 0.0);
        }
    }
}
