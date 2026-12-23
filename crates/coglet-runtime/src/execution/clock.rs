//! Runtime-epoch continuity, independent of transport connection lifetime.
//! Linux BOOTTIME and Apple continuous time include suspension and downtime.
//! Kernel boot identities change across reboot and fail closed; civil-clock
//! guesses never renew retention. The Mac app's startup may instead expire all
//! retained authority and anchor the new boot (ADR-0070); it never estimates time.
//!
//! `ClockMode::WallAnchored` is an explicit hosted opt-in for boxes that move or
//! reboot: runtime time then advances by the wall-clock delta across a boot
//! change, never decreasing. The default `ClockMode::Device` is unchanged.
use crate::{Result, RuntimeService};
use serde::{Deserialize, Serialize};

/// Trusted native boot identity and continuous microseconds, including suspend.
/// This samples only the OS: it creates no RuntimeService anchor or authority.
/// Supervisors must durably retain and recheck their own identity/high-water.
/// Unsupported platforms fail closed; process epochs and civil time are not a
/// substitute for a boot identity that survives supervisor restart.
pub fn supervisor_clock_sample() -> Result<(String, u64)> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        sample()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Err("durable supervisor clock unsupported on this platform".into())
    }
}

#[cfg(any(test, feature = "integration-test-support"))]
pub(super) type TestClockSample = std::sync::Arc<dyn Fn() -> Result<(String, u64)> + Send + Sync>;

/// How runtime time survives a boot identity change. Never serialized or
/// restored: hosts choose it per open, and `Device` is the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClockMode {
    /// boot_id (or iOS process epoch) continuity; a new boot fails closed.
    #[default]
    Device,
    /// Hosted: across a boot change, advance by the wall-clock delta since the
    /// anchor's wall sample. Wall rollback is clamped (time never decreases).
    WallAnchored,
}

/// Wall-clock microseconds since the Unix epoch.
#[cfg(any(test, feature = "integration-test-support"))]
pub(crate) type WallSample = std::sync::Arc<dyn Fn() -> Result<u64> + Send + Sync>;

fn wall_now() -> Result<u64> {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "wall clock before Unix epoch")?;
    u64::try_from(d.as_micros()).map_err(|_| "wall clock overflow".into())
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClockAnchor {
    boot: String,
    boot_micros: u64,
    runtime_micros: u64,
    /// Present only for anchors written under `WallAnchored`; absent (and not
    /// serialized) otherwise, so default WAL bytes are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wall_micros: Option<u64>,
}
/// Read-only observation of an actual retained runtime epoch, not clock
/// configuration or execution permission. No public constructor/deserializer:
/// supervisors must separately authenticate any transported projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeClockObservation {
    coglet: String,
    anchor: String,
    instance: String,
    logical_us: u64,
    continuous_us: u64,
}
impl RuntimeClockObservation {
    /// Native coordinator-open identity, never restored from the WAL. Equal
    /// retained anchors across restart do not establish the original live run.
    pub fn instance(&self) -> &str {
        &self.instance
    }
    pub fn coglet(&self) -> &str {
        &self.coglet
    }
    pub fn anchor(&self) -> &str {
        &self.anchor
    }
    pub fn logical_us(&self) -> u64 {
        self.logical_us
    }
    pub fn continuous_us(&self) -> u64 {
        self.continuous_us
    }
}
impl ClockAnchor {
    fn at(&self, boot: &str, micros: u64) -> Result<u64> {
        if boot != self.boot {
            return Err("runtime clock continuity unavailable after reboot".into());
        }
        self.at_same_boot(micros)
    }
    fn at_same_boot(&self, micros: u64) -> Result<u64> {
        self.runtime_micros
            .checked_add(
                micros
                    .checked_sub(self.boot_micros)
                    .ok_or("boot clock rollback")?,
            )
            .ok_or_else(|| "runtime clock overflow".into())
    }
    /// Hosted mapping. Same boot: exact boot delta. New boot: the wall delta
    /// since the anchor, clamped at zero on wall rollback. Anchors without a
    /// wall sample (device-written) can never cross a boot change.
    fn at_wall(&self, boot: &str, micros: u64, wall: u64) -> Result<u64> {
        if boot == self.boot {
            return self.at_same_boot(micros);
        }
        let anchored = self
            .wall_micros
            .ok_or("runtime clock continuity unavailable after reboot")?;
        self.runtime_micros
            .checked_add(wall.saturating_sub(anchored))
            .ok_or_else(|| "runtime clock overflow".into())
    }
}
#[cfg(target_os = "linux")]
fn sample() -> Result<(String, u64)> {
    let boot =
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id").map_err(|e| e.to_string())?;
    let boot = boot.trim().to_owned();
    if boot.is_empty() {
        return Err("missing boot identity".into());
    }
    Ok((boot, continuous_micros()?))
}

