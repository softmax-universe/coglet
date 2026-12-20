//! Private domain socket. StateLock ownership is retained for its whole lifetime.
use crate::operator::socket::StateLock;
use serde_json::Value;
use std::{
    fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};
const MAX_FRAME: usize = 1_048_576;
pub struct DomainSocket {
    listener: UnixListener,
    path: PathBuf,
    inode: u64,
    device: u64,
    uid: u32,
    _lock: StateLock,
}
fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "private domain socket required",
    )
}
impl DomainSocket {
    pub async fn bind(root: &Path, lock: &StateLock) -> io::Result<Self> {
        let meta = fs::symlink_metadata(root)?;
        // SAFETY: geteuid has no arguments or memory effects.
        let uid = unsafe { libc::geteuid() };
        if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
            return Err(denied());
        }
        let path = root.join("domains.sock");
        if path.as_os_str().as_bytes().len() >= 104 {
            return Err(io::Error::other("domain socket path too long"));
        }
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if !meta.file_type().is_socket()
                    || meta.uid() != uid
                    || meta.mode() & 0o777 != 0o600
                {
                    return Err(denied());
                }
                match tokio::time::timeout(Duration::from_millis(250), UnixStream::connect(&path))
                    .await
                {
                    Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => (),
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "domains socket live or ambiguous",
                        ));
                    }
                }
                let current = fs::symlink_metadata(&path)?;
                if current.dev() != meta.dev() || current.ino() != meta.ino() {
                    return Err(denied());
                }
                fs::remove_file(&path)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let meta = fs::symlink_metadata(&path)?;
        Ok(Self {
            listener,
            path,
            inode: meta.ino(),
            device: meta.dev(),
            uid,
            _lock: lock.clone(),
        })
    }
    pub async fn accept(&self) -> io::Result<UnixStream> {
        // A peer can disappear between accept(2) and getsockopt(LOCAL_PEERCRED).
        // That is a per-connection failure: discard that stream and keep the
        // listener available for the next domain connection.
        loop {
            let (stream, _) = self.listener.accept().await?;
            match stream.peer_cred() {
                Ok(cred) if cred.uid() == self.uid => return Ok(stream),
                Ok(_) => drop(stream),
                Err(_) => drop(stream),
            }
        }
    }
}
impl Drop for DomainSocket {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.dev() == self.device && m.ino() == self.inode)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
/// All frames use u32 big-endian length + UTF-8 JSON, bounded before allocation.
pub async fn read(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> io::Result<Value> {
    // An idle registered domain is healthy. Bound partial frames, not the
    // interval between frames; Computer commonly has nothing to send for hours.
    let first = stream.read_u8().await?;
    tokio::time::timeout(Duration::from_secs(60), async {
        let mut prefix = [first, 0, 0, 0];
        stream.read_exact(&mut prefix[1..]).await?;
        let size = u32::from_be_bytes(prefix) as usize;
        if size == 0 || size > MAX_FRAME {
            return Err(io::Error::other("invalid domain frame size"));
        }
        let mut bytes = vec![0; size];
        stream.read_exact(&mut bytes).await?;
        serde_json::from_slice(&bytes).map_err(|_| io::Error::other("invalid domain JSON"))
    })
    .await
    .map_err(|_| io::Error::other("domain read timeout"))?
}
pub async fn write(
    stream: &mut (impl tokio::io::AsyncWrite + Unpin),
    value: &Value,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.is_empty() || bytes.len() > MAX_FRAME {
        return Err(io::Error::other("invalid domain frame size"));
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        stream.write_u32(bytes.len() as u32).await?;
        stream.write_all(&bytes).await
    })
    .await
    .map_err(|_| io::Error::other("domain write timeout"))?
}
