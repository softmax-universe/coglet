//! Protected trusted-local fresh-world execution, not imported Python reports.
//! The embedding provisions an immutable tool/source/Python environment identity.
//! OS libraries/stdlib and the embedding are trusted, as for the native engine.
use super::*;
use std::{
    fs,
    io::Read,
    os::fd::AsRawFd,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

/// Protected host configuration, never decoded from a manage request. `environment`
/// is a dedicated Python venv, including its dependencies; interpreter stdlib and
/// platform shared libraries remain the trusted host's responsibility. Neither
/// tree may be writable by guests or untrusted users. Hash checks detect drift,
/// not a malicious host mutating and restoring files during execution.
#[derive(Clone)]
pub struct WorldDeployment {
    pub root: PathBuf,
    pub environment: PathBuf,
    pub python: PathBuf,
    pub daemon: PathBuf,
    pub proof: PathBuf,
    pub sha256: String,
}
impl WorldDeployment {
    /// Provision this digest independently into protected configuration. Never
    /// take a fresh observed digest as authorization for a caller-selected path.
    pub fn identity(&self) -> Result<String> {
        let mut files = BTreeMap::new();
        for (label, path) in [
            ("sources", self.root.join("sim/coglet_sim")),
            ("sdk", self.root.join("sdk/surface-python/coglet_surface")),
            ("setup", self.root.join("conformance/abi/cases.json")),
            ("environment", self.environment.clone()),
            ("python", self.python.clone()),
            ("daemon", self.daemon.clone()),
            ("proof", self.proof.clone()),
        ] {
            if !path.is_absolute() {
                return Err(Error::Denied);
            }
            collect(&path, label, &mut files, 0)?;
        }
        if self.python.parent().and_then(Path::parent) != Some(self.environment.as_path()) {
            return Err(Error::Denied);
        }
        for tool in [&self.python, &self.daemon, &self.proof] {
            if fs::metadata(tool)
                .map_err(|_| Error::Denied)?
                .permissions()
                .mode()
                & 0o111
                == 0
            {
                return Err(Error::Denied);
            }
        }
        Ok(hash(&serde_json::to_vec(&files)?))
    }
    fn check(&self) -> Result<()> {
        if self.sha256 != self.identity()? {
            return Err(Error::Denied);
        }
        Ok(())
    }
}
fn collect(
    path: &Path,
    label: &str,
    files: &mut BTreeMap<String, String>,
    depth: usize,
) -> Result<()> {
    if depth > 24 || files.len() >= 4096 {
        return Err(Error::Full);
    }
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Denied)?;
    if fs::metadata(path)
        .map_err(|_| Error::Denied)?
        .permissions()
        .mode()
        & 0o022
        != 0
    {
        return Err(Error::Denied);
    }
    if meta.file_type().is_symlink() {
        // Do not follow directory links/cycles. Python file links are allowed and
        // bind both the link target spelling and the actual executable bytes.
        let target = fs::read_link(path).map_err(|_| Error::Denied)?;
        if fs::metadata(path).map_err(|_| Error::Denied)?.is_dir() {
            // Standard venv lib64 aliases its already-hashed lib directory.
            if path.file_name().and_then(|n| n.to_str()) != Some("lib64")
                || target != Path::new("lib")
            {
                return Err(Error::Denied);
            }
            files.insert(label.into(), format!("directory-link:{}", target.display()));
            return Ok(());
        }
        files.insert(
            format!("{label}:link"),
            target.to_string_lossy().into_owned(),
        );
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path).map_err(|_| Error::Denied)? {
            let entry = entry.map_err(|_| Error::Denied)?;
            let name = entry.file_name().into_string().map_err(|_| Error::Denied)?;
            collect(&entry.path(), &format!("{label}/{name}"), files, depth + 1)?;
        }
    } else {
        files.insert(label.into(), hash(&read_bounded(path, 64 * 1024 * 1024)?));
    }
    Ok(())
}
fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    if !fs::metadata(path).map_err(|_| Error::Denied)?.is_file() {
        return Err(Error::Denied);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| Error::Denied)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Denied)?;
    if bytes.len() as u64 > limit {
        return Err(Error::Full);
    }
    Ok(bytes)
}