#[cfg(target_os = "linux")]
pub(crate) fn continuous_micros() -> Result<u64> {
    let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // SAFETY: clock_gettime initializes the complete timespec on success.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, time.as_mut_ptr()) } != 0 {
        return Err("BOOTTIME unavailable".into());
    }
    let time = unsafe { time.assume_init() };
    let seconds = u64::try_from(time.tv_sec).map_err(|_| "negative boot clock")?;
    let nanos = u64::try_from(time.tv_nsec).map_err(|_| "negative boot clock")?;
    let micros = seconds
        .checked_mul(1_000_000)
        .and_then(|s| s.checked_add(nanos / 1000))
        .ok_or("boot clock overflow")?;
    Ok(micros)
}
// ADR-0039: iOS cannot read the kernel boot UUID in an application sandbox.
// Cache failures too: no caller may substitute a new epoch after entropy failure.
#[cfg(any(target_os = "ios", test))]
fn process_epoch(
    epoch: &std::sync::OnceLock<Result<String>>,
    entropy: impl FnOnce(&mut [u8; 32]) -> Result<()>,
) -> Result<String> {
    epoch
        .get_or_init(|| {
            let mut bytes = [0; 32];
            entropy(&mut bytes)?;
            Ok(format!("ios-process:{}", hex::encode(bytes)))
        })
        .clone()
}
#[cfg(any(target_os = "ios", test))]
fn os_entropy(bytes: &mut [u8; 32]) -> Result<()> {
    // SAFETY: getentropy receives a writable buffer below its 256-byte limit.
    if unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
        return Err("process epoch entropy unavailable".into());
    }
    Ok(())
}
#[cfg(any(target_os = "ios", test))]
fn ios_process_epoch() -> Result<String> {
    static EPOCH: std::sync::OnceLock<Result<String>> = std::sync::OnceLock::new();
    process_epoch(&EPOCH, os_entropy)
}
#[cfg(target_os = "ios")]
fn sample() -> Result<(String, u64)> {
    Ok((ios_process_epoch()?, continuous_micros()?))
}
#[cfg(target_os = "macos")]
fn sample() -> Result<(String, u64)> {
    // Boot-session UUID is stable across process restarts and wall-clock edits.
    // Do not fall back to kern.boottime, which can move when civil time changes.
    let mut boot = [0u8; 128];
    let mut len = boot.len();
    // SAFETY: sysctl writes no more than len bytes into the supplied buffer.
    if unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            boot.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
        || len != 37
        || boot[36] != 0
    {
        return Err("kernel boot-session UUID unavailable".into());
    }
    let boot = std::str::from_utf8(&boot[..36]).map_err(|_| "invalid boot-session UUID")?;
    if !boot.bytes().enumerate().all(|(i, b)| {
        if [8, 13, 18, 23].contains(&i) {
            b == b'-'
        } else {
            b.is_ascii_hexdigit()
        }
    }) {
        return Err("invalid boot-session UUID".into());
    }
    Ok((format!("darwin:{boot}"), continuous_micros()?))
}
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn continuous_micros() -> Result<u64> {
    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }
    unsafe extern "C" {
        fn mach_continuous_time() -> u64;
        fn mach_timebase_info(info: *mut Timebase) -> i32;
    }
    let mut scale = Timebase { numer: 0, denom: 0 };
    // SAFETY: timebase_info receives a valid writable struct; the continuous
    // clock has no preconditions and includes sleep (macOS 10.12 / iOS 10+).
    let ticks = unsafe {
        if mach_timebase_info(&mut scale) != 0 || scale.denom == 0 || scale.numer == 0 {
            return Err("continuous clock timebase unavailable".into());
        }
        mach_continuous_time()
    };
    let micros =
        u64::try_from(u128::from(ticks) * u128::from(scale.numer) / u128::from(scale.denom) / 1000)
            .map_err(|_| "boot clock overflow")?;
    Ok(micros)
}
#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "macos", target_os = "ios"))
))]
pub(crate) fn continuous_micros() -> Result<u64> {
    Err("continuous clock unavailable".into())
}
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios")))]
fn sample() -> Result<(String, u64)> {
    Err("supervisor clock continuity is not implemented on this platform".into())
}
/// Process-local opaque copy of an established epoch. No wire/config constructor:
/// a timestamp pair supplied by an operator or peer cannot establish continuity.
#[cfg(feature = "device")]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BrowserClockEpoch(ClockAnchor);

