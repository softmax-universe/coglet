//! Private supervisor for fixed trusted Git commands.
//! Linux uses an absolute 512 MiB AS ceiling. Darwin reserves a large shared
//! region at startup: its fixed inherited ceiling is the supervisor's measured
//! virtual size plus 512 MiB, not a per-descendant refreshed allocation budget.

#[cfg(target_os = "macos")]
fn virtual_size() -> std::io::Result<u64> {
    let mut info = std::mem::MaybeUninit::<libc::mach_task_basic_info>::uninit();
    let mut count = libc::MACH_TASK_BASIC_INFO_COUNT;
    let result = unsafe {
        libc::task_info(
            mach2::traps::mach_task_self(),
            libc::MACH_TASK_BASIC_INFO,
            info.as_mut_ptr().cast(),
            &mut count,
        )
    };
    if result != libc::KERN_SUCCESS || count != libc::MACH_TASK_BASIC_INFO_COUNT {
        return Err(std::io::Error::other("task virtual size unavailable"));
    }
    Ok(unsafe { info.assume_init() }.virtual_size)
}
use crate::{Error, Result};
use std::{process::Command, time::Duration};

// Observe exit without consuming it: the original leader must reserve its
// PID/PGID until run() has killed the group. Never replace this with try_wait().
#[cfg(target_os = "linux")]
fn exited_without_reaping(pid: nix::unistd::Pid) -> nix::Result<bool> {
    use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
    waitid(
        Id::Pid(pid),
        WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT,
    )
    .map(|status| !matches!(status, WaitStatus::StillAlive))
}