/// World, seeds and assertions are protected suite configuration, not guest data.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldCase {
    pub world: String,
    pub seed: u64,
    pub max_steps: u32,
    pub minimum_actions: u32,
}
pub struct NativeWorldSuite {
    id: String,
    deployment: WorldDeployment,
    case: WorldCase,
}
impl NativeWorldSuite {
    pub fn new(id: String, deployment: WorldDeployment, case: WorldCase) -> Result<Self> {
        if id.is_empty()
            || id.len() > 128
            || !id.is_ascii()
            || !matches!(case.world.as_str(), "gridbot" | "cartpole")
            || !(1..=1024).contains(&case.max_steps)
            || case.minimum_actions == 0
        {
            return Err(Error::Invalid);
        }
        deployment.check()?;
        Ok(Self {
            id,
            deployment,
            case,
        })
    }
    /// Reuses the existing protected Operator suite pin, without a new registry.
    /// corpus is the world/seed/tool identity; prediction is the assertion set.
    pub fn pin(&self) -> Result<ReplayPin> {
        Ok(ReplayPin {
            suite: self.id.clone(),
            corpus_sha256: hash(&serde_json::to_vec(&serde_json::json!({
                "world":self.case.world,"seed":self.case.seed,"deployment":self.deployment.sha256
            }))?),
            prediction_sha256: hash(&serde_json::to_vec(&self.case)?),
        })
    }
    fn execute(&self, build: &QualifiedBuild) -> Result<(bool, Value, Vec<Vec<u8>>)> {
        self.execute_code(
            &build.files,
            &build.scope.coglet,
            &build.scope.candidate,
            &build.scope.manifest_sha256,
            &build.scope.wasm_sha256,
        )
    }
    /// Unsigned isolated simulation only. No Store, admission, signing or live
    /// adapter authority; this cannot qualify a build for Operator promotion.
    pub fn test_candidate(&self, build: &Candidate) -> Result<Value> {
        let policy = if build.r3.is_some() {
            coglet_transform::profile_bytes()
        } else {
            super::super::POLICY
        };
        let (_, evidence, _) = self.execute_code(
            &build.tree(policy)?,
            &build.target.coglet,
            &build.code_revision()?,
            &hash(&build.manifest),
            &hash(build.wasm()),
        )?;
        Ok(evidence)
    }
    fn execute_code(
        &self,
        files: &BTreeMap<String, String>,
        coglet: &str,
        revision: &str,
        manifest: &str,
        wasm: &str,
    ) -> Result<(bool, Value, Vec<Vec<u8>>)> {
        self.deployment.check()?;
        // A private directory created by the host owns request and results. No
        // externally supplied report path or pass flag is consumed here.
        let dir = tempfile::Builder::new()
            .prefix("ow-")
            .tempdir()
            .map_err(|_| Error::Denied)?;
        let output = dir.path().join("out");
        fs::create_dir(&output).map_err(|_| Error::Denied)?;
        let request = serde_json::to_vec(&serde_json::json!({
            "version":1,"code_files":files,"coglet":coglet,
            "world":self.case.world,"seed":self.case.seed,"max_steps":self.case.max_steps,
            "minimum_actions":self.case.minimum_actions,
            "daemon":self.deployment.daemon,"proof":self.deployment.proof
        }))?;
        let request_path = dir.path().join("request.json");
        fs::write(&request_path, &request).map_err(|_| Error::Denied)?;
        let stderr = fs::File::create(dir.path().join("stderr")).map_err(|_| Error::Denied)?;
        let (watch_read, _watch_writer) =
            std::os::unix::net::UnixStream::pair().map_err(|_| Error::Denied)?;
        let fd = watch_read.as_raw_fd();
        let mut command = Command::new(&self.deployment.python);
        // The child receives only the read endpoint. All inherited parent-side
        // endpoints are CLOEXEC; EOF therefore survives parent process death.
        unsafe {
            command.pre_exec(move || inherit_watchdog_fd(fd));
        }
        command
            .arg("-I")
            .arg("-B")
            .arg(
                self.deployment
                    .root
                    .join("sim/coglet_sim/native_operator.py"),
            )
            .arg(&request_path)
            .arg(&output)
            .arg("--supervisor-fd=123")
            .env_clear()
            .env("TMPDIR", std::env::temp_dir())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .current_dir(dir.path())
            .process_group(0);
        // Reuse the existing bounded Linux supervisor. It observes WNOWAIT and
        // kills the group BEFORE reaping, retaining its original PID/PGID custody.
        let execution = super::super::process::run(command, 4096, Duration::from_secs(210));
        drop(watch_read);
        if execution.is_err() {
            if let Ok(log) = read_bounded(&dir.path().join("stderr"), 64 * 1024) {
                eprintln!(
                    "native world acquisition refused: {}",
                    String::from_utf8_lossy(&log)
                );
            }
            return Err(Error::Denied);
        }
        self.deployment.check()?;
        let raw = read_bounded(&output.join("result.json"), 1024 * 1024)?;
        let report: Acquisition = serde_json::from_slice(&raw)?;
        let archive = read_bounded(&output.join("archive.json"), 64 * 1024 * 1024)?;
        validate_archive_code(files, &serde_json::from_slice(&archive)?)?;
        let r = &report.result;
        if report.version != 1
            || report.request_sha256 != hash(&request)
            || report.archive_sha256 != hash(&archive)
            || r["acquisition"] != "complete-code"
            || r["coglet"] != coglet
            || r["code_tree"] != revision
            || r["manifest_sha256"] != manifest
            || r["rewritten_sha256"] != wasm
            || r["world"] != self.case.world
            || r["seed"] != self.case.seed
            || r["max_steps"] != self.case.max_steps
            || r["minimum_actions"] != self.case.minimum_actions
            || r["independent_guest_reexecution"] != true
            || r["passed"].as_bool().is_none()
        {
            return Err(Error::Denied);
        }
        let passed = r["passed"].as_bool().ok_or(Error::Denied)?;
        Ok((
            passed,
            serde_json::json!({"deployment":self.deployment.sha256,
            "request_sha256":hash(&request),"report_sha256":hash(&raw),
            "archive_sha256":hash(&archive),"result":r}),
            vec![request, raw, archive],
        ))
    }
}
// Only async-signal-safe syscalls: this runs after fork in Command::pre_exec.
fn inherit_watchdog_fd(fd: libc::c_int) -> std::io::Result<()> {
    unsafe {
        if libc::dup2(fd, 123) < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // dup2(fd, fd) is a no-op and preserves CLOEXEC. Explicitly clear it
        // even when the UnixStream endpoint already occupies the target slot.
        let flags = libc::fcntl(123, libc::F_GETFD);
        if flags < 0 || libc::fcntl(123, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::fd::FromRawFd, os::unix::net::UnixStream};

    const PROBE_ENV: &str = "COGLET_WORLD_WATCHDOG_FD_PROBE";
    const PAYLOAD: &[u8] = b"watchdog endpoint survived exec";

    #[test]
    fn watchdog_fd_exec_probe() {
        if std::env::var_os(PROBE_ENV).is_none() {
            return;
        }
        // This branch runs only in the exec'ed subprocess, never in the live
        // test runner. Reading to EOF also checks the writer was not inherited.
        let flags = unsafe { libc::fcntl(123, libc::F_GETFD) };
        assert!(flags >= 0, "watchdog FD 123 was closed by exec");
        assert_eq!(flags & libc::FD_CLOEXEC, 0);
        let mut endpoint = unsafe { fs::File::from_raw_fd(123) };
        let mut bytes = Vec::new();
        endpoint.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, PAYLOAD);
    }

    fn check_watchdog_exec(force_collision: bool) {
        let (read, mut writer) = UnixStream::pair().unwrap();
        writer.write_all(PAYLOAD).unwrap();
        drop(writer);
        let fd = read.as_raw_fd();
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "build::operator::world::tests::watchdog_fd_exec_probe",
                "--nocapture",
            ])
            .env(PROBE_ENV, "1");
        unsafe {
            child.pre_exec(move || {
                let source = if force_collision {
                    // Force the source socket to FD 123 with CLOEXEC only in
                    // the forked child; never replace the runner's live FDs.
                    if libc::dup2(fd, 123) < 0
                        || libc::fcntl(123, libc::F_SETFD, libc::FD_CLOEXEC) < 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    123
                } else {
                    fd
                };
                inherit_watchdog_fd(source)
            });
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "watchdog probe failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    #[test]
    fn watchdog_fd_collision_survives_exec() {
        check_watchdog_exec(true);
    }

    #[test]
    fn watchdog_fd_duplication_survives_exec() {
        check_watchdog_exec(false);
    }

    #[test]
    fn watchdog_fd_invalid_source_fails_closed() {
        let mut child = Command::new(std::env::current_exe().unwrap());
        unsafe {
            child.pre_exec(|| inherit_watchdog_fd(-1));
        }
        let error = child.spawn().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EBADF));
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Acquisition {
    version: u32,
    request_sha256: String,
    archive_sha256: String,
    result: Value,
}
impl Operator {
    /// Fresh native world + independent guest/world replay under host-pinned
    /// tools. Sole-Store candidate burn precedes execution. A crash, timeout,
    /// assertion failure or late observation cannot be rerun/relabelled to green.
    pub fn evaluate_world(
        &self,
        store: &mut Store,
        peer: &tokio::net::UnixStream,
        build: QualifiedBuild,
        suite: NativeWorldSuite,
        factory_result: Option<&[u8]>,
    ) -> Result<OperatorAuthority> {
        self.evaluate_world_with_factory(
            store,
            peer,
            build,
            suite,
            FactoryStage::Completed(factory_result),
        )
    }

    pub(super) fn evaluate_world_with_factory(
        &self,
        store: &mut Store,
        peer: &tokio::net::UnixStream,
        build: QualifiedBuild,
        suite: NativeWorldSuite,
        factory_stage: FactoryStage<'_>,
    ) -> Result<OperatorAuthority> {
        let (pin, ticket, key, now) =
            self.begin_evaluation(store, peer, &build, &suite.pin()?, factory_stage)?;
        let (passed, acquisition, blobs) = suite.execute(&build)?;
        self.finish_evaluation(
            store,
            build,
            pin,
            ticket,
            key,
            now,
            GateKind::HeadlessGame,
            suite.id,
            passed,
            acquisition,
            &blobs,
        )
    }
}
