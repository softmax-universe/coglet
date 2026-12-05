//! Offline authenticated-local recovery tool. Stop the service first; never
//! pass request-controlled credentials to this administrator-only executable.
use anyhow::{Result, ensure};
use coglet_hub::{
    Store,
    memory_boundary::{SessionHead, SessionRequest, Witness},
};
use coglet_memory_runner::session::{ProtectedRoot, Session};
use serde::Deserialize;
use std::{
    fs::OpenOptions,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    hub: String,
    device: String,
    target: String,
    actor: String,
    ticket: Option<String>,
    grant: serde_json::Value,
    delegation_generation: u64,
    approved_guest: String,
    recovery_id: String,
    deadline_unix_s: u64,
    epoch: u64,
    reservation: coglet_hub::memory_boundary::RuntimePin,
}
fn now() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}
fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    ensure!(
        args.len() == 5 && args[1] == "recover-aborted",
        "usage: memory-session recover-aborted DB PROTECTED_ROOT ADMIN_JSON"
    );
    let path = PathBuf::from(&args[4]);
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let m = file.metadata()?;
    // Effective-UID-owned, unaliased, private local configuration is the
    // authentication boundary. The JSON fields alone never authenticate peers.
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o777 == 0o600
            && m.len() <= 65536,
        "unprotected administrator configuration"
    );
    let mut bytes = Vec::new();
    file.by_ref().take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "configuration bound");
    let input: Input = serde_json::from_slice(&bytes)?;
    let w = Witness {
        hub: input.hub.parse()?,
        device: input.device.parse()?,
        target: input.target,
        scope: coglet_proto::authority::Scope {
            actor: input.actor,
            ticket: input.ticket,
        },
        grant: serde_json::from_value(input.grant)?,
        delegation_generation: input.delegation_generation,
    };
    let fence = SessionRequest {
        id: input.recovery_id,
        deadline_unix_s: input.deadline_unix_s,
        head: SessionHead {
            epoch: input.epoch,
            pin: input.reservation,
        },
        additions: vec![],
    };
    // SAFETY: this is an administrator-only LOCAL entry. Deployment must also
    // protect ancestor directories/ACLs and exclude hostile same-UID writers.
    let root = unsafe { ProtectedRoot::open(&PathBuf::from(&args[3]))? };
    let owner = Session::open(
        Store::open(PathBuf::from(&args[2]))?,
        root,
        &input.approved_guest,
    );
    let (_, head) = owner.recover_aborted(&w, &fence, now)?;
    println!(
        "{}",
        serde_json::json!({"outcome":"aborted","epoch":head.epoch,"pin":head.pin})
    );
    Ok(())
}
fn main() {
    if run().is_err() {
        eprintln!("memory-session recovery refused (see documented local prerequisites)");
        std::process::exit(1);
    }
}
