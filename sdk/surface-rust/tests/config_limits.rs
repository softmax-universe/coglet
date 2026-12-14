//! Supervisor timing bounds are checked before opening durable adapter state.

mod common;

use coglet_surface_rust::config::{HEALTH_INTERVAL_US, MAX_DEADLINE_AHEAD_US, SILENCE_TIMEOUT_US};
use coglet_surface_rust::testing::ScriptedBackend;
use coglet_surface_rust::{Config, Limits, Surface};
use common::{SURFACE, speech_config, tmpdir};

type TimingField = fn(&mut Limits) -> &mut u64;

const TIMINGS: [(&str, TimingField, u64); 4] = [
    (
        "max_deadline_ahead_us",
        |l| &mut l.max_deadline_ahead_us,
        MAX_DEADLINE_AHEAD_US,
    ),
    (
        "health_interval_us",
        |l| &mut l.health_interval_us,
        HEALTH_INTERVAL_US,
    ),
    (
        "silence_timeout_us",
        |l| &mut l.silence_timeout_us,
        SILENCE_TIMEOUT_US,
    ),
    ("stream_idle_us", |l| &mut l.stream_idle_us, 60_000_000),
];

#[test]
fn defaults_exact_ceilings_and_stricter_limits_pass() {
    Config::new(SURFACE).validate().unwrap();
    for (_, field, ceiling) in TIMINGS {
        for value in [1, ceiling - 1, ceiling] {
            let mut cfg = Config::new(SURFACE);
            *field(&mut cfg.limits) = value;
            cfg.validate().unwrap();
            let dir = tmpdir("valid-config-limits");
            let backend = ScriptedBackend::new(speech_config("text"), &[]);
            let surface = Surface::open(cfg, &dir, backend).expect("valid timing limit");
            assert!(dir.exists(), "valid construction must open durable state");
            drop(surface);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn zero_and_above_ceiling_limits_fail_before_ledger_creation() {
    for (name, field, ceiling) in TIMINGS {
        for value in [0, ceiling + 1, u64::MAX] {
            let mut cfg = Config::new(SURFACE);
            *field(&mut cfg.limits) = value;
            let error = cfg
                .validate()
                .expect_err("invalid timing must fail validation");
            assert!(error.contains(name), "{name}={value}: {error}");
            let dir = tmpdir("invalid-config-limits");
            let backend = ScriptedBackend::new(speech_config("text"), &[]);
            let result = Surface::open(cfg, &dir, backend);
            assert!(
                matches!(result, Err(ref e) if e == &error),
                "must fail config validation first"
            );
            assert!(!dir.exists(), "{name}={value} created durable state");
        }
    }
}