#[cfg(target_os = "macos")]
fn exited_without_reaping(pid: nix::unistd::Pid) -> nix::Result<bool> {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid.as_raw() as libc::id_t,
            info.as_mut_ptr(),
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    nix::errno::Errno::result(result)?;
    Ok(unsafe { info.assume_init().si_pid() } != 0)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn run(mut command: Command, max: usize, wall: Duration) -> Result<Vec<u8>> {
    use nix::{
        sys::{
            resource::{Resource, setrlimit},
            signal::{Signal, killpg},
        },
        unistd::Pid,
    };
    use std::{io::Read, os::unix::process::CommandExt, sync::mpsc, time::Instant};
    let capture_limit = max.checked_add(1).ok_or(Error::Invalid)? as u64;
    command.process_group(0);
    #[cfg(target_os = "linux")]
    let address_limit = 512 * 1024 * 1024;
    #[cfg(target_os = "macos")]
    let address_limit = virtual_size()
        .map_err(|_| Error::Denied)?
        .checked_add(512 * 1024 * 1024)
        .ok_or(Error::Denied)?;
    // Only async-signal-safe setrlimit calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            setrlimit(Resource::RLIMIT_CPU, 5, 5).map_err(std::io::Error::other)?;
            setrlimit(Resource::RLIMIT_AS, address_limit, address_limit)
                .map_err(std::io::Error::other)?;
            setrlimit(Resource::RLIMIT_FSIZE, 64 * 1024 * 1024, 64 * 1024 * 1024)
                .map_err(std::io::Error::other)?;
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(|_| Error::Invalid)?;
    drop(command);
    let pid = Pid::from_raw(child.id() as i32);
    let Some(stdout) = child.stdout.take() else {
        let _ = killpg(pid, Signal::SIGKILL);
        let _ = child.wait();
        return Err(Error::Invalid);
    };
    let (send, recv) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let result = stdout
            .take(capture_limit)
            .read_to_end(&mut out)
            .map(|_| out);
        let _ = send.send(result);
    });
    let start = Instant::now();
    let mut output = None;
    let mut failed = false;
    loop {
        if output.is_none()
            && let Ok(result) = recv.try_recv()
        {
            output = Some(result);
        }
        if output
            .as_ref()
            .is_some_and(|r| r.as_ref().map_or(true, |b| b.len() > max))
            || start.elapsed() >= wall
        {
            failed = true;
            break;
        }
        match exited_without_reaping(pid) {
            Ok(false) => std::thread::sleep(Duration::from_millis(2)),
            Ok(true) => break,
            Err(_) => {
                failed = true;
                break;
            }
        }
    }
    // Never reap before killpg: leader PID/PGID remains reserved until the sole
    // wait below, so cleanup cannot target a recycled unrelated process group.
    let _ = killpg(pid, Signal::SIGKILL);
    let status = child.wait();
    let _ = reader.join();
    let result = output
        .or_else(|| recv.try_recv().ok())
        .ok_or(Error::Invalid)?
        .map_err(|_| Error::Invalid)?;
    if failed || result.len() > max || !status.map_err(|_| Error::Invalid)?.success() {
        return Err(Error::Full);
    }
    Ok(result)
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn run(_: Command, _: usize, _: Duration) -> Result<Vec<u8>> {
    Err(Error::Denied)
}
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    fn shell(script: &str) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cmd
    }

    #[test]
    fn git_supervisor_observes_exit_without_reaping_original_leader() {
        use nix::{
            sys::{
                signal::{Signal, killpg},
                wait::{WaitPidFlag, waitpid},
            },
            unistd::Pid,
        };
        use std::os::unix::process::CommandExt;

        // Keep a live member in the group: Darwin may reject killpg for a
        // zombie-only group even though its leader PID is still reserved.
        let mut cmd = shell("sleep 20 & exit 7");
        cmd.process_group(0);
        let mut child = cmd.spawn().unwrap();
        let pid = Pid::from_raw(child.id() as i32);
        let start = Instant::now();
        let observed = loop {
            match exited_without_reaping(pid) {
                Ok(false) if start.elapsed() < Duration::from_secs(2) => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                result => break result,
            }
        };
        // A second observation must see the same unreaped leader, not ECHILD.
        let observed_again = exited_without_reaping(pid);
        let killed = killpg(pid, Signal::SIGKILL);
        let status = child.wait().unwrap();
        assert_eq!(observed, Ok(true));
        assert_eq!(observed_again, Ok(true));
        assert!(
            killed.is_ok(),
            "original process group must remain reserved"
        );
        assert_eq!(status.code(), Some(7));
        assert_eq!(
            waitpid(pid, Some(WaitPidFlag::WNOHANG)),
            Err(nix::errno::Errno::ECHILD)
        );
    }

    #[test]
    fn git_supervisor_accepts_exact_capture_bound_and_rejects_nonzero_exit() {
        assert_eq!(
            run(shell("printf 1234"), 4, Duration::from_secs(2)).unwrap(),
            b"1234"
        );
        assert_eq!(
            run(shell("exit 0"), 0, Duration::from_secs(2)).unwrap(),
            b""
        );
        assert!(run(shell("printf 12345"), 4, Duration::from_secs(2)).is_err());
        assert!(run(shell("printf 1234; exit 7"), 4, Duration::from_secs(2)).is_err());
        assert!(run(shell("exit 0"), usize::MAX, Duration::from_secs(2)).is_err());
    }

    #[test]
    fn git_supervisor_kills_pipe_holding_descendant_after_leader_exit() {
        let start = Instant::now();
        assert_eq!(
            run(shell("sleep 20 & printf done"), 4, Duration::from_secs(2)).unwrap(),
            b"done"
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn git_supervisor_does_not_treat_stdout_eof_as_process_exit() {
        let start = Instant::now();
        assert!(
            run(
                shell("exec 1>&-; exec sleep 20"),
                1024,
                Duration::from_millis(30)
            )
            .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn git_supervisor_cleans_up_when_stdout_is_not_piped() {
        let mut cmd = Command::new("/bin/sleep");
        cmd.arg("20").stdout(Stdio::null()).stderr(Stdio::null());
        let start = Instant::now();
        assert!(run(cmd, 1024, Duration::from_secs(2)).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn git_supervisor_preserves_resource_limits() {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "build::process::tests::git_supervisor_resource_probe",
            "--nocapture",
        ])
        .env("COGLET_GIT_SUPERVISOR_RESOURCE_PROBE", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        let output = run(cmd, 8192, Duration::from_secs(5)).unwrap();
        assert!(
            String::from_utf8(output)
                .unwrap()
                .contains("limits-verified")
        );
    }

    #[test]
    fn git_supervisor_resource_probe() {
        if std::env::var_os("COGLET_GIT_SUPERVISOR_RESOURCE_PROBE").is_none() {
            return;
        }
        use nix::sys::resource::{Resource, getrlimit};
        assert_eq!(getrlimit(Resource::RLIMIT_CPU).unwrap(), (5, 5));
        #[cfg(target_os = "linux")]
        assert_eq!(
            getrlimit(Resource::RLIMIT_AS).unwrap(),
            (512 * 1024 * 1024, 512 * 1024 * 1024)
        );
        assert_eq!(
            getrlimit(Resource::RLIMIT_FSIZE).unwrap(),
            (64 * 1024 * 1024, 64 * 1024 * 1024)
        );
        // Check address-space enforcement, not just successful setrlimit calls.
        #[cfg(target_os = "linux")]
        let denied_size = 513 * 1024 * 1024;
        #[cfg(target_os = "macos")]
        let denied_size = {
            let (soft, hard) = getrlimit(Resource::RLIMIT_AS).unwrap();
            assert_eq!(soft, hard);
            let current = virtual_size().unwrap();
            assert!(soft > current, "positive allocation space must remain");
            usize::try_from(soft - current + 1024 * 1024).unwrap()
        };
        let mapping = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                denied_size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        assert_eq!(mapping, libc::MAP_FAILED);
        // Ignore SIGXFSZ only inside this probe so an oversized sparse-file
        // request must fail with EFBIG instead of terminating the test process.
        unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) };
        let file = tempfile::tempfile().unwrap();
        let error = file.set_len(64 * 1024 * 1024 + 1).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EFBIG));
        println!("limits-verified");
    }

    #[test]
    fn git_supervisor_kills_hung_process_with_original_group_custody() {
        let mut cmd = Command::new("/bin/sleep");
        cmd.arg("20").stdout(Stdio::piped()).stderr(Stdio::null());
        let start = Instant::now();
        assert!(run(cmd, 1024, Duration::from_millis(30)).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    #[test]
    fn git_supervisor_refuses_overflow_without_unbounded_capture() {
        let mut cmd = Command::new("/usr/bin/yes");
        cmd.stdout(Stdio::piped()).stderr(Stdio::null());
        assert!(run(cmd, 1024, Duration::from_secs(2)).is_err());
    }
}