impl RuntimeService {
    #[cfg(feature = "device")]
    pub(crate) fn browser_clock_epoch(&self) -> Result<BrowserClockEpoch> {
        self.supervised_clock_mapping()?;
        Ok(BrowserClockEpoch(
            self.state.clock_anchor.as_ref().unwrap().clone(),
        ))
    }

    /// Called ONLY inside the existing authorized fresh-start boundary. It never
    /// rebases an existing WAL. Each runtime subsequently samples its OWN kernel
    /// clock against the identical durable relationship, not another owner's now.
    #[cfg(feature = "device")]
    pub(crate) fn start_in_browser_clock_epoch(
        &mut self,
        epoch: &BrowserClockEpoch,
    ) -> Result<u64> {
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        let (boot, micros) = self.clock_sample()?;
        let now = self.anchor_now(&epoch.0, &boot, micros)?;
        if now < self.state.runtime.time {
            return Err("browser shared clock is behind durable runtime".into());
        }
        if let Some(existing) = &self.state.clock_anchor {
            if existing != &epoch.0 {
                return Err("unavailable: incompatible browser runtime clock epoch".into());
            }
            return Ok(now);
        }
        let r = &self.state.runtime;
        // No inference for legacy, interrupted, staged or previously entered work.
        // Negotiated grants alone are metadata; they confer no clock authority.
        if r.step != 0
            || r.time != 0
            || r.unresolved_attempt.is_some()
            || !r.inbox_wakes.is_empty()
            || !r.pending_actions.is_empty()
            || !r.pending_llm.is_empty()
            || !r.pending_timers.is_empty()
            || !self.state.dispatches.is_empty()
            || self.state.staged_boundary.is_some()
            || !self.state.surface_sequences.is_empty()
            || self.managed_status()["state"] != "stopped"
        {
            return Err("unavailable: browser shared clock requires pristine target".into());
        }
        let mut next = self.state.clone();
        next.clock_anchor = Some(epoch.0.clone());
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(now)
    }

    /// Read-only native supervisor mapping: (runtime microseconds, continuous
    /// kernel microseconds) from ONE sample in the already durable epoch.
    /// This is metadata, not authority or a cross-host clock mapping. Missing,
    /// unhealthy, rebooted or rolled-back epochs fail without changing the WAL.
    pub fn supervised_clock_mapping(&self) -> Result<(u64, u64)> {
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        let anchor = self
            .state
            .clock_anchor
            .as_ref()
            .ok_or("runtime clock mapping missing")?;
        let (boot, micros) = self.clock_sample()?;
        let logical = self.anchor_now(anchor, &boot, micros)?;
        if logical < self.state.runtime.time {
            return Err("supervised clock is behind durable runtime".into());
        }
        Ok((logical, micros))
    }

