//! Qualification-only private-state pair: V2 consumes V1 but retained V1
//! cannot consume V2. A successful V2 step commits the incompatible bytes;
//! a rejected reverse step must not undo those bytes or emit an action.
fn next(version: u8, prior: &[u8]) -> Option<[u8; 9]> {
    if !matches!(version, 1 | 2) {
        return None;
    }
    let counter = if prior.is_empty() {
        0
    } else {
        if prior.len() != 9 || !(prior[0] == version || version == 2 && prior[0] == 1) {
            return None;
        }
        u64::from_le_bytes(prior[1..].try_into().ok()?)
    };
    let mut output = [0; 9];
    output[0] = version;
    output[1..].copy_from_slice(&counter.checked_add(1)?.to_le_bytes());
    Some(output)
}

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "wasi_snapshot_preview1")]
unsafe extern "C" {
    fn path_open(
        fd: u32,
        lookup: u32,
        path: u32,
        len: u32,
        flags: u32,
        rights: u64,
        inherit: u64,
        fdflags: u32,
        out_fd: u32,
    ) -> u32;
    fn fd_read(fd: u32, iov: u32, count: u32, out_n: u32) -> u32;
    fn fd_write(fd: u32, iov: u32, count: u32, out_n: u32) -> u32;
    fn fd_close(fd: u32) -> u32;
}

#[cfg(target_arch = "wasm32")]
pub(super) fn advance() -> Option<()> {
    let version = match option_env!("COGLET_PILOT_STATE_VERSION") {
        None | Some("0") => return Some(()),
        Some("1") => 1,
        Some("2") => 2,
        _ => return None,
    };
    let path = b"pilot-state";
    let mut fd = 0u32;
    // SAFETY: all pointers refer to owned live stack/static storage, synchronous
    // imports cannot retain them. /data is the runtime's restricted preopen fd 4.
    unsafe {
        let opened = path_open(
            4,
            0,
            path.as_ptr() as u32,
            path.len() as u32,
            0,
            2,
            0,
            0,
            (&mut fd as *mut u32) as u32,
        );
        let mut prior = [0; 10]; // extra byte rejects trailing data, no truncation
        let used = if opened == 44 {
            // WASI NOENT only; other failures are fatal
            0
        } else {
            if opened != 0 {
                return None;
            }
            let iov = [prior.as_mut_ptr() as u32, prior.len() as u32];
            let mut n = 0u32;
            let read = fd_read(fd, iov.as_ptr() as u32, 1, (&mut n as *mut u32) as u32);
            let closed = fd_close(fd);
            if read != 0 || closed != 0 || n as usize != 9 {
                return None;
            }
            n as usize
        };
        let output = next(version, &prior[..used])?;
        if path_open(
            4,
            0,
            path.as_ptr() as u32,
            path.len() as u32,
            9,
            64,
            0,
            0,
            (&mut fd as *mut u32) as u32,
        ) != 0
        {
            return None;
        }
        let iov = [output.as_ptr() as u32, output.len() as u32];
        let mut n = 0u32;
        let written = fd_write(fd, iov.as_ptr() as u32, 1, (&mut n as *mut u32) as u32);
        let closed = fd_close(fd);
        if written != 0 || closed != 0 || n as usize != output.len() {
            return None;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forward_commit_is_incompatible_with_retained_decoder() {
        let v1 = next(1, &[]).unwrap();
        assert_eq!(v1[0], 1);
        assert_eq!(u64::from_le_bytes(v1[1..].try_into().unwrap()), 1);
        assert!(next(1, &v1).is_some());
        let v2 = next(2, &v1).unwrap();
        assert_eq!(v2[0], 2);
        assert_eq!(u64::from_le_bytes(v2[1..].try_into().unwrap()), 2);
        assert!(next(2, &v2).is_some());
        assert!(next(1, &v2).is_none());
    }
    #[test]
    fn malformed_unknown_and_overflow_state_fail_closed() {
        for prior in [vec![1], vec![1; 10], vec![0; 9], vec![3; 9]] {
            assert!(next(1, &prior).is_none());
            assert!(next(2, &prior).is_none());
        }
        let mut overflow = [255; 9];
        overflow[0] = 1;
        assert!(next(1, &overflow).is_none());
        assert!(next(2, &overflow).is_none());
        assert!(next(0, &[]).is_none());
        assert!(next(3, &[]).is_none());
    }
}
