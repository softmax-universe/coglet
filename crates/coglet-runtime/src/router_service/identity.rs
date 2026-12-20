//! Operator identity ingress. Pipe bytes are never formatted into diagnostics.
use iroh::SecretKey;
use std::{fs, io::Read, path::Path};

pub(super) fn load(path: Option<&Path>, stdin: bool) -> Result<SecretKey, String> {
    match (path, stdin) {
        (Some(path), false) => load_path(path),
        (None, true) => load_stdin(),
        _ => Err("exactly one identity source required: identity_path or identity_stdin".into()),
    }
}

// Preserve the existing private-file provisioning format and permission policy.
fn load_path(path: &Path) -> Result<SecretKey, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
            return Err("identity must be a private regular file".into());
        }
    }
    let raw = fs::read(path).map_err(|e| e.to_string())?;
    let bytes: [u8; 32] = if raw.len() == 32 {
        raw.try_into().map_err(|_| "invalid identity key")?
    } else {
        let text = String::from_utf8(raw).map_err(|_| "invalid identity key")?;
        hex::decode(text.trim())
            .map_err(|_| "invalid identity key")?
            .try_into()
            .map_err(|_| "invalid identity key")?
    };
    Ok(SecretKey::from_bytes(&bytes))
}

fn load_stdin() -> Result<SecretKey, String> {
    let stdin = std::io::stdin();
    let input = stdin.lock();
    if !anonymous_pipe(&input) {
        return Err("identity_stdin requires an anonymous pipe".into());
    }
    // Avoid StdinLock's buffered reader prefetching beyond the frame bound.
    #[cfg(unix)]
    let input = {
        use std::os::fd::{AsRawFd, BorrowedFd};
        // SAFETY: the locked stdin descriptor remains valid during the clone.
        let fd = unsafe { BorrowedFd::borrow_raw(input.as_raw_fd()) };
        fs::File::from(
            fd.try_clone_to_owned()
                .map_err(|_| "identity pipe unavailable")?,
        )
    };
    // Read at most one byte beyond the largest permitted frame. The sender
    // closes its pipe after writing; EOF disambiguates raw bytes from hex.
    // Never read unbounded input, trim arbitrary whitespace, or echo bad bytes.
    let mut raw = [0u8; 66];
    let mut count = 0;
    let mut input = input.take(raw.len() as u64);
    loop {
        match input.read(&mut raw[count..]) {
            Ok(0) => break,
            Ok(n) => count += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("identity pipe read failed".into()),
        }
    }
    let result = decode_frame(&raw[..count]);
    raw.fill(0);
    result
}

fn decode_frame(raw: &[u8]) -> Result<SecretKey, String> {
    let mut bytes = [0u8; 32];
    if raw.len() == 32 {
        bytes.copy_from_slice(raw);
    } else {
        let hex = match raw {
            [hex @ .., b'\n'] if hex.len() == 64 => hex,
            hex if hex.len() == 64 => hex,
            _ => return Err("invalid identity pipe frame".into()),
        };
        hex::decode_to_slice(hex, &mut bytes).map_err(|_| "invalid identity pipe frame")?;
    }
    let key = SecretKey::from_bytes(&bytes);
    bytes.fill(0);
    Ok(key)
}

#[cfg(unix)]
fn anonymous_pipe(input: &std::io::StdinLock<'_>) -> bool {
    use std::os::fd::AsRawFd;
    let fd = input.as_raw_fd();
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat writes a valid stat on success; fd remains held by the lock.
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
        return false;
    }
    let stat = unsafe { stat.assume_init() };
    if stat.st_mode & libc::S_IFMT != libc::S_IFIFO {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        // S_IFIFO alone also admits filesystem-backed named FIFOs.
        fs::read_link(format!("/proc/self/fd/{fd}"))
            .ok()
            .is_some_and(|path| path.as_os_str().as_encoded_bytes().starts_with(b"pipe:["))
    }
    #[cfg(target_os = "macos")]
    {
        let mut path = [0u8; libc::PATH_MAX as usize];
        // SAFETY: F_GETPATH receives a PATH_MAX-sized writable buffer. XNU
        // returns EBADF for non-vnode descriptors (anonymous pipes). Named
        // FIFOs are vnodes; other path failures must not admit them.
        (unsafe { libc::fcntl(fd, libc::F_GETPATH, path.as_mut_ptr()) }) == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::EBADF)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    false
}

#[cfg(not(unix))]
fn anonymous_pipe(_: &std::io::StdinLock<'_>) -> bool {
    false
}