    /// Samples the existing anchor exactly once, including immutable identity
    /// and actual coglet. Never initializes/rebases an anchor or writes WAL.
    pub fn supervised_clock_observation(&self) -> Result<RuntimeClockObservation> {
        let (logical, micros) = self.supervised_clock_mapping()?;
        // &self custody keeps the sampled anchor unchanged while projecting
        // identity. Do not add hashing/allocation to the existing hot clock API.
        let anchor = self
            .state
            .clock_anchor
            .as_ref()
            .ok_or("runtime clock mapping missing")?;
        Ok(RuntimeClockObservation {
            coglet: self.state.runtime.manifest["id"]
                .as_str()
                .ok_or("missing runtime identity")?
                .into(),
            anchor: crate::digest(&serde_json::to_vec(anchor).map_err(|e| e.to_string())?),
            instance: self
                .policy_instance
                .as_ref()
                .ok_or("runtime instance identity unavailable")?
                .clone(),
            logical_us: logical,
            continuous_us: micros,
        })
    }

    /// One kernel sample mapped through the already durable native epoch.
    /// Observation must not create a mapping or guess one for legacy WALs.
    pub(crate) fn policy_clock_mapping(&self) -> Result<serde_json::Value> {
        let anchor = self
            .state
            .clock_anchor
            .as_ref()
            .ok_or("unavailable: policy supervisor clock mapping missing")?;
        let (boot, micros) = self.clock_sample()?;
        let logical = self.anchor_now(anchor, &boot, micros)?;
        if logical < self.state.runtime.time {
            return Err("unavailable: policy clock behind runtime boundary".into());
        }
        let identity = crate::digest(&serde_json::to_vec(anchor).map_err(|e| e.to_string())?);
        Ok(serde_json::json!({
            "supervisor_boot":boot,"continuous_millis":micros / 1000,
            "runtime_anchor":identity,"logical_millis":logical / 1000,
            "runtime_boundary_millis":self.state.runtime.time / 1000,
            "anchor_continuous_millis":anchor.boot_micros / 1000,
            "anchor_logical_millis":anchor.runtime_micros / 1000
        }))
    }

    /// Resample an established native epoch after persistence. Logical callers
    /// own their clock; never create an anchor or write the WAL at publication.
    pub(crate) fn read_publication_now(&self, entry: u64) -> Result<u64> {
        let Some(anchor) = &self.state.clock_anchor else {
            return Ok(entry);
        };
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        let (boot, micros) = self.clock_sample()?;
        let now = self.anchor_now(anchor, &boot, micros)?;
        if now < entry || now < self.state.runtime.time {
            return Err("read publication clock rollback".into());
        }
        Ok(now)
    }

    /// Opt into hosted wall-anchored continuity. Must be chosen before the
    /// first supervised clock use; it is not persisted and never changes an
    /// anchor written under another mode.
    pub fn set_clock_mode(&mut self, mode: ClockMode) {
        self.clock_mode = mode;
    }

    fn wall_sample(&self) -> Result<u64> {
        #[cfg(any(test, feature = "integration-test-support"))]
        if let Some(wall) = &self.test_wall_sample {
            return wall();
        }
        wall_now()
    }

    /// Map a sample through the anchor under the configured mode.
    fn anchor_now(&self, anchor: &ClockAnchor, boot: &str, micros: u64) -> Result<u64> {
        match self.clock_mode {
            ClockMode::Device => anchor.at(boot, micros),
            ClockMode::WallAnchored if boot == anchor.boot => anchor.at(boot, micros),
            ClockMode::WallAnchored => anchor.at_wall(boot, micros, self.wall_sample()?),
        }
    }

    pub(super) fn clock_boot_changed(&self) -> Result<bool> {
        match &self.state.clock_anchor {
            Some(anchor) => Ok(self.clock_sample()?.0 != anchor.boot),
            None => Ok(false),
        }
    }

