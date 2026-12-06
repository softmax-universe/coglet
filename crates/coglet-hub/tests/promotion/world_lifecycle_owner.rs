//! Test-owned process group: kill descendants BEFORE reaping its leader and
//! remove receiver custody only after all producer/WAL-owning threads die.
use std::{
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, ExitStatus},
    time::Duration,
};

pub(super) async fn isolated_same_owner_lkg_proof() {
    isolated("world_lifecycle::same_owner_lkg_child").await;
}
pub(super) async fn isolated_proof() {
    isolated("world_lifecycle::proof_child").await;
}
pub(super) async fn isolated_timeout_proof() {
    isolated("world_lifecycle::timeout_child").await;
}
pub(super) async fn isolated_budget_proof() {
    isolated("world_lifecycle::budget_child").await;
}
pub(super) async fn isolated_surface_restore_proof() {
    isolated("world_lifecycle::surface_restore_child").await;
}
async fn isolated(selector: &str) {
    let rendezvous = tempfile::tempdir().unwrap();
    let custody_path = rendezvous.path().join("custody");
    let log = rendezvous.path().join("proof.log");
    let output = std::fs::File::create(&log).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--ignored", "--exact", selector, "--nocapture"])
        .env("COGLET_TEST_WORLD_LKG_CUSTODY", &custody_path)
        .stdout(output.try_clone().unwrap())
        .stderr(output);
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        command.env(
            "COGLET_M3_EVIDENCE_DIR",
            PathBuf::from(evidence).join(selector.rsplit("::").next().unwrap()),
        );
    }
    let mut owner = ProofOwner::spawn(&mut command, custody_path);
    while !owner.exited() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let status = owner.reap();
    // Preserve actual native daemon logs on BOTH success and failure before
    // owned receiver custody is removed. No raw authority DB/keys are copied.
    if let (Some(evidence), Ok(root)) = (
        std::env::var_os("COGLET_M3_EVIDENCE_DIR"),
        std::fs::read_to_string(&owner.custody_path),
    ) {
        let destination = PathBuf::from(evidence)
            .join(selector.rsplit("::").next().unwrap())
            .join("daemon-logs");
        if let Err(error) = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(&destination)?;
            for entry in std::fs::read_dir(root)? {
                let entry = entry?;
                if entry.file_type()?.is_file()
                    && entry.path().extension().is_some_and(|x| x == "log")
                {
                    std::fs::copy(entry.path(), destination.join(entry.file_name()))?;
                }
            }
            Ok(())
        })() {
            eprintln!("native log retention failed after original outcome: {error}");
        }
    }
    let output = std::fs::read_to_string(&log).unwrap();
    assert!(status.success(), "native proof child failed: {output}");
    eprintln!("{output}");
    drop(owner);
}
struct ProofOwner {
    child: Child,
    custody_path: PathBuf,
    reaped: bool,
}
impl ProofOwner {
    fn spawn(command: &mut Command, custody_path: PathBuf) -> Self {
        Self {
            child: command.process_group(0).spawn().unwrap(),
            custody_path,
            reaped: false,
        }
    }
    fn exited(&self) -> bool {
        let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
        // SAFETY: own unreaped child; waitid writes initialized siginfo storage.
        // WNOWAIT preserves leader PID/PGID custody until descendants are killed.
        assert!(!self.reaped);
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                self.child.id(),
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        assert_eq!(
            rc,
            0,
            "own child waitid: {}",
            std::io::Error::last_os_error()
        );
        unsafe { info.assume_init().si_pid() != 0 }
    }
    fn reap(&mut self) -> ExitStatus {
        assert!(!self.reaped);
        // The leader is alive or a WNOWAIT zombie, never an already-reaped PID.
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
        let status = self.child.wait().unwrap();
        self.reaped = true;
        status
    }
}
impl Drop for ProofOwner {
    fn drop(&mut self) {
        if !self.reaped {
            self.reap();
        }
        if let Ok(root) = std::fs::read_to_string(&self.custody_path) {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

#[tokio::test]
async fn isolated_owner_kills_group_before_reap_and_removes_custody() {
    let parent = tempfile::tempdir().unwrap();
    let custody = parent.path().join("receiver");
    std::fs::create_dir(&custody).unwrap();
    let path = parent.path().join("custody");
    std::fs::write(&path, custody.to_str().unwrap()).unwrap();
    let owner = ProofOwner::spawn(
        Command::new("/bin/sh").args(["-c", "sleep 30 & wait"]),
        path,
    );
    assert!(!owner.exited());
    let pid = owner.child.id();
    drop(owner);
    assert!(!custody.exists());
    let mut status = 0;
    assert_eq!(
        unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) },
        -1
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}
#[tokio::test]
async fn isolated_owner_observes_success_without_reaping_group_early() {
    let parent = tempfile::tempdir().unwrap();
    let mut owner = ProofOwner::spawn(&mut Command::new("/bin/true"), parent.path().join("unused"));
    tokio::time::timeout(Duration::from_secs(2), async {
        while !owner.exited() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert!(owner.reap().success());
}