    /// Anchor a CHANGED boot past a horizon proved by the caller. Time since
    /// this boot is added as well, so the result also exceeds known downtime.
    pub(super) fn fenced_boot_anchor(&self, horizon: u64) -> Result<ClockAnchor> {
        let old = self
            .state
            .clock_anchor
            .as_ref()
            .ok_or("runtime clock mapping missing")?;
        let (boot, micros) = self.clock_sample()?;
        if boot == old.boot {
            return Err("runtime clock already continuous in this boot".into());
        }
        Ok(ClockAnchor {
            boot,
            boot_micros: micros,
            runtime_micros: horizon
                .max(old.runtime_micros)
                .checked_add(micros)
                .ok_or("runtime clock overflow")?,
            wall_micros: None,
        })
    }

    fn clock_sample(&self) -> Result<(String, u64)> {
        #[cfg(any(test, feature = "integration-test-support"))]
        if let Some(sample) = &self.test_clock_sample {
            return sample();
        }
        sample()
    }

    /// Activate a durable native clock once, or recover the same epoch. Refuse
    /// to infer an epoch for already prepared dispatches from an older runtime.
    pub fn supervised_now(&mut self) -> Result<u64> {
        self.supervised_now_for(false)
    }

    /// Only the device's fresh authorized start boundary may restore a missing
    /// idle epoch after a durable recovery fault. Receipt replay never calls it.
    #[cfg(feature = "device")]
    pub(crate) fn supervised_start_now(&mut self) -> Result<u64> {
        self.supervised_now_for(true)
    }

    fn supervised_now_for(&mut self, fresh_start: bool) -> Result<u64> {
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        if !fresh_start
            && self.state.clock_anchor.is_none()
            && self.managed_status()["state"] == "faulted"
        {
            return Err("unavailable: missing clock requires fresh authorized start".into());
        }
        let (boot, micros) = self.clock_sample()?;
        self.supervised_at(boot, micros)
    }
    // Keep the recovery policy identical across OS samplers. Tests inject only
    // the kernel sample, never bypass WAL reopen/dispatch validation.
    fn supervised_at(&mut self, boot: String, micros: u64) -> Result<u64> {
        let hosted = self.clock_mode == ClockMode::WallAnchored;
        if self.state.clock_anchor.is_none() {
            if !self.state.dispatches.is_empty() {
                return Err("existing dispatches have no supervised clock anchor".into());
            }
            let wall_micros = if hosted {
                Some(self.wall_sample()?)
            } else {
                None
            };
            let mut next = self.state.clone();
            next.clock_anchor = Some(ClockAnchor {
                boot: boot.clone(),
                boot_micros: micros,
                runtime_micros: next.runtime.time,
                wall_micros,
            });
            self.store.commit(
                &serde_json::to_value(&next).map_err(|e| e.to_string())?,
                None,
            )?;
            self.state = next;
        }
        let anchor = self.state.clock_anchor.as_ref().unwrap();
        let now = self.anchor_now(anchor, &boot, micros)?;
        if now < self.state.runtime.time {
            return Err("supervised clock is behind durable runtime".into());
        }
        // Hosted reboot: durably rebase onto the new boot so later boot-delta
        // arithmetic (and a further reboot) continues from this point and can
        // never move backwards. Rebase only ever raises runtime_micros.
        if hosted && boot != anchor.boot {
            let mut next = self.state.clone();
            next.clock_anchor = Some(ClockAnchor {
                boot,
                boot_micros: micros,
                runtime_micros: now,
                wall_micros: Some(self.wall_sample()?),
            });
            self.store.commit(
                &serde_json::to_value(&next).map_err(|e| e.to_string())?,
                None,
            )?;
            self.state = next;
        }
        Ok(now)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    #[cfg(feature = "device")]
    mod browser_epoch {
        include!("../browser_clock_tests.rs");
    }
    fn fixture(name: &str) -> (std::path::PathBuf, Value) {
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        let action = json!({"coglet":setup["manifest"]["id"],"id":"4".repeat(32),"capability":"expression.set_expression","args":{"expression":"happy","intensity":500,"duration_ms":10},"deadline":50_000_000,"correlation_id":"5".repeat(32)});
        setup["initial_actions"] = json!([action]);
        setup["initial_effect_ids"]["actions"] = json!(["4".repeat(32)]);
        let dir = std::env::temp_dir().join(format!("clock-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        (dir, setup)
    }
    include!("../clock_process_tests.rs");
    include!("../clock_watch_tests.rs");
    #[cfg(feature = "device")]
    mod peer_tests {
        include!("../clock_peer_tests.rs");
    }
    #[test]
    fn same_boot_wal_recovery_preserves_epoch_and_elapsed_time() {
        let (dir, setup) = fixture("same-boot");
        let path = dir.join("wal");
        let mut service = RuntimeService::open(&path, &setup, 128).unwrap();
        let first = service.supervised_at("boot-a".into(), 100).unwrap();
        drop(service);
        let mut recovered = RuntimeService::open(&path, &setup, 128).unwrap();
        assert_eq!(
            recovered.supervised_at("boot-a".into(), 1_000_100).unwrap(),
            first + 1_000_000
        );
        drop(recovered);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn prepared_dispatch_recovery_refuses_new_boot_and_missing_anchor() {
        let (dir, setup) = fixture("prepared");
        let path = dir.join("wal");
        let mut service = RuntimeService::open(&path, &setup, 128).unwrap();
        service.supervised_at("boot-a".into(), 100).unwrap();
        let surface = format!("surface:{}", "b".repeat(64));
        let coglet = setup["manifest"]["id"].as_str().unwrap();
        let mut session = crate::SurfaceSession::new(
            crate::SurfaceBinding::new(surface.clone(), vec![coglet.into()]).unwrap(),
        );
        for frame in [
            json!({"type":"hello","body":{"surface":surface,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}}),
            json!({"type":"capabilities","body":{"revision":1,"clock":1000,"entries":[{"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],"correlation_id":"2".repeat(32)}}),
            json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":coglet,"operations":["expression.set_expression"],"resources":["display.face"],"expires":50_000_000}],"correlation_id":"3".repeat(32)}}),
        ] {
            assert_eq!(session.send(&crate::cbor(&frame).unwrap(), 100), 0);
        }
        let raw = service
            .prepare_dispatch(&session, &"4".repeat(32), 100)
            .unwrap();
        drop(service);
        let mut recovered = RuntimeService::open(&path, &setup, 128).unwrap();
        assert!(
            recovered
                .supervised_at("boot-b".into(), 200)
                .unwrap_err()
                .contains("reboot")
        );
        assert_eq!(recovered.supervised_at("boot-a".into(), 200).unwrap(), 100);
        assert_eq!(
            recovered
                .prepare_dispatch(&session, &"4".repeat(32), 200)
                .unwrap(),
            raw
        );
        // Persist an older-runtime WAL with prepared bytes but no anchor.
        recovered.state.clock_anchor = None;
        recovered
            .store
            .commit(&serde_json::to_value(&recovered.state).unwrap(), None)
            .unwrap();
        drop(recovered);
        let mut legacy = RuntimeService::open(&path, &setup, 128).unwrap();
        assert!(
            legacy
                .supervised_at("boot-a".into(), 300)
                .unwrap_err()
                .contains("no supervised clock anchor")
        );
        drop(legacy);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn read_only_supervisor_mapping_preserves_exact_recovered_epoch() {
        let (dir, setup) = fixture("app-mapping");
        let path = dir.join("wal");
        let mut service = RuntimeService::open(&path, &setup, 128).unwrap();
        assert!(service.supervised_clock_mapping().is_err());
        let first = service.supervised_at("boot-a".into(), 100).unwrap();
        drop(service);
        let mut service = RuntimeService::open(&path, &setup, 128).unwrap();
        service.test_clock_sample = Some(std::sync::Arc::new(|| Ok(("boot-a".into(), 9_000_100))));
        let before = std::fs::read(&path).unwrap();
        assert_eq!(
            service.supervised_clock_mapping().unwrap(),
            (first + 9_000_000, 9_000_100)
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "sampling must not rewrite the WAL"
        );
        service.test_clock_sample = Some(std::sync::Arc::new(|| Ok(("boot-b".into(), 9_000_100))));
        assert!(service.supervised_clock_mapping().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        drop(service);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn native_boot_sample_is_stable_and_monotonic() {
        let (boot, first) = sample().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let (again, next) = sample().unwrap();
        assert_eq!(boot, again);
        assert!(next > first);
    }
    #[test]
    fn original_runtime_observation_preserves_anchor_wal_and_refuses_wrong_boot() {
        let (dir, setup) = fixture("work-observation");
        let path = dir.join("wal");
        let mut service = RuntimeService::open(&path, &setup, 128).unwrap();
        assert!(service.supervised_clock_observation().is_err());
        let (boot, continuous) = sample().unwrap();
        service.supervised_at(boot.clone(), continuous).unwrap();
        let first = service.supervised_clock_observation().unwrap();
        assert_eq!(first.coglet(), setup["manifest"]["id"].as_str().unwrap());
        assert_eq!(first.anchor().len(), 64);
        assert!(first.continuous_us() >= continuous);
        let before = std::fs::read(&path).unwrap();
        drop(service);
        let mut recovered = RuntimeService::open(&path, &setup, 128).unwrap();
        let again = recovered.supervised_clock_observation().unwrap();
        assert_eq!(again.anchor(), first.anchor());
        assert_eq!(again.coglet(), first.coglet());
        assert_ne!(again.instance(), first.instance());
        assert!(again.logical_us() >= first.logical_us());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        recovered.test_clock_sample = Some(std::sync::Arc::new(move || {
            Ok((format!("wrong-{boot}"), continuous))
        }));
        assert!(recovered.supervised_clock_observation().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        drop(recovered);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn original_runtime_observation_refuses_rollback_and_distinguishes_retained_anchors() {
        let (dir, setup) = fixture("work-observation-rollback");
        let path = dir.join("wal");
        let mut service = RuntimeService::open(&path, &setup, 128).unwrap();
        service.supervised_at("boot-a".into(), 100).unwrap();
        service.test_clock_sample = Some(std::sync::Arc::new(|| Ok(("boot-a".into(), 200))));
        let first = service.supervised_clock_observation().unwrap();
        service.test_clock_sample = Some(std::sync::Arc::new(|| Ok(("boot-a".into(), 99))));
        let before = std::fs::read(&path).unwrap();
        assert!(service.supervised_clock_observation().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // A separate disposable runtime gets a different actual anchor, even
        // when its manifest/coglet identity and logical time match.
        let mut other = RuntimeService::open(&dir.join("other"), &setup, 128).unwrap();
        other.supervised_at("boot-a".into(), 101).unwrap();
        other.test_clock_sample = Some(std::sync::Arc::new(|| Ok(("boot-a".into(), 201))));
        let second = other.supervised_clock_observation().unwrap();
        assert_eq!(second.coglet(), first.coglet());
        assert_eq!(second.logical_us(), first.logical_us());
        assert_ne!(second.anchor(), first.anchor());
        drop(other);
        drop(service);
        std::fs::remove_dir_all(dir).unwrap();
    }
    fn wall_service(path: &std::path::Path, setup: &Value, mode: ClockMode) -> RuntimeService {
        let mut s = RuntimeService::open(path, setup, 128).unwrap();
        s.set_clock_mode(mode);
        s
    }
    fn set_wall(s: &mut RuntimeService, wall: &std::sync::Arc<std::sync::atomic::AtomicU64>) {
        let wall = wall.clone();
        s.test_wall_sample = Some(std::sync::Arc::new(move || {
            Ok(wall.load(std::sync::atomic::Ordering::SeqCst))
        }));
    }
    #[test]
    fn wall_anchored_reboot_advances_by_wall_delta_and_stays_monotonic() {
        use std::sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        };
        let (dir, setup) = fixture("wall-reboot");
        let path = dir.join("wal");
        let wall = Arc::new(AtomicU64::new(1_000_000_000));
        let mut s = wall_service(&path, &setup, ClockMode::WallAnchored);
        set_wall(&mut s, &wall);
        let first = s.supervised_at("boot-a".into(), 100).unwrap();
        wall.store(1_000_000_000 + 5_000_000, Ordering::SeqCst);
        // Box moved: new boot, tiny boot counter; wall delta is the elapsed time.
        let second = s.supervised_at("boot-b".into(), 7).unwrap();
        assert_eq!(second, first + 5_000_000);
        drop(s);
        // Recovered on yet another box: continues from the rebased anchor.
        let mut s = wall_service(&path, &setup, ClockMode::WallAnchored);
        wall.store(1_000_000_000 + 8_000_000, Ordering::SeqCst);
        set_wall(&mut s, &wall);
        assert_eq!(
            s.supervised_at("boot-b".into(), 7 + 1_000_000).unwrap(),
            second + 1_000_000
        );
        assert_eq!(
            s.supervised_at("boot-c".into(), 3).unwrap(),
            second + 3_000_000
        );
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn wall_anchored_clamps_wall_rollback_never_decreasing() {
        use std::sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        };
        let (dir, setup) = fixture("wall-rollback");
        let path = dir.join("wal");
        let wall = Arc::new(AtomicU64::new(9_000_000));
        let mut s = wall_service(&path, &setup, ClockMode::WallAnchored);
        set_wall(&mut s, &wall);
        let first = s.supervised_at("boot-a".into(), 100).unwrap();
        wall.store(1_000_000, Ordering::SeqCst); // wall jumped far backwards
        assert_eq!(s.supervised_at("boot-b".into(), 5).unwrap(), first);
        // Subsequent same-boot time still advances from the clamped point.
        assert_eq!(s.supervised_at("boot-b".into(), 15).unwrap(), first + 10);
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn default_mode_still_refuses_reboot_and_keeps_anchor_bytes() {
        let (dir, setup) = fixture("default-refuse");
        let path = dir.join("wal");
        let mut s = RuntimeService::open(&path, &setup, 128).unwrap();
        s.supervised_at("boot-a".into(), 100).unwrap();
        assert!(
            s.supervised_at("boot-b".into(), 200)
                .unwrap_err()
                .contains("reboot")
        );
        let anchor = serde_json::to_value(&s.state.clock_anchor).unwrap();
        assert!(
            anchor.get("wall_micros").is_none(),
            "default anchor bytes unchanged"
        );
        drop(s);
        // A device-written anchor cannot be carried across boots by opting in later.
        let mut s = wall_service(&path, &setup, ClockMode::WallAnchored);
        assert!(
            s.supervised_at("boot-b".into(), 200)
                .unwrap_err()
                .contains("reboot")
        );
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn wall_anchor_math_is_deterministic_and_overflow_safe() {
        let a = ClockAnchor {
            boot: "a".into(),
            boot_micros: 100,
            runtime_micros: 40,
            wall_micros: Some(1_000),
        };
        assert_eq!(a.at_wall("a", 110, 0).unwrap(), 50);
        assert_eq!(a.at_wall("b", 0, 1_500).unwrap(), 540);
        assert_eq!(a.at_wall("b", 0, 10).unwrap(), 40);
        let a = ClockAnchor {
            runtime_micros: u64::MAX,
            ..a
        };
        assert!(a.at_wall("b", 0, 2_000).is_err());
    }
    #[test]
    fn clock_accounts_for_downtime_and_refuses_reboot_rollback_overflow() {
        let a = ClockAnchor {
            boot: "boot-a".into(),
            boot_micros: 100,
            runtime_micros: 40,
            wall_micros: None,
        };
        assert_eq!(a.at("boot-a", 110).unwrap(), 50);
        assert_eq!(a.at("boot-a", 1_000_100).unwrap(), 1_000_040);
        assert!(a.at("boot-b", 110).is_err());
        assert!(a.at("boot-a", 99).is_err());
        let a = ClockAnchor {
            runtime_micros: u64::MAX,
            ..a
        };
        assert!(a.at("boot-a", 101).is_err());
    }
}
